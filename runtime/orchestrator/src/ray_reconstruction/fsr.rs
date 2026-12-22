// SPDX-License-Identifier: MIT
//! AMD FSR Ray Regeneration through the signed libraries of the pinned FidelityFX SDK. Written from
//! `docs/techniques/denoising.md`, `denoisers/include/ffx_denoiser.h` and the SDK's sample. It
//! denoises indirect diffuse and indirect specular radiance, each or both.
use super::fsr_abi::*;
use super::{Capability, Settings};
use crate::d3d12_sr::ffx_abi::*;
use crate::d3d12_sr::{ffx_resource, query_d3d12};
use crate::ffx_version::{self, MAX_VERSIONS, Version as ProviderVersion};
use crate::input_dump::Log;
use crate::sdk_module::{SdkModule, d3d12_library_path, load_system_library};
use crate::sync::lock;
use crate::sys::*;
use rsf_streamline_vk::sdk_api::guarded_or;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::Mutex;

type Raw = *mut c_void;
const FFX_OK: i32 = FFX_API_RETURN_OK;
const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";
const DENOISER: &str = "amd_fidelityfx_denoiser_dx12.dll";
/// `FFX_API_CONFIGURE_GLOBALDEBUG_LEVEL_WARNINGS` and `_VERBOSE`.
const WARNINGS: u32 = 2;
const VERBOSE: u32 = 0x0fff_ffff;
const MAJOR: u32 = 1;

/// AMD's five entry points.
#[derive(Clone, Copy)]
pub(super) struct Table {
    pub(super) create: PfnFfxCreateContext,
    pub(super) destroy: PfnFfxDestroyContext,
    pub(super) configure: PfnFfxConfigure,
    pub(super) query: PfnFfxQuery,
    pub(super) dispatch: PfnFfxDispatch,
}

/// The library with the version that runs on the device it was asked about.
pub(crate) struct Library {
    table: Table,
    version: u64,
    log: Log,
    _module: Option<SdkModule>,
}

// Entry points of a loaded library, called by one thread at a time (the context's lock).
unsafe impl Send for Library {}

/// AMD's messages have no user pointer and are one stream for the process.
static MESSAGES: Mutex<Option<MessageLog>> = Mutex::new(None);
struct MessageLog(Log);
unsafe impl Send for MessageLog {}

unsafe extern "C" fn message(kind: u32, text: *const u16) {
    if text.is_null() {
        return;
    }
    let length = (0..4096)
        .take_while(|&at| unsafe { *text.add(at) } != 0)
        .count();
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    let kind = match kind as i32 {
        FFX_API_MESSAGE_TYPE_ERROR => "error",
        FFX_API_MESSAGE_TYPE_WARNING => "warning",
        _ => "message",
    };
    if let Some(MessageLog(log)) = &*lock(&MESSAGES) {
        log.say(&format!("FSR Ray Regeneration {kind}: {}", text.trim_end()));
    }
}

fn header(kind: i32) -> ffxApiHeader {
    ffxApiHeader {
        type_: kind as u64,
        pNext: null_mut(),
    }
}

/// One call into AMD's library; a C++ exception that leaves it counts as its runtime error.
fn call(body: impl FnMut() -> u32) -> i32 {
    let mut body = body;
    guarded_or(FFX_API_RETURN_ERROR_RUNTIME_ERROR, move || body() as i32)
}

