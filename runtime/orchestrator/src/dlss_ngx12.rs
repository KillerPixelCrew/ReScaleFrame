// SPDX-License-Identifier: MIT
//! DLSS super resolution and ray reconstruction on the engine's D3D12 device through NGX, without
//! Streamline. Streamline's plugins make a feature for the render size NVIDIA plans for a mode, and
//! ray reconstruction takes another one for a change of size; here the feature is made for the size
//! the engine draws. It also needs no frame token, so an engine that records its upscaling before
//! it knows the frame's number can share the process with a Streamline that only generates frames.
//!
//! NGX is started once for a process and one device, and stays: Streamline's frame generation uses
//! the same NGX, and shutting it down would take it away there as well.
use crate::input_dump::Log;
use crate::sys::rsf_sr12_rr_guides as Guides;
use crate::sys::{rsf_dlss_setup as Setup, rsf_sr_frame as Frame};
use rsf_game_sys::backend_result::{
    FEATURE_FAILED, INIT_FAILED, INVALID_ARGUMENT, LOAD_FAILED, MISSING_ENTRY_POINT, NOT_SUPPORTED,
    OK, STALE_RESOURCES, WRONG_API,
};
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard};

type Handle = *mut c_void;
type Code = u32;

const SUCCESS: Code = 1;
/// The NGX API these calls follow (`NVSDK_NGX_VERSION_API_MACRO`).
const API: i32 = 0x15;
const SUPER_SAMPLING: i32 = 1;
const RAY_RECONSTRUCTION: i32 = 13;

const IS_HDR: i32 = 1;
const MOTION_LOW_RES: i32 = 1 << 1;
const DEPTH_INVERTED: i32 = 1 << 3;
const AUTO_EXPOSURE: i32 = 1 << 6;

/// `NVSDK_NGX_PerfQuality_Value` of `rsf_quality`: DLAA, quality, balanced, performance, ultra
/// performance.
const QUALITY_VALUES: [i32; 5] = [5, 2, 1, 0, 3];

/// The preset hints, one for each mode, behind the feature's prefix.
const MODES: [&str; 6] = [
    "DLAA",
    "Quality",
    "Balanced",
    "Performance",
    "UltraPerformance",
    "UltraQuality",
];

#[repr(C)]
struct PathList {
    paths: *const *const u16,
    count: u32,
}

#[repr(C)]
struct Logging {
    callback: *const c_void,
    level: i32,
    only_callback: bool,
}

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
struct CommonInfo {
    paths: PathList,
    internal: *const c_void,
    logging: Logging,
}

const _: () = assert!(size_of::<CommonInfo>() == 40);

macro_rules! entries {
    ($($field:ident: $symbol:literal ($($arg:ty),*);)*) => {
        #[derive(Clone, Copy)]
        struct Entries {
            $($field: unsafe extern "C" fn($($arg),*) -> Code),*
        }

        impl Entries {
            /// The driver's own entry points, which the SDK's library wraps.
            unsafe fn resolve(module: Handle) -> Option<Self> {
                use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
                Some(Self {
                    $($field: unsafe {
                        let entry = GetProcAddress(module, $symbol.as_ptr().cast())?;
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($arg),*) -> Code>(entry)
                    }),*
                })
            }
        }
    };
}

entries! {
    init: c"NVSDK_NGX_D3D12_Init_ProjectID"(
        *const c_char, i32, *const c_char, *const u16, Handle, i32, *const CommonInfo
    );
    capabilities: c"NVSDK_NGX_D3D12_GetCapabilityParameters"(*mut Handle);
    allocate: c"NVSDK_NGX_D3D12_AllocateParameters"(*mut Handle);
    destroy: c"NVSDK_NGX_D3D12_DestroyParameters"(Handle);
    create: c"NVSDK_NGX_D3D12_CreateFeature"(Handle, i32, Handle, *mut Handle);
    evaluate: c"NVSDK_NGX_D3D12_EvaluateFeature"(Handle, Handle, Handle, *const c_void);
    release: c"NVSDK_NGX_D3D12_ReleaseFeature"(Handle);
}

/// Keeps each call a call: the driver finds its caller's module by the return address.
#[inline(always)]
fn returned(code: Code) -> Code {
    unsafe { std::ptr::read_volatile(&code) }
}

// The getters and setters of `NVSDK_NGX_Parameter`, a class without a virtual destructor. MSVC
// lays overloads out in the reverse of their declaration, within each group of eight.
const SLOT_FLOAT: usize = 6;
const SLOT_UINT: usize = 4;
const SLOT_INT: usize = 3;
const SLOT_D3D12: usize = 1;
const SLOT_POINTER: usize = 0;
const GETTERS: usize = 8;

