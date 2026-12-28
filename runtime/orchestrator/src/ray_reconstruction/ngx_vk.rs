// SPDX-License-Identifier: MIT
//! DLSS Ray Reconstruction on the engine's Vulkan device through NGX, without Streamline: NVIDIA's
//! "DLSS Programming Guide" (sections 2.3, 3.4, 5.2 to 5.6) and "DLSS-RR Integration Guide"
//! (chapters 3 and 5). The driver's entry points are called as runtime/vulkan/ngx calls them; the
//! wrappers of NVIDIA's static library are not linked.
//!
//! What an engine enables for it is asked before a device is there. NGX is started once for each
//! device and shared by its contexts. A network is made for one size, quality and model; another one
//! takes its place, and the old one goes once the engine's timeline has passed its last use.
use super::Capability;
use crate::dlss_ngx::{
    API, Code, CommonInfo, Description, Handle, Parameters, RAY_RECONSTRUCTION, SUCCESS, entries,
    load_core, returned, wide,
};
use crate::dx12_vulkan_platform::typed;
use crate::input_dump::Log;
use crate::sdk_module::wide_path;
use crate::sync::lock;
use crate::sys::*;
use crate::vulkan_sr_inputs::Range;
use ash::vk;
use rsf_game_sys::backend_result::{ABI_MISMATCH, INVALID_ARGUMENT};
use rsf_game_sys::ffi_util::checked;
use rsf_game_sys::rsf_camera_frame;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

pub(super) const NAME: &str = "DLSS Ray Reconstruction";
const MODEL: &str = "nvngx_dlssd.dll";
const NOT_IMPLEMENTED: Code = 0xBAD0_0012;

/// What NVIDIA's own wrapper answers where a driver has no query for it, and what the managed
/// runtime uses (NgxSession.cs).
const INSTANCE_EXTENSIONS: [&CStr; 1] = [c"VK_KHR_get_physical_device_properties2"];
const DEVICE_EXTENSIONS: [&CStr; 4] = [
    c"VK_NVX_binary_import",
    c"VK_NVX_image_view_handle",
    c"VK_KHR_buffer_device_address",
    c"VK_KHR_push_descriptor",
];

/// `NVSDK_NGX_FeatureDiscoveryInfo`, for an application known by its project.
#[repr(C)]
pub(super) struct Discovery {
    sdk: i32,
    pub(super) feature: i32,
    identifier: i32,
    pub(super) project: *const c_char,
    engine: i32,
    engine_version: *const c_char,
    data: *const u16,
    info: *const CommonInfo,
}

/// `NVSDK_NGX_FeatureRequirement`.
#[repr(C)]
pub(super) struct Requirement {
    pub(super) unsupported: u32,
    architecture: u32,
    system: [c_char; 255],
}

/// `NVSDK_NGX_Resource_VK` of an image view.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Resource {
    pub(super) view: u64,
    pub(super) image: u64,
    pub(super) aspect: u32,
    mip: u32,
    mips: u32,
    layer: u32,
    layers: u32,
    pub(super) format: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    kind: i32,
    pub(super) writable: bool,
}

const _: () = {
    assert!(size_of::<Discovery>() == 56);
    assert!(std::mem::offset_of!(Discovery, data) == 40);
    assert!(size_of::<Requirement>() == 264);
    assert!(size_of::<Resource>() == 56);
    assert!(std::mem::offset_of!(Resource, kind) == 48);
};

impl Resource {
    fn of(image: &rsf_rrvk_image, writable: bool) -> Self {
        let aspect = if super::vulkan::has_depth(image.format) {
            vk::ImageAspectFlags::DEPTH
        } else {
            vk::ImageAspectFlags::COLOR
        };
        Self {
            view: image.view,
            image: image.image,
            aspect: aspect.as_raw(),
            mips: 1,
            layers: 1,
            format: image.format,
            width: image.width,
            height: image.height,
            writable,
            ..Self::default()
        }
    }
}