fn load(directory: *const c_char) -> Result<(Table, SdkModule), Capability> {
    let missing = |name: &str| {
        Capability::no(
            RSF_RR_REASON_RUNTIME_MISSING,
            format!("FSR Ray Regeneration: {name} is not there."),
        )
    };
    if directory.is_null() {
        return Err(missing(LOADER));
    }
    let directory = unsafe { CStr::from_ptr(directory) }
        .to_str()
        .map_err(|_| missing(LOADER))?;
    // AMD's loader finds the denoiser beside itself, and says of a missing one that nothing runs.
    if !std::path::Path::new(directory).join(DENOISER).is_file() {
        return Err(missing(DENOISER));
    }
    let path =
        d3d12_library_path(directory, LOADER.encode_utf16()).ok_or_else(|| missing(LOADER))?;
    let (module, _) = unsafe { load_system_library(&path) };
    let module = SdkModule::adopt_system(module).ok_or_else(|| missing(LOADER))?;
    // The signatures are those of AMD's ffx_api.h; the module outlives every call.
    macro_rules! entry {
        ($name:literal, $kind:ty) => {
            unsafe {
                std::mem::transmute::<Option<unsafe extern "system" fn() -> isize>, $kind>(
                    module.symbol($name),
                )
            }
        };
    }
    let table = Table {
        create: entry!(c"ffxCreateContext", PfnFfxCreateContext),
        destroy: entry!(c"ffxDestroyContext", PfnFfxDestroyContext),
        configure: entry!(c"ffxConfigure", PfnFfxConfigure),
        query: entry!(c"ffxQuery", PfnFfxQuery),
        dispatch: entry!(c"ffxDispatch", PfnFfxDispatch),
    };
    Ok((table, module))
}

impl Library {
    /// Loads AMD's library and asks it for this device. `amd` is whether the card is AMD's: AMD's
    /// manual asks for a Radeon RX 9000 or later, and only the library knows which cards those are.
    pub(crate) fn open(
        directory: *const c_char,
        device: Raw,
        amd: bool,
        validate: bool,
        log: Log,
    ) -> (Option<Self>, Capability) {
        match load(directory) {
            Ok((table, module)) => Self::ask(table, Some(module), device, amd, validate, log),
            // On another maker's card the card is the reason, with or without the file.
            Err(_) if !amd => (None, Self::other_card()),
            Err(no) => (None, no),
        }
    }

    fn other_card() -> Capability {
        Capability::no(
            RSF_RR_REASON_CARD,
            "FSR Ray Regeneration needs an AMD Radeon RX 9000 or later.",
        )
    }

    pub(super) fn ask(
        table: Table,
        module: Option<SdkModule>,
        device: Raw,
        amd: bool,
        validate: bool,
        log: Log,
    ) -> (Option<Self>, Capability) {
        let whole = table.create.is_some()
            && table.destroy.is_some()
            && table.configure.is_some()
            && table.query.is_some()
            && table.dispatch.is_some();
        if !whole {
            let text = "FSR Ray Regeneration: AMD's loader lacks an entry point.";
            return (None, Capability::no(RSF_RR_REASON_RUNTIME_MISSING, text));
        }
        *lock(&MESSAGES) = Some(MessageLog(log));
        let debug = ffxConfigureDescGlobalDebug {
            header: header(RSF_FFX_CONFIGURE_GLOBAL_DEBUG),
            effectId: RSF_FFX_DENOISER_EFFECT as u64,
            fpMessage: Some(message),
            debugLevel: if validate { VERBOSE } else { WARNINGS },
        };
        // Without its messages it still works.
        call(|| unsafe { (table.configure.unwrap())(null_mut(), (&raw const debug).cast()) });
        let mut versions = [ProviderVersion::default(); MAX_VERSIONS];
        let found = unsafe {
            query_d3d12(
                table.query,
                device,
                RSF_FFX_DENOISER_EFFECT as u64,
                &mut versions,
            )
        }
        .unwrap_or(&[]);
        log.say(&format!(
            "FSR Ray Regeneration: AMD's library names {} version(s) for this device.",
            found.len()
        ));
        let Some(version) = ffx_version::admitted(found, MAJOR, 0) else {
            let no = if amd {
                Capability::no(
                    RSF_RR_REASON_REFUSED,
                    "FSR Ray Regeneration needs an AMD Radeon RX 9000 or later with a current \
                     driver on Windows 11; AMD's library does not take this one.",
                )
            } else {
                Self::other_card()
            };
            return (None, no);
        };
        let there = Capability::there(format!(
            "FSR Ray Regeneration {}.{}.{} can run.",
            version.major, version.minor, version.patch
        ));
        let library = Self {
            table,
            version: version.id,
            log,
            _module: module,
        };
        (Some(library), there)
    }
}