/// A parameter block of NGX's.
struct Parameters {
    raw: Handle,
    destroy: unsafe extern "C" fn(Handle) -> Code,
}

impl Drop for Parameters {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.raw) };
    }
}

impl Parameters {
    unsafe fn made(
        make: unsafe extern "C" fn(*mut Handle) -> Code,
        destroy: unsafe extern "C" fn(Handle) -> Code,
    ) -> Result<Self, Code> {
        let mut raw = null_mut();
        let code = returned(unsafe { make(&mut raw) });
        if code != SUCCESS || raw.is_null() {
            return Err(code);
        }
        Ok(Self { raw, destroy })
    }

    unsafe fn slot(&self, index: usize) -> Handle {
        unsafe { (*self.raw.cast::<*const Handle>()).add(index).read() }
    }
}

macro_rules! accessors {
    ($($set:ident $($get:ident)?: $value:ty, $slot:expr;)*) => {
        impl Parameters {
            $(
                fn $set(&self, name: &CStr, value: $value) {
                    unsafe {
                        let call = std::mem::transmute::<Handle, unsafe extern "C" fn(Handle, *const c_char, $value)>(self.slot($slot));
                        call(self.raw, name.as_ptr(), value);
                    }
                }
                $(
                    fn $get(&self, name: &CStr) -> Option<$value> {
                        let mut value = unsafe { std::mem::zeroed() };
                        let code = unsafe {
                            let call = std::mem::transmute::<Handle, unsafe extern "C" fn(Handle, *const c_char, *mut $value) -> Code>(
                                self.slot(GETTERS + $slot),
                            );
                            call(self.raw, name.as_ptr(), &mut value)
                        };
                        (returned(code) == SUCCESS).then_some(value)
                    }
                )?
            )*
        }
    };
}

accessors! {
    set_float: f32, SLOT_FLOAT;
    set_uint get_uint: u32, SLOT_UINT;
    set_int get_int: i32, SLOT_INT;
    set_texture: Texture, SLOT_D3D12;
    set_pointer get_pointer: Handle, SLOT_POINTER;
}

/// An `ID3D12Resource*`.
type Texture = Handle;

struct Started {
    entries: Entries,
    device: usize,
    capabilities: Parameters,
    reconstruction: bool,
    // NGX may look a model up later by what it was started with.
    _paths: (Vec<Vec<u16>>, Vec<*const u16>, Box<CommonInfo>),
}

unsafe impl Send for Started {}

// NGX may be called by one thread at a time.
static NGX: Mutex<Option<Started>> = Mutex::new(None);

fn ngx() -> MutexGuard<'static, Option<Started>> {
    NGX.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn wide(path: &std::path::Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// The driver's `nvngx.dll`: where its service says, else in the driver store.
fn load_core() -> Option<Handle> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    for name in ["nvngx.dll", "_nvngx.dll"] {
        let module = unsafe { GetModuleHandleW(wide(name.as_ref()).as_ptr()) };
        if !module.is_null() {
            return Some(module);
        }
    }
    let mut system = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    let system = PathBuf::from(String::from_utf16_lossy(system.get(..length)?));
    let store = system.join("DriverStore\\FileRepository");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(store)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("nv"))
        .flat_map(|entry| ["nvngx.dll", "_nvngx.dll"].map(|name| entry.path().join(name)))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    found.sort();
    let paths = [
        core_folder().map(|folder| folder.join("_nvngx.dll")),
        core_folder().map(|folder| folder.join("nvngx.dll")),
    ]
    .into_iter()
    .flatten()
    .chain(found.into_iter().rev().map(|(_, path)| path));
    for path in paths {
        let module = unsafe {
            LoadLibraryExW(
                wide(&path).as_ptr(),
                null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        };
        if !module.is_null() {
            return Some(module);
        }
    }
    None
}

/// `FullPath` of the driver service's `NGXCore` key.
fn core_folder() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide("SYSTEM\\CurrentControlSet\\Services\\nvlddmkm\\NGXCore".as_ref());
    let value = wide("FullPath".as_ref());
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = text.iter().position(|&unit| unit == 0)?;
    (code == 0 && length != 0).then(|| String::from_utf16_lossy(&text[..length]).into())
}