entries! {
    init: c"NVSDK_NGX_VULKAN_Init_ProjectID"(
        *const c_char, i32, *const c_char, *const u16, Handle, Handle, Handle, i32, *const CommonInfo
    );
    shutdown: c"NVSDK_NGX_VULKAN_Shutdown1"(Handle, *mut i32);
    capabilities: c"NVSDK_NGX_VULKAN_GetCapabilityParameters"(*mut Handle);
    allocate: c"NVSDK_NGX_VULKAN_AllocateParameters"(*mut Handle);
    destroy: c"NVSDK_NGX_VULKAN_DestroyParameters"(Handle);
    create: c"NVSDK_NGX_VULKAN_CreateFeature1"(Handle, Handle, i32, Handle, *mut Handle);
    evaluate: c"NVSDK_NGX_VULKAN_EvaluateFeature"(Handle, Handle, Handle, *const c_void);
    release: c"NVSDK_NGX_VULKAN_ReleaseFeature"(Handle);
}

type Extensions = *const vk::ExtensionProperties;

/// The questions that need no device. A driver may lack them.
#[derive(Clone, Copy)]
pub(super) struct Queries {
    pub(super) support:
        Option<unsafe extern "C" fn(Handle, Handle, *const Discovery, *mut Requirement) -> Code>,
    pub(super) instance:
        Option<unsafe extern "C" fn(*const Discovery, *mut u32, *mut Extensions) -> Code>,
    pub(super) device: Option<
        unsafe extern "C" fn(Handle, Handle, *const Discovery, *mut u32, *mut Extensions) -> Code,
    >,
}

/// The driver's NGX.
#[derive(Clone, Copy)]
pub(super) struct Ngx {
    pub(super) entries: Entries,
    pub(super) queries: Queries,
}

fn missing(text: impl std::fmt::Display) -> Capability {
    Capability::no(RSF_RR_REASON_RUNTIME_MISSING, format!("{NAME}: {text}."))
}

fn refused(text: impl std::fmt::Display) -> Capability {
    Capability::no(RSF_RR_REASON_REFUSED, format!("{NAME}: {text}."))
}

impl Ngx {
    pub(super) fn load() -> Result<Self, Capability> {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        let module =
            load_core().ok_or_else(|| missing("NVIDIA's driver with NGX is not installed"))?;
        let entries = unsafe { Entries::resolve(module) }
            .ok_or_else(|| missing("NVIDIA's driver has no NGX for Vulkan"))?;
        let find = |name: &CStr| -> rsf_vk_function {
            unsafe {
                std::mem::transmute::<Option<unsafe extern "system" fn() -> isize>, rsf_vk_function>(
                    GetProcAddress(module, name.as_ptr().cast()),
                )
            }
        };
        // Each name is paired with the field's signature.
        let queries = unsafe {
            Queries {
                support: typed(find(c"NVSDK_NGX_VULKAN_GetFeatureRequirements")),
                instance: typed(find(
                    c"NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements",
                )),
                device: typed(find(
                    c"NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements",
                )),
            }
        };
        Ok(Self { entries, queries })
    }

    /// Whether this card, driver and Windows can run it, by NVIDIA's own answer.
    pub(super) fn support(&self, place: &Place, instance: Handle, physical: Handle) -> Capability {
        let there = || Capability::there(format!("{NAME} can run."));
        let Some(ask) = self.queries.support else {
            return there(); // Starting it answers the same later.
        };
        let mut answer = Requirement {
            unsupported: 0,
            architecture: 0,
            system: [0; 255],
        };
        let _one = calls();
        let code = returned(unsafe { ask(instance, physical, &place.discovery(), &mut answer) });
        match code {
            NOT_IMPLEMENTED => there(),
            SUCCESS if answer.unsupported == 0 => there(),
            SUCCESS => {
                let reasons: Vec<_> = [
                    (1, "NVIDIA's library cannot check it"),
                    (2, "the graphics driver is too old"),
                    (4, "it needs an NVIDIA RTX card"),
                    (8, "Windows is too old"),
                    (16, "the driver does not have it"),
                ]
                .into_iter()
                .filter(|(bit, _)| answer.unsupported & bit != 0)
                .map(|(_, reason)| reason)
                .collect();
                if reasons.is_empty() {
                    return refused(format_args!("refused with 0x{:x}", answer.unsupported));
                }
                refused(reasons.join(", "))
            }
            code => refused(format_args!("NVIDIA's library answered 0x{code:08x}")),
        }
    }