/// The signals of a context, from the interface's bits.
fn signal_flags(signals: u32) -> u32 {
    let flag = |bit: u32, flag: i32| if signals & bit != 0 { flag as u32 } else { 0 };
    flag(RSF_RR_INPUT_DIFFUSE, FFX_DENOISER_SIGNAL_INDIRECT_DIFFUSE)
        | flag(RSF_RR_INPUT_SPECULAR, FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR)
}

/// The keys by the RSF_RR_FSR_* numbers.
const KEYS: [i32; RSF_RR_FSR_VALUES as usize] = [
    FFX_API_CONFIGURE_DENOISER_KEY_CROSS_BILATERAL_NORMAL_STRENGTH,
    FFX_API_CONFIGURE_DENOISER_KEY_STABILITY_BIAS,
    FFX_API_CONFIGURE_DENOISER_KEY_MAX_RADIANCE,
    FFX_API_CONFIGURE_DENOISER_KEY_RADIANCE_CLIP_STD_K,
    FFX_API_CONFIGURE_DENOISER_KEY_GAUSSIAN_KERNEL_RELAXATION,
    FFX_API_CONFIGURE_DENOISER_KEY_DISOCCLUSION_THRESHOLD,
];

/// What the library may keep pointers to until the context goes.
struct Description {
    denoiser: ffxCreateContextDescDenoiser,
    device: ffxCreateBackendDX12Desc,
    version: ffxOverrideVersion,
}

/// An AMD context. Everything recorded with it has run before it is dropped.
pub(super) struct Context {
    table: Table,
    raw: Raw,
    log: Log,
    signals: u32,
    defaults: [f32; RSF_RR_FSR_VALUES as usize],
    applied: [f32; RSF_RR_FSR_VALUES as usize],
    _description: Box<Description>,
}

unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        call(|| unsafe { (self.table.destroy.unwrap())(&mut self.raw, null()) });
    }
}

/// One frame for AMD, in AMD's conventions (passes.rs makes the textures).
pub(super) struct Dispatch<'a> {
    pub(super) list: Raw,
    pub(super) linear_depth: Raw,
    pub(super) motion: Raw,
    pub(super) normals: Raw,
    pub(super) specular_albedo: Raw,
    pub(super) diffuse_albedo: Raw,
    /// Noisy and denoised, by diffuse and specular; null where the context has no such signal.
    pub(super) signals: [[Raw; 2]; 2],
    pub(super) jitter: [f32; 2],
    pub(super) camera_delta: [f32; 3],
    pub(super) view: &'a [f32; 16],
    pub(super) projection: &'a [f32; 16],
    pub(super) depth_bound: f32,
    pub(super) render: [u32; 2],
    pub(super) index: u32,
    pub(super) reset: bool,
}

fn matrix(from: &[f32; 16]) -> FfxApiMatrix4x4 {
    // Row major with row vectors on both sides.
    let row = |at: usize| FfxApiFloat4 {
        x: from[at * 4],
        y: from[at * 4 + 1],
        z: from[at * 4 + 2],
        w: from[at * 4 + 3],
    };
    FfxApiMatrix4x4 {
        rows: [row(0), row(1), row(2), row(3)],
    }
}