unsafe fn start(
    device: Handle,
    setup: &Setup,
    directories: Vec<Vec<u16>>,
    log: Log,
) -> Result<Started, i32> {
    let module = load_core().ok_or(LOAD_FAILED)?;
    let entries = unsafe { Entries::resolve(module) }.ok_or(MISSING_ENTRY_POINT)?;
    let pointers: Vec<*const u16> = directories.iter().map(|path| path.as_ptr()).collect();
    let info = Box::new(CommonInfo {
        paths: PathList {
            paths: pointers.as_ptr(),
            count: pointers.len() as u32,
        },
        internal: null(),
        logging: Logging {
            callback: null(),
            level: 0,
            only_callback: false,
        },
    });
    let data = if setup.log_directory_utf8.is_null() {
        wide(&std::env::temp_dir())
    } else {
        unsafe { crate::sdk_module::wide_path(setup.log_directory_utf8) }.ok_or(INVALID_ARGUMENT)?
    };
    let code = returned(unsafe {
        (entries.init)(
            setup.project_id_utf8,
            0, // a custom engine
            setup.engine_version_utf8,
            data.as_ptr(),
            device,
            API,
            &*info,
        )
    });
    if code != SUCCESS {
        log.say(&format!(
            "NGX did not start on the engine's device: 0x{code:08x}"
        ));
        return Err(INIT_FAILED);
    }
    let capabilities =
        unsafe { Parameters::made(entries.capabilities, entries.destroy) }.map_err(|code| {
            log.say(&format!("NGX gave no capabilities: 0x{code:08x}"));
            INIT_FAILED
        })?;
    let available = |name: &CStr| capabilities.get_int(name).unwrap_or(0) != 0;
    if !available(c"SuperSampling.Available") {
        log.say(&format!(
            "DLSS is not available: 0x{:08x}",
            capabilities
                .get_int(c"SuperSampling.FeatureInitResult")
                .unwrap_or(0)
        ));
        return Err(NOT_SUPPORTED);
    }
    let reconstruction = available(c"SuperSamplingDenoising.Available");
    Ok(Started {
        entries,
        device: device as usize,
        capabilities,
        reconstruction,
        _paths: (directories, pointers, info),
    })
}

/// Starts NGX on `device`, once, and says whether ray reconstruction is there. `directories` are
/// where the models lie.
pub(super) unsafe fn open(
    device: Handle,
    setup: &Setup,
    directories: Vec<Vec<u16>>,
    log: Log,
) -> Result<bool, i32> {
    let mut held = ngx();
    if held.is_none() {
        *held = Some(unsafe { start(device, setup, directories, log) }?);
    }
    let started = held.as_ref().ok_or(INIT_FAILED)?;
    if started.device != device as usize {
        return Err(WRONG_API);
    }
    Ok(started.reconstruction)
}

/// The render size NVIDIA plans for a mode.
pub(super) fn plan(width: u32, height: u32, quality: u32) -> Result<(u32, u32), i32> {
    let held = ngx();
    let parameters = &held.as_ref().ok_or(INIT_FAILED)?.capabilities;
    let quality = *QUALITY_VALUES
        .get(quality as usize)
        .ok_or(INVALID_ARGUMENT)?;
    let callback = parameters
        .get_pointer(c"DLSSOptimalSettingsCallback")
        .filter(|callback| !callback.is_null())
        .ok_or(MISSING_ENTRY_POINT)?;
    parameters.set_uint(c"Width", width);
    parameters.set_uint(c"Height", height);
    parameters.set_int(c"PerfQualityValue", quality);
    parameters.set_int(c"RTXValue", 0);
    let call =
        unsafe { std::mem::transmute::<Handle, unsafe extern "C" fn(Handle) -> Code>(callback) };
    if returned(unsafe { call(parameters.raw) }) != SUCCESS {
        return Err(FEATURE_FAILED);
    }
    match (
        parameters.get_uint(c"OutWidth"),
        parameters.get_uint(c"OutHeight"),
    ) {
        (Some(width), Some(height)) if width != 0 && height != 0 => Ok((width, height)),
        _ => Err(FEATURE_FAILED),
    }
}

/// What a feature was made for: another one of these needs another feature.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Made {
    render: [u32; 2],
    output: [u32; 2],
    flags: i32,
    packed_roughness: bool,
}

/// The model an evaluation asks for, of the technique its guides make it.
fn preset(evaluation: &Evaluation<'_>) -> u32 {
    if evaluation.guides.is_some() {
        evaluation.reconstruction_preset
    } else {
        evaluation.preset
    }
}