    pub(super) fn instance_extensions(&self, place: &Place) -> Result<Vec<CString>, Capability> {
        let _one = calls();
        named(&INSTANCE_EXTENSIONS, |count, list| {
            let ask = self.queries.instance?;
            Some(returned(unsafe { ask(&place.discovery(), count, list) }))
        })
    }

    pub(super) fn device_extensions(
        &self,
        place: &Place,
        instance: Handle,
        physical: Handle,
    ) -> Result<Vec<CString>, Capability> {
        let _one = calls();
        named(&DEVICE_EXTENSIONS, |count, list| {
            let ask = self.queries.device?;
            Some(returned(unsafe {
                ask(instance, physical, &place.discovery(), count, list)
            }))
        })
    }
}

/// The extensions a query names, or the known ones where the driver has no such query.
fn named(
    known: &[&CStr],
    ask: impl FnOnce(&mut u32, &mut Extensions) -> Option<Code>,
) -> Result<Vec<CString>, Capability> {
    // More than any driver has: a count beyond it is not one.
    const MOST: u32 = 256;
    let (mut count, mut list) = (0, null());
    match ask(&mut count, &mut list) {
        None | Some(NOT_IMPLEMENTED) => Ok(known.iter().map(|&name| name.to_owned()).collect()),
        Some(SUCCESS) if count == 0 => Ok(Vec::new()),
        Some(SUCCESS) if count <= MOST && !list.is_null() => {
            let list = unsafe { std::slice::from_raw_parts(list, count as usize) };
            list.iter()
                .map(|it| it.extension_name_as_c_str().map(CStr::to_owned))
                .collect::<Result<_, _>>()
                .map_err(|_| refused("NVIDIA's library named an extension without an end"))
        }
        Some(code) => Err(refused(format_args!(
            "NVIDIA's library named no Vulkan extensions: 0x{code:08x}, {count}"
        ))),
    }
}

/// Where NGX looks and writes, and who asks. It may look a model up later by these.
pub(super) struct Place {
    project: CString,
    engine: CString,
    data: Vec<u16>,
    directory: Option<PathBuf>,
    _paths: (Vec<u16>, Vec<*const u16>),
    info: Box<CommonInfo>,
}

// The pointers are into its own allocations, which nothing changes.
unsafe impl Send for Place {}
unsafe impl Sync for Place {}

impl Place {
    pub(super) unsafe fn read(runtime: *const rsf_rrvk_runtime) -> Result<Self, i32> {
        let runtime = unsafe { checked(runtime) }.ok_or(INVALID_ARGUMENT)?;
        if runtime.abi_version != RSF_RRVK_ABI_VERSION {
            return Err(ABI_MISMATCH);
        }
        if runtime.project_id_utf8.is_null() {
            return Err(INVALID_ARGUMENT);
        }
        let data = if runtime.log_directory_utf8.is_null() {
            wide(&std::env::temp_dir())
        } else {
            unsafe { wide_path(runtime.log_directory_utf8) }.ok_or(INVALID_ARGUMENT)?
        };
        let path = if runtime.directory_utf8.is_null() {
            Vec::new()
        } else {
            unsafe { wide_path(runtime.directory_utf8) }.ok_or(INVALID_ARGUMENT)?
        };
        let directory = (!path.is_empty())
            .then(|| PathBuf::from(String::from_utf16_lossy(&path[..path.len() - 1])));
        let pointers: Vec<_> = directory.iter().map(|_| path.as_ptr()).collect();
        let info = Box::new(CommonInfo::over(&pointers));
        Ok(Self {
            project: unsafe { CStr::from_ptr(runtime.project_id_utf8) }.to_owned(),
            engine: unsafe { crate::copy_c_string(runtime.engine_version_utf8, c"") },
            data,
            directory,
            _paths: (path, pointers),
            info,
        })
    }