impl Context {
    pub(super) fn create(
        library: &Library,
        device: Raw,
        extent: [u32; 2],
        signals: u32,
        validate: bool,
    ) -> Result<Self, i32> {
        let table = library.table;
        let mut description = Box::new(Description {
            denoiser: ffxCreateContextDescDenoiser {
                header: header(RSF_FFX_CREATE_DENOISER),
                version: RSF_FFX_DENOISER_VERSION as u32,
                maxRenderSize: FfxApiDimensions2D {
                    width: extent[0],
                    height: extent[1],
                },
                signalFlags: signal_flags(signals),
                checkerboardSignalFlags: FFX_DENOISER_SIGNAL_NONE as u32,
                flags: if validate {
                    FFX_DENOISER_ENABLE_VALIDATION as u32
                } else {
                    0
                },
            },
            device: ffxCreateBackendDX12Desc {
                header: header(RSF_FFX_CREATE_BACKEND_DX12),
                device,
            },
            version: ffxOverrideVersion {
                header: header(FFX_API_DESC_TYPE_OVERRIDE_VERSION as i32),
                versionId: library.version,
            },
        });
        description.device.header.pNext = (&raw mut description.version).cast();
        description.denoiser.header.pNext = (&raw mut description.device).cast();
        let mut raw = null_mut();
        let result = call(|| unsafe {
            (table.create.unwrap())(&mut raw, (&raw mut description.denoiser).cast(), null())
        });
        library.log.say(&format!(
            "FSR Ray Regeneration context for {}x{}, {}: {result}",
            extent[0],
            extent[1],
            super::input_names(signals)
        ));
        if result != FFX_OK || raw.is_null() {
            return Err(result);
        }
        let mut context = Self {
            table,
            raw,
            log: library.log,
            signals,
            defaults: [f32::NAN; RSF_RR_FSR_VALUES as usize],
            applied: [f32::NAN; RSF_RR_FSR_VALUES as usize],
            _description: description,
        };
        for (at, key) in KEYS.into_iter().enumerate() {
            let mut value = f32::NAN;
            let mut query = ffxQueryDescDenoiserGetDefaultKeyValue {
                header: header(RSF_FFX_QUERY_DENOISER_DEFAULT),
                key: key as u64,
                count: 1,
                data: (&raw mut value).cast(),
            };
            let raw = &mut context.raw;
            let result =
                call(|| unsafe { (table.query.unwrap())(&mut *raw, (&raw mut query).cast()) });
            if result == FFX_OK && value.is_finite() {
                // A new context works with them.
                context.defaults[at] = value;
                context.applied[at] = value;
            }
        }
        context.report_memory(device, extent);
        Ok(context)
    }

    fn report_memory(&mut self, device: Raw, extent: [u32; 2]) {
        let mut usage = FfxApiEffectMemoryUsage::default();
        let mut query = ffxQueryDescDenoiserGetGPUMemoryUsage {
            header: header(RSF_FFX_QUERY_DENOISER_MEMORY),
            device,
            maxRenderSize: FfxApiDimensions2D {
                width: extent[0],
                height: extent[1],
            },
            signalFlags: signal_flags(self.signals),
            checkerboardSignalFlags: 0,
            flags: 0,
            gpuMemoryUsage: &mut usage,
        };
        let (query_entry, raw) = (self.table.query, &mut self.raw);
        let asked = call(|| unsafe { (query_entry.unwrap())(&mut *raw, (&raw mut query).cast()) });
        if asked == FFX_OK {
            self.log.say(&format!(
                "FSR Ray Regeneration uses {} MB of the card's memory.",
                usage.totalUsageInBytes >> 20
            ));
        }
    }

    pub(super) fn defaults(&self) -> [f32; RSF_RR_FSR_VALUES as usize] {
        self.defaults
    }

    /// Hands over the values that changed. The library takes them at any time before a dispatch.
    pub(super) fn configure(&mut self, settings: &Settings) {
        for (at, key) in KEYS.into_iter().enumerate() {
            let value = settings.fsr[at].unwrap_or(self.defaults[at]);
            if !value.is_finite() || value.to_bits() == self.applied[at].to_bits() {
                continue;
            }
            let desc = ffxConfigureDescDenoiserKeyValue {
                header: header(RSF_FFX_CONFIGURE_DENOISER),
                key: key as u64,
                count: 1,
                data: (&raw const value).cast(),
            };
            let (configure, raw) = (self.table.configure, &mut self.raw);
            let result =
                call(|| unsafe { (configure.unwrap())(&mut *raw, (&raw const desc).cast()) });
            if result != FFX_OK {
                self.log.say(&format!(
                    "FSR Ray Regeneration refused {value} for its setting {key}: {result}"
                ));
            }
            // A refused value is not offered again every frame.
            self.applied[at] = value;
        }
    }