/// A feature of NGX's with the parameters it is evaluated by.
struct Feature {
    raw: Handle,
    parameters: Parameters,
    made: Made,
    preset: u32,
    release: unsafe extern "C" fn(Handle) -> Code,
}

impl Drop for Feature {
    fn drop(&mut self) {
        unsafe { (self.release)(self.raw) };
    }
}

unsafe impl Send for Feature {}

/// The features of one context, made by its first evaluations: super resolution and ray
/// reconstruction. The caller has drained what was recorded with them before they go.
#[derive(Default)]
pub(super) struct Features(Mutex<Held>);

#[derive(Default)]
struct Held {
    features: [Option<Feature>; 2],
    /// The command slots whose lists use each of them.
    slots: [u32; 2],
    /// Features of another model than the one now asked for, with the slots that may still use them.
    retired: Vec<(u32, Feature)>,
}

impl Drop for Features {
    fn drop(&mut self) {
        let _one = ngx();
        let made = self.0.get_mut();
        let made = made.unwrap_or_else(std::sync::PoisonError::into_inner);
        *made = Held::default();
    }
}

pub(super) struct Evaluation<'a> {
    pub(super) list: Handle,
    pub(super) frame: &'a Frame,
    pub(super) reset: bool,
    pub(super) quality: u32,
    pub(super) preset: u32,
    pub(super) reconstruction_preset: u32,
    pub(super) sdr: bool,
    pub(super) bias: Handle,
    pub(super) guides: Option<&'a Guides>,
    /// The slot of the list, below 32: everything recorded with it before has run.
    pub(super) slot: u32,
    pub(super) log: Log,
}

fn made(evaluation: &Evaluation<'_>) -> Made {
    let frame = evaluation.frame;
    let record = unsafe { &*frame.record };
    let hdr = !evaluation.sdr;
    let flag = |on: bool, flag: i32| if on { flag } else { 0 };
    Made {
        render: [record.render_width, record.render_height],
        output: [record.output_width, record.output_height],
        flags: MOTION_LOW_RES
            | flag(hdr, IS_HDR)
            | flag(record.camera.depth_inverted != 0, DEPTH_INVERTED)
            | flag(hdr && frame.exposure.resource.is_null(), AUTO_EXPOSURE),
        packed_roughness: evaluation
            .guides
            .is_some_and(|guides| guides.roughness.is_null()),
    }
}

fn create(entries: &Entries, evaluation: &Evaluation<'_>, made: Made) -> Result<Feature, i32> {
    let log = evaluation.log;
    let parameters =
        unsafe { Parameters::made(entries.allocate, entries.destroy) }.map_err(|_| INIT_FAILED)?;
    let quality = *QUALITY_VALUES
        .get(evaluation.quality as usize)
        .ok_or(INVALID_ARGUMENT)?;
    let (id, name, prefix, preset) = match evaluation.guides {
        Some(_) => (
            RAY_RECONSTRUCTION,
            "ray reconstruction",
            "RayReconstruction",
            evaluation.reconstruction_preset,
        ),
        None => (
            SUPER_SAMPLING,
            "super resolution",
            "DLSS",
            evaluation.preset,
        ),
    };
    for mode in MODES {
        if let Ok(hint) = CString::new(format!("{prefix}.Hint.Render.Preset.{mode}")) {
            parameters.set_uint(&hint, preset);
        }
    }
    for (name, value) in [
        (c"CreationNodeMask", 1),
        (c"VisibilityNodeMask", 1),
        (c"Width", made.render[0]),
        (c"Height", made.render[1]),
        (c"OutWidth", made.output[0]),
        (c"OutHeight", made.output[1]),
    ] {
        parameters.set_uint(name, value);
    }
    parameters.set_int(c"PerfQualityValue", quality);
    parameters.set_int(c"DLSS.Feature.Create.Flags", made.flags);
    parameters.set_int(c"DLSS.Enable.Output.Subrects", 0);
    if evaluation.guides.is_some() {
        parameters.set_int(c"DLSS.Denoise.Mode", 1);
        parameters.set_uint(c"DLSS.Roughness.Mode", u32::from(made.packed_roughness));
        parameters.set_uint(c"DLSS.Use.HW.Depth", 1);
    }
    let mut raw = null_mut();
    let code = returned(unsafe { (entries.create)(evaluation.list, id, parameters.raw, &mut raw) });
    log.say(&format!(
        "DLSS {name} made by NGX for {}x{} to {}x{}, preset {preset}: 0x{code:08x}",
        made.render[0], made.render[1], made.output[0], made.output[1]
    ));
    if code != SUCCESS || raw.is_null() {
        return Err(FEATURE_FAILED);
    }
    Ok(Feature {
        raw,
        parameters,
        made,
        preset,
        release: entries.release,
    })
}