    /// A folder without the model is said as that, before NGX is asked.
    pub(super) fn model(&self) -> Result<(), Capability> {
        match &self.directory {
            Some(directory) if !directory.join(MODEL).is_file() => {
                Err(missing(format_args!("{MODEL} is not there")))
            }
            _ => Ok(()),
        }
    }

    fn discovery(&self) -> Discovery {
        Discovery {
            sdk: API,
            feature: RAY_RECONSTRUCTION,
            identifier: 1, // by project
            project: self.project.as_ptr(),
            engine: 0, // a custom engine
            engine_version: self.engine.as_ptr(),
            data: self.data.as_ptr(),
            info: &*self.info,
        }
    }
}

type Running = Vec<(usize, Weak<Started>)>;

/// The devices NGX runs on. NGX may be called by one thread at a time, so whoever calls it holds
/// this.
static RUNNING: Mutex<Running> = Mutex::new(Vec::new());

fn calls() -> MutexGuard<'static, Running> {
    lock(&RUNNING)
}

/// NGX on one device. The last holder lets go of it while it holds `calls`.
pub(super) struct Started {
    entries: Entries,
    device: Handle,
    capabilities: Option<Parameters>,
    /// Somebody else in this process uses it on this device as well.
    shared: AtomicBool,
    _place: Place,
}

// Used under `calls` alone.
unsafe impl Send for Started {}
unsafe impl Sync for Started {}

impl Drop for Started {
    fn drop(&mut self) {
        self.capabilities = None;
        if !*self.shared.get_mut() {
            let mut left = 0;
            returned(unsafe { (self.entries.shutdown)(self.device, &mut left) });
        }
    }
}

impl Started {
    fn new(
        ngx: &Ngx,
        place: Place,
        [instance, physical, device]: [Handle; 3],
        shared: bool,
    ) -> Result<Self, Capability> {
        let entries = ngx.entries;
        let code = returned(unsafe {
            (entries.init)(
                place.project.as_ptr(),
                0, // a custom engine
                place.engine.as_ptr(),
                place.data.as_ptr(),
                instance,
                physical,
                device,
                API,
                &*place.info,
            )
        });
        if code != SUCCESS {
            return Err(refused(format_args!(
                "NGX did not start on the device: 0x{code:08x}"
            )));
        }
        // From here on dropping it ends NGX again.
        let mut started = Self {
            entries,
            device,
            capabilities: None,
            shared: AtomicBool::new(shared),
            _place: place,
        };
        let capabilities = unsafe { Parameters::made(entries.capabilities, entries.destroy) }
            .map_err(|code| refused(format_args!("NGX gave no capabilities: 0x{code:08x}")))?;
        let number = |name: &CStr| capabilities.get_int(name).unwrap_or(0);
        if number(c"SuperSamplingDenoising.Available") == 0 {
            if number(c"SuperSamplingDenoising.NeedsUpdatedDriver") != 0 {
                return Err(refused(format_args!(
                    "it needs graphics driver {}.{:02} or later",
                    number(c"SuperSamplingDenoising.MinDriverVersionMajor"),
                    number(c"SuperSamplingDenoising.MinDriverVersionMinor"),
                )));
            }
            return Err(refused(format_args!(
                "it is not available on this device: 0x{:08x}",
                number(c"SuperSamplingDenoising.FeatureInitResult")
            )));
        }
        started.capabilities = Some(capabilities);
        Ok(started)
    }
}

/// What a network was made for: another one of these needs another network.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Made {
    pub(super) render: [u32; 2],
    pub(super) output: [u32; 2],
    /// One of `QUALITY_VALUES`.
    pub(super) quality: i32,
    pub(super) flags: i32,
    pub(super) packed_roughness: bool,
    pub(super) preset: u32,
}