    pub(super) fn dispatch(&mut self, frame: &Dispatch<'_>) -> Result<(), i32> {
        let read = |texture| unsafe {
            ffx_resource::describe(texture, FFX_API_RESOURCE_STATE_COMPUTE_READ as u32)
        };
        let written = |texture| unsafe {
            ffx_resource::describe(texture, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS as u32)
        };
        let signal = |[noisy, clean]: [Raw; 2]| FfxApiDenoiserSignal {
            input: read(noisy),
            output: written(clean),
            checkerboardOrigin: 0,
        };
        let mut specular = ffxDispatchDescDenoiserIndirectSpecular {
            header: header(RSF_FFX_DISPATCH_DENOISER_INDIRECT_SPECULAR),
            signal: signal(frame.signals[1]),
        };
        let mut diffuse = ffxDispatchDescDenoiserIndirectDiffuse {
            header: header(RSF_FFX_DISPATCH_DENOISER_INDIRECT_DIFFUSE),
            signal: signal(frame.signals[0]),
        };
        // A signal is chained if and only if the context was made for it.
        let mut chain: *mut ffxApiHeader = null_mut();
        if self.signals & RSF_RR_INPUT_SPECULAR != 0 {
            chain = (&raw mut specular).cast();
        }
        if self.signals & RSF_RR_INPUT_DIFFUSE != 0 {
            diffuse.header.pNext = chain;
            chain = (&raw mut diffuse).cast();
        }
        let albedo = |bit: u32, texture| {
            if self.signals & bit != 0 {
                read(texture)
            } else {
                FfxApiResource::default()
            }
        };
        let head = ffxDispatchDescDenoiser {
            header: ffxApiHeader {
                type_: RSF_FFX_DISPATCH_DENOISER as u64,
                pNext: chain,
            },
            commandList: frame.list,
            linearDepth: read(frame.linear_depth),
            motionVectors: read(frame.motion),
            normals: read(frame.normals),
            specularAlbedo: albedo(RSF_RR_INPUT_SPECULAR, frame.specular_albedo),
            diffuseAlbedo: albedo(RSF_RR_INPUT_DIFFUSE, frame.diffuse_albedo),
            // The passes write previous minus current in UV, and of the depth.
            motionVectorScale: FfxApiFloatCoords3D {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            jitterOffsets: FfxApiFloatCoords2D {
                x: frame.jitter[0],
                y: frame.jitter[1],
            },
            cameraPositionDelta: FfxApiFloatCoords3D {
                x: frame.camera_delta[0],
                y: frame.camera_delta[1],
                z: frame.camera_delta[2],
            },
            view: matrix(frame.view),
            projection: matrix(frame.projection),
            linearDepthBounds: FfxApiFloatBounds {
                min: 0.0,
                max: frame.depth_bound,
            },
            renderSize: FfxApiDimensions2D {
                width: frame.render[0],
                height: frame.render[1],
            },
            frameIndex: frame.index,
            // The albedos are square roots, as without FFX_DENOISER_DISPATCH_NON_ENCODED_ALBEDO.
            flags: if frame.reset {
                FFX_DENOISER_DISPATCH_RESET as u32
            } else {
                0
            },
        };
        let (dispatch, raw) = (self.table.dispatch, &mut self.raw);
        let result = call(|| unsafe { (dispatch.unwrap())(&mut *raw, (&raw const head).cast()) });
        if result == FFX_OK {
            Ok(())
        } else {
            Err(result)
        }
    }
}