impl Features {
    /// Records one evaluation: ray reconstruction with guides, super resolution without.
    pub(super) fn evaluate(&self, evaluation: &Evaluation<'_>) -> i32 {
        let held = ngx();
        let Some(started) = held.as_ref() else {
            return INIT_FAILED;
        };
        let wanted = made(evaluation);
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Held {
            features,
            slots,
            retired,
        } = &mut *held;
        let bit = 1u32 << evaluation.slot;
        for (slots, _) in retired.iter_mut() {
            *slots &= !bit;
        }
        retired.retain(|(slots, _)| *slots != 0);
        let which = usize::from(evaluation.guides.is_some());
        let slot = &mut features[which];
        // Another model is another feature. Lists on their way keep the old one.
        if slot
            .as_ref()
            .is_some_and(|feature| feature.made == wanted && feature.preset != preset(evaluation))
            && let Some(feature) = slot.take()
        {
            let used = std::mem::take(&mut slots[which]) & !bit;
            if used != 0 {
                retired.push((used, feature));
            }
        }
        let mut reset = evaluation.reset;
        let feature = match slot {
            // Lists that use the old one may still run; the caller makes a context for a new size.
            Some(feature) if feature.made != wanted => return STALE_RESOURCES,
            Some(feature) => &*feature,
            None => match create(&started.entries, evaluation, wanted) {
                Ok(feature) => {
                    reset = true;
                    slot.insert(feature)
                }
                Err(result) => return result,
            },
        };
        slots[which] |= bit;
        let frame = evaluation.frame;
        let record = unsafe { &*frame.record };
        let parameters = &feature.parameters;
        for (name, texture) in [
            (c"Color", frame.color.resource),
            (c"Output", frame.output.resource),
            (c"Depth", frame.depth.resource),
            (c"MotionVectors", frame.motion.resource),
            (c"ExposureTexture", frame.exposure.resource),
            (c"DLSS.Input.Bias.Current.Color.Mask", evaluation.bias),
        ] {
            parameters.set_texture(name, texture);
        }
        let one_if_zero = |value: f32| if value == 0.0 { 1.0 } else { value };
        for (name, value) in [
            (c"Jitter.Offset.X", frame.jitter_x),
            (c"Jitter.Offset.Y", frame.jitter_y),
            (c"MV.Scale.X", one_if_zero(frame.motion_scale_x)),
            (c"MV.Scale.Y", one_if_zero(frame.motion_scale_y)),
            (c"DLSS.Pre.Exposure", one_if_zero(frame.pre_exposure)),
            (c"DLSS.Exposure.Scale", 1.0),
            (c"Sharpness", 0.0),
            (c"FrameTimeDeltaInMsec", record.frame_time_ms),
        ] {
            parameters.set_float(name, value);
        }
        parameters.set_int(c"Reset", i32::from(reset));
        parameters.set_uint(c"DLSS.Render.Subrect.Dimensions.Width", record.render_width);
        parameters.set_uint(
            c"DLSS.Render.Subrect.Dimensions.Height",
            record.render_height,
        );
        if let Some(guides) = evaluation.guides {
            for (name, texture) in [
                (c"DLSS.Input.DiffuseAlbedo", guides.diffuse_albedo),
                (c"DLSS.Input.SpecularAlbedo", guides.specular_albedo),
                (c"GBuffer.Normals", guides.normals),
                (c"GBuffer.Roughness", guides.roughness),
                (c"DLSSD.SpecularHitDistance", guides.specular_hit_distance),
                (c"GBuffer.SpecularMvec", guides.specular_motion),
            ] {
                parameters.set_texture(name, texture);
            }
            // Read while the call below runs.
            for (name, matrix) in [
                (c"WorldToViewMatrix", &record.camera.world_to_view),
                (c"ViewToClipMatrix", &record.camera.view_to_clip),
            ] {
                parameters.set_pointer(name, matrix.as_ptr().cast_mut().cast());
            }
        }
        let code = returned(unsafe {
            (started.entries.evaluate)(evaluation.list, feature.raw, parameters.raw, null())
        });
        if code == SUCCESS {
            OK
        } else {
            evaluation
                .log
                .say(&format!("DLSS was not evaluated by NGX: 0x{code:08x}"));
            FEATURE_FAILED
        }
    }
}