/// The images by the names NGX reads them under. The picture is the last.
pub(super) const TEXTURES: [&CStr; 10] = [
    c"Color",
    c"Depth",
    c"MotionVectors",
    c"GBuffer.Normals",
    c"GBuffer.Roughness",
    c"DLSS.Input.DiffuseAlbedo",
    c"DLSS.Input.SpecularAlbedo",
    c"DLSSD.SpecularHitDistance",
    c"GBuffer.SpecularMvec",
    c"Output",
];

pub(super) struct Evaluation<'a> {
    pub(super) commands: Handle,
    pub(super) made: Made,
    /// By `TEXTURES`.
    pub(super) images: [Option<&'a rsf_rrvk_image>; TEXTURES.len()],
    pub(super) camera: &'a rsf_camera_frame,
    /// Makes the motion that of a pixel to its place in the last frame, in render pixels.
    pub(super) motion_scale: [f32; 2],
    pub(super) pre_exposure: f32,
    pub(super) reset: bool,
}

/// A feature of NGX's with the parameters it is evaluated by.
struct Network {
    raw: Handle,
    parameters: Parameters,
    /// What the parameters point to.
    resources: Box<[Resource; TEXTURES.len()]>,
    made: Made,
    release: unsafe extern "C" fn(Handle) -> Code,
}

impl Drop for Network {
    fn drop(&mut self) {
        returned(unsafe { (self.release)(self.raw) });
    }
}

/// DLSS Ray Reconstruction for one context.
pub(super) struct Dlss {
    /// None only while it is dropped.
    started: Option<Arc<Started>>,
    log: Log,
    /// Each with the timeline's value of its last use.
    current: Option<(u64, Network)>,
    retired: Vec<(u64, Network)>,
}

unsafe impl Send for Dlss {}

impl Drop for Dlss {
    fn drop(&mut self) {
        let _one = calls();
        self.current = None;
        self.retired.clear();
        self.started = None;
    }
}

impl Dlss {
    /// Starts NGX on the device, or takes the one that runs there.
    pub(super) fn open(
        ngx: &Ngx,
        place: Place,
        handles: [Handle; 3],
        shared: bool,
        log: Log,
    ) -> Result<Self, Capability> {
        let mut running = calls();
        running.retain(|(_, started)| started.strong_count() != 0);
        let device = handles[2];
        let known = running
            .iter()
            .find(|(of, _)| *of == device as usize)
            .and_then(|(_, started)| started.upgrade());
        let started = match known {
            Some(started) => {
                started.shared.fetch_or(shared, Ordering::Relaxed);
                started
            }
            None => {
                let started = Arc::new(Started::new(ngx, place, handles, shared)?);
                running.push((device as usize, Arc::downgrade(&started)));
                started
            }
        };
        Ok(Self {
            started: Some(started),
            log,
            current: None,
            retired: Vec::new(),
        })
    }

    /// The render size NVIDIA plans and the range it allows.
    pub(super) fn plan(&self, output: [u32; 2], quality: u32) -> Option<Result<Range, i32>> {
        let _one = calls();
        let capabilities = self.started.as_ref()?.capabilities.as_ref()?;
        let [width, height] = output;
        Some(capabilities.plan(c"DLSSDOptimalSettingsCallback", width, height, quality))
    }

    /// Lets go of what the engine's submissions up to `completed` were the last to use.
    pub(super) fn collect(&mut self, completed: u64) {
        if self.retired.iter().any(|(last, _)| *last <= completed) {
            let _one = calls();
            self.retired.retain(|(last, _)| *last > completed);
        }
    }

    /// Leaves the network to the submissions that may still use it. The next evaluation makes one.
    pub(super) fn retire(&mut self) {
        self.retired.extend(self.current.take());
    }

    /// Records one evaluation, which the engine's timeline ends with `value`.
    pub(super) fn evaluate(
        &mut self,
        evaluation: &Evaluation<'_>,
        value: u64,
    ) -> Result<(), String> {
        let started = self.started.as_ref().ok_or("NGX is not there")?;
        let entries = started.entries;
        let _one = calls();
        let mut reset = evaluation.reset;
        if let Some(old) = self
            .current
            .take_if(|(_, network)| network.made != evaluation.made)
        {
            self.retired.push(old);
        }
        let (last, network) = match &mut self.current {
            Some(current) => current,
            none => {
                reset = true;
                let network = network(&entries, started.device, evaluation, self.log)?;
                none.insert((value, network))
            }
        };
        *last = value;
        network.fill(evaluation, reset);
        let code = returned(unsafe {
            (entries.evaluate)(
                evaluation.commands,
                network.raw,
                network.parameters.raw,
                null(),
            )
        });
        if code != SUCCESS {
            return Err(format!("NGX did not evaluate it: 0x{code:08x}"));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.retired.len()
    }
}

/// Records the making of a network.
fn network(
    entries: &Entries,
    device: Handle,
    evaluation: &Evaluation<'_>,
    log: Log,
) -> Result<Network, String> {
    let made = evaluation.made;
    let parameters = unsafe { Parameters::made(entries.allocate, entries.destroy) }
        .map_err(|code| format!("NGX gave no parameters: 0x{code:08x}"))?;
    parameters.describe(&Description {
        prefix: "RayReconstruction",
        preset: made.preset,
        render: made.render,
        output: made.output,
        quality: made.quality,
        flags: made.flags,
        packed_roughness: Some(made.packed_roughness),
    });
    let mut raw = null_mut();
    let code = returned(unsafe {
        (entries.create)(
            device,
            evaluation.commands,
            RAY_RECONSTRUCTION,
            parameters.raw,
            &mut raw,
        )
    });
    let [from, to] = [made.render, made.output].map(|[width, height]| format!("{width}x{height}"));
    log.say(&format!(
        "{NAME} made by NGX on Vulkan for {from} to {to}, preset {}: 0x{code:08x}",
        made.preset
    ));
    if code != SUCCESS || raw.is_null() {
        return Err(format!(
            "NGX made no network for {from} to {to}: 0x{code:08x}"
        ));
    }
    Ok(Network {
        raw,
        parameters,
        resources: Box::default(),
        made,
        release: entries.release,
    })
}

impl Network {
    /// Sets everything a frame may change, since the parameters keep what the last one set.
    fn fill(&mut self, evaluation: &Evaluation<'_>, reset: bool) {
        let parameters = &self.parameters;
        let picture = TEXTURES.len() - 1;
        for (at, (name, image)) in TEXTURES.iter().zip(evaluation.images).enumerate() {
            let pointer = match image {
                Some(image) => {
                    self.resources[at] = Resource::of(image, at == picture);
                    (&raw mut self.resources[at]).cast()
                }
                None => null_mut(),
            };
            parameters.set_pointer(name, pointer);
        }
        let camera = evaluation.camera;
        for (name, value) in [
            (c"Jitter.Offset.X", camera.jitter_pixels[0]),
            (c"Jitter.Offset.Y", camera.jitter_pixels[1]),
            (c"MV.Scale.X", evaluation.motion_scale[0]),
            (c"MV.Scale.Y", evaluation.motion_scale[1]),
            (c"DLSS.Pre.Exposure", evaluation.pre_exposure),
            (c"DLSS.Exposure.Scale", 1.0),
            (c"Sharpness", 0.0),
            (c"FrameTimeDeltaInMsec", camera.frame_time_seconds * 1000.0),
        ] {
            parameters.set_float(name, value);
        }
        parameters.set_int(c"Reset", i32::from(reset));
        let [width, height] = self.made.render;
        parameters.set_uint(c"DLSS.Render.Subrect.Dimensions.Width", width);
        parameters.set_uint(c"DLSS.Render.Subrect.Dimensions.Height", height);
        // Read while the evaluation is recorded.
        for (name, matrix) in [
            (c"WorldToViewMatrix", &camera.world_to_view),
            (c"ViewToClipMatrix", &camera.view_to_clip),
        ] {
            parameters.set_pointer(name, matrix.as_ptr().cast_mut().cast());
        }
    }
}
