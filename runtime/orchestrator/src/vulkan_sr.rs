// SPDX-License-Identifier: MIT
use crate::ffx_version::{self, MAX_VERSIONS, Version};
use crate::sdk_module::{FFX_CONTEXT_EXPORTS, FIDELITYFX_DLL, Loader, SdkModule};
use crate::sharpening_policy;
use crate::sr_session::has_capacity;
use crate::sys::*;
use crate::vulkan_dispatch::{promoted_device_proc_alias, succeeded};
use crate::vulkan_fg_copy::{Barrier, BarrierFn, CopyFn, ImageCopy, TRANSFER_SRC, UNDEFINED};
use crate::vulkan_fg_resources::Image as OwnedImage;
use crate::vulkan_fg_resources::Platform as ImageOps;
use crate::vulkan_fg_resources::{MemoryChoice, ensure_image_with_memory, release_image};
use crate::vulkan_sr_inputs::{EngineInputs, Range, ULTRA_PERFORMANCE, exposure_there};
use crate::vulkan_sr_split::normalize_frame;
use ash::vk;
use rsf_game_sys::backend_result::{
    ABI_MISMATCH, INIT_FAILED, INVALID_ARGUMENT, MISSING_ENTRY_POINT, NOT_COMPILED, NOT_READY,
    NOT_SUPPORTED, WRONG_API,
};
use rsf_game_sys::{
    RSF_FRAME_FLAG_RESET, RSF_GAME_CAMERA_ABI_VERSION, RSF_GAME_FRAME_ABI_VERSION, rsf_frame_record,
};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::{LazyLock, Mutex};

// Vulkan C ABI values, checked against the native headers at the graphics bridge.
const R8_UNORM: u32 = vk::Format::R8_UNORM.as_raw() as u32;
pub(super) const RG16_FLOAT: u32 = vk::Format::R16G16_SFLOAT.as_raw() as u32;
pub(super) const RGBA16_FLOAT: u32 = vk::Format::R16G16B16A16_SFLOAT.as_raw() as u32;
pub(super) const R32_FLOAT: u32 = vk::Format::R32_SFLOAT.as_raw() as u32;
const D32_FLOAT: u32 = vk::Format::D32_SFLOAT.as_raw() as u32;
const D32_S8: u32 = vk::Format::D32_SFLOAT_S8_UINT.as_raw() as u32;
pub(super) const SHADER_READ: u32 = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw() as u32;
pub(super) const TRANSFER_DST: u32 = vk::ImageLayout::TRANSFER_DST_OPTIMAL.as_raw() as u32;
pub(super) const GENERAL: u32 = vk::ImageLayout::GENERAL.as_raw() as u32;
pub(super) const TRANSFER_SRC_USAGE: u32 = vk::ImageUsageFlags::TRANSFER_SRC.as_raw();
pub(super) const TRANSFER_DST_USAGE: u32 = vk::ImageUsageFlags::TRANSFER_DST.as_raw();
pub(super) const SAMPLED_USAGE: u32 = vk::ImageUsageFlags::SAMPLED.as_raw();
pub(super) const STORAGE_USAGE: u32 = vk::ImageUsageFlags::STORAGE.as_raw();
const SHADER_READ_ACCESS: u32 = vk::AccessFlags::SHADER_READ.as_raw();
const SHADER_WRITE_ACCESS: u32 = vk::AccessFlags::SHADER_WRITE.as_raw();
const TRANSFER_READ_ACCESS: u32 = vk::AccessFlags::TRANSFER_READ.as_raw();
const TRANSFER_WRITE_ACCESS: u32 = vk::AccessFlags::TRANSFER_WRITE.as_raw();

const FFX_HDR: u32 = 1;
const FFX_JITTER_CANCELLATION: u32 = 4;
const FFX_INVERTED_DEPTH: u32 = 8;
const FFX_INFINITE_DEPTH: u32 = 16;
const FFX_AUTO_EXPOSURE: u32 = 32;
const FFX_DEVICE_NAMES: [&CStr; 9] = [
    c"vkCreateImage",
    c"vkDestroyImage",
    c"vkGetImageMemoryRequirements",
    c"vkAllocateMemory",
    c"vkFreeMemory",
    c"vkBindImageMemory",
    c"vkCmdPipelineBarrier",
    c"vkCmdClearColorImage",
    c"vkCmdCopyImage",
];
type FfxExports = [rsf_vk_function; FFX_CONTEXT_EXPORTS.len()];
type FfxDeviceEntries = [rsf_vk_function; FFX_DEVICE_NAMES.len()];
pub(super) const SHARPENING_VENDOR: u32 = 4;

type Setup = rsf_srvk_setup;
type Frame = rsf_srvk_frame;
type Image = rsf_srvk_image;
type Device = *mut c_void;

unsafe fn setup_admit(setup: *const Setup) -> i32 {
    if !unsafe { has_capacity(setup) } {
        return INVALID_ARGUMENT;
    }
    let s = unsafe { &*setup };
    if s.abi_version != RSF_SRVK_ABI_VERSION {
        return ABI_MISMATCH;
    }
    let quality_choices = crate::sr_choices::sr_quality(s.backend);
    if s.instance.is_null()
        || s.physical_device.is_null()
        || s.device.is_null()
        || s.device_proc.is_none()
        || s.instance_proc.is_none()
        || (s.runtime_directory_utf8.is_null() && s.backend != RSF_SR_STUAA)
        || s.output_width == 0
        || s.output_height == 0
        || s.quality >= 32
        || quality_choices & (1 << s.quality) == 0
        || s.depth_inverted > 1
        || s.depth_infinite > 1
        || s.motion_jittered > 1
    {
        return INVALID_ARGUMENT;
    }
    if matches!(
        s.backend,
        RSF_SR_DLSS | RSF_SR_XESS | RSF_SR_FSR2 | RSF_SR_FSR3 | RSF_SR_STUAA
    ) {
        0
    } else {
        NOT_SUPPORTED
    }
}

pub(super) fn valid_image(
    image: &Image,
    device: Device,
    extent: [u32; 2],
    layout: u32,
    formats: &[u32],
) -> bool {
    image.device == device
        && image.image != 0
        && [image.width, image.height] == extent
        && image.layout == layout
        && formats.contains(&image.format)
}

unsafe fn fallback_admit(call: *const rsf_srvk_fallback) -> i32 {
    if !unsafe { has_capacity(call) } {
        return INVALID_ARGUMENT;
    }
    let call = unsafe { &*call };
    if call.abi_version != RSF_SRVK_ABI_VERSION {
        return ABI_MISMATCH;
    }
    let source = &call.color;
    let output = &call.output;
    if call.instance.is_null()
        || call.physical_device.is_null()
        || call.device.is_null()
        || call.instance_proc.is_none()
        || call.device_proc.is_none()
        || call.command_buffer.is_null()
        || !valid_image(
            source,
            call.device,
            [source.width, source.height],
            SHADER_READ,
            &[RGBA16_FLOAT],
        )
        || !valid_image(
            output,
            call.device,
            [output.width, output.height],
            TRANSFER_DST,
            &[RGBA16_FLOAT],
        )
        || source.image == output.image
        || source.copy_source == 0
        || [source.width, source.height, output.width, output.height]
            .into_iter()
            .any(|dim| dim == 0 || dim > i32::MAX as u32)
    {
        return INVALID_ARGUMENT;
    }
    0
}

pub(super) fn valid_frame_record(
    setup: &Setup,
    frame: &Frame,
    record: &rsf_frame_record,
    render: [u32; 2],
    output: [u32; 2],
) -> bool {
    let camera = &record.camera;
    !(render.contains(&0)
        || record.abi_version != RSF_GAME_FRAME_ABI_VERSION
        || camera.struct_size < size_of_val(camera) as u32
        || camera.abi_version != RSF_GAME_CAMERA_ABI_VERSION
        || record.session_id == 0
        || record.frame_id == 0
        || [record.render_width, record.render_height] != render
        || [record.output_width, record.output_height] != output
        || [camera.render_width, camera.render_height] != render
        || [camera.output_width, camera.output_height] != output
        || camera.depth_inverted != setup.depth_inverted
        || camera.motion_jittered != setup.motion_jittered
        || !record.frame_time_ms.is_finite()
        || record.frame_time_ms <= 0.0
        || !frame.motion_scale_x.is_finite()
        || !frame.motion_scale_y.is_finite()
        || frame.motion_scale_x == 0.0
        || frame.motion_scale_y == 0.0
        || !frame.pre_exposure.is_finite()
        || frame.pre_exposure <= 0.0
        || !camera.near_plane.is_finite()
        || camera.near_plane <= 0.0
        || !camera.far_plane.is_finite()
        || camera.far_plane < 0.0
        || (setup.depth_infinite == 0 && camera.far_plane <= camera.near_plane)
        || !(0.0..=std::f32::consts::PI).contains(&camera.vertical_fov_radians)
        || camera.vertical_fov_radians == 0.0
        || !camera.jitter_pixels.into_iter().all(f32::is_finite))
}

unsafe fn frame_admit(setup: &Setup, frame: &Frame, planned: [u32; 2]) -> i32 {
    if !unsafe { has_capacity(frame.record) } {
        return INVALID_ARGUMENT;
    }
    let record = unsafe { &*frame.record };
    // XeSS owns a queried inclusive range, and STUAA takes any size. All leased images still
    // follow the actual camera/record size, even when it differs from the plan.
    let render = if matches!(setup.backend, RSF_SR_XESS | RSF_SR_STUAA) {
        [record.render_width, record.render_height]
    } else {
        planned
    };
    let output = [setup.output_width, setup.output_height];
    if !valid_frame_record(setup, frame, record, render, output) {
        return INVALID_ARGUMENT;
    }
    let device = setup.device;
    if !valid_image(&frame.color, device, render, SHADER_READ, &[RGBA16_FLOAT])
        || !valid_image(
            &frame.depth,
            device,
            render,
            SHADER_READ,
            &[D32_FLOAT, R32_FLOAT, D32_S8],
        )
        || (frame.depth.format == D32_S8 && frame.depth.copy_source == 0)
        || !valid_image(&frame.motion, device, render, SHADER_READ, &[RG16_FLOAT])
        || !valid_image(&frame.output, device, output, TRANSFER_DST, &[RGBA16_FLOAT])
        || [
            &frame.reactive,
            &frame.composition,
            &frame.bias_current_color,
        ]
        .into_iter()
        .any(|mask| mask.image != 0 && !valid_image(mask, device, render, SHADER_READ, &[R8_UNORM]))
    {
        return INVALID_ARGUMENT;
    }
    0
}

type DeviceProc = unsafe extern "C" fn(Device, *const c_char) -> rsf_vk_function;
type Lookup = unsafe extern "C" fn(DeviceProc, Device, *const c_char, *mut rsf_vk_function) -> i32;

struct Dispatch {
    proc: DeviceProc,
    lookup: Option<Lookup>,
    references: u32,
}

static DISPATCH: LazyLock<Mutex<HashMap<usize, Dispatch>>> = LazyLock::new(Mutex::default);

#[cfg(test)]
fn dispatch_register(device: Device, proc: rsf_vk_get_proc) -> i32 {
    dispatch_register_with_lookup(device, proc, None)
}

fn dispatch_register_with_lookup(
    device: Device,
    proc: rsf_vk_get_proc,
    lookup: Option<Lookup>,
) -> i32 {
    let Some(proc) = proc else {
        return INVALID_ARGUMENT;
    };
    let mut dispatch = DISPATCH.lock().unwrap();
    if let Some(entry) = dispatch.get_mut(&(device as usize)) {
        if !std::ptr::fn_addr_eq(entry.proc, proc) {
            return WRONG_API;
        }
        let Some(count) = entry.references.checked_add(1) else {
            return INIT_FAILED;
        };
        entry.references = count;
    } else {
        if dispatch.try_reserve(1).is_err() {
            return INIT_FAILED;
        }
        dispatch.insert(
            device as usize,
            Dispatch {
                proc,
                lookup,
                references: 1,
            },
        );
    }
    0
}

fn dispatch_unregister(device: Device) {
    let mut dispatch = DISPATCH.lock().unwrap();
    if let Some(entry) = dispatch.get_mut(&(device as usize)) {
        entry.references -= 1;
        if entry.references == 0 {
            dispatch.remove(&(device as usize));
        }
    }
}

unsafe extern "C" fn rsf_core_srvk_dispatch_lookup(
    device: Device,
    name: *const c_char,
    lookup: Lookup,
) -> rsf_vk_function {
    let proc = DISPATCH
        .lock()
        .unwrap()
        .get(&(device as usize))
        .map(|entry| entry.proc)?;
    unsafe { lookup_device_proc(device, name, proc, lookup) }
}

unsafe fn lookup_device_proc(
    device: Device,
    name: *const c_char,
    proc: DeviceProc,
    lookup: Lookup,
) -> rsf_vk_function {
    let mut result = None;
    // The caller holds the device lease. Invoke the supplied proc outside the lock.
    if unsafe { lookup(proc, device, name, &mut result) } == 0 {
        return None;
    }
    if result.is_some() || name.is_null() {
        return result;
    }
    let alias = promoted_device_proc_alias(unsafe { CStr::from_ptr(name) })?;
    if unsafe { lookup(proc, device, alias.as_ptr(), &mut result) } != 0 {
        result
    } else {
        None
    }
}

#[derive(Default)]
pub(crate) struct History {
    frame: u64,
    session: u64,
    view: u32,
    generation: u32,
}

impl History {
    pub(crate) fn needs_reset(&self, record: &rsf_frame_record) -> bool {
        record.flags & RSF_FRAME_FLAG_RESET != 0
            || self.frame.wrapping_add(1) != record.frame_id
            || self.session != record.session_id
            || self.view != record.view_id
            || self.generation != record.resource_generation
    }

    pub(crate) fn commit(&mut self, record: &rsf_frame_record) {
        *self = Self {
            frame: record.frame_id,
            session: record.session_id,
            view: record.view_id,
            generation: record.resource_generation,
        };
    }
}

type Handle = *mut c_void;
type Capture = unsafe extern "C" fn(Handle, Handle, &Image, &rsf_frame_record, *const c_char, u32);

/// The leaves the owner sequences: the DLSS, XeSS and FidelityFX backends and the FrameDump
/// record calls. [`NATIVE`] is the production table; owner_tests.rs substitutes fakes.
struct Platform {
    dlss: Option<&'static crate::vulkan_dlss_sr::Platform>,
    xess: Option<&'static xess::XessOps>,
    ffx: FfxOps,
    dump_begin: unsafe extern "C" fn(*const rsf_frame_record, u32) -> i32,
    dump_wants: unsafe extern "C" fn(*const rsf_frame_record) -> i32,
    dump_result: unsafe extern "C" fn(*const rsf_frame_record, *const c_char, u32, i32),
}

struct FfxOps {
    loader: Loader,
    allocate: unsafe extern "C" fn(&Setup) -> Handle,
    close: unsafe extern "C" fn(Handle),
    symbol: unsafe extern "C" fn(Handle, *const c_char) -> rsf_vk_function,
    bind_sdk: unsafe extern "C" fn(Handle, &FfxExports),
    lookup: Lookup,
    initialize_graphics:
        unsafe extern "C" fn(Handle, &Setup, &FfxDeviceEntries, rsf_vk_function) -> i32,
    versions: unsafe extern "C" fn(Handle, &mut [Version; MAX_VERSIONS], &mut u64) -> i32,
    create_effect: unsafe extern "C" fn(Handle, &Setup, u64, u32) -> i32,
    effective_version: unsafe extern "C" fn(Handle, &mut u64) -> i32,
    destroy_effect: unsafe extern "C" fn(Handle) -> i32,
    plan: unsafe extern "C" fn(Handle, &Setup, &mut u32, &mut u32) -> i32,
    // Typed vkCreateImage/requirements/vkAllocateMemory/vkBindImageMemory leaves and the
    // device-local mask over the owner's device.
    image_user: unsafe extern "C" fn(Handle) -> Handle,
    images: &'static ImageOps,
    memory_type_count: unsafe extern "C" fn(Handle) -> u32,
    barrier: BarrierFn,
    clear_color_zero: unsafe extern "C" fn(Handle, Handle, u64, u32),
    dispatch: unsafe extern "C" fn(Handle, Handle, &FfxDispatch) -> i32,
    copy: CopyFn,
    sharpen: unsafe extern "C" fn(Handle, &Setup, Handle, &Frame, u64) -> i32,
    clear_sharpen: unsafe extern "C" fn(Handle),
    capture_provider: unsafe extern "C" fn(Handle, u64, u32),
    capture_record: Capture,
    capture_wants: unsafe extern "C" fn(Handle, u64) -> i32,
    capture_parameters: unsafe extern "C" fn(&Frame, u32, u32),
    retire_commands: unsafe extern "C" fn(Handle, Handle),
    flush_capture: unsafe extern "C" fn(Handle),
}

struct FfxDispatch<'a> {
    frame: &'a Frame,
    reactive: Image,
    composition: Image,
    output: Image,
    /// The host's, for a context that works by it.
    exposure: Option<Image>,
    far_plane: f32,
    sharpness: f32,
    reset: u32,
}

/// Resolves `name` through a host procedure callback, which may throw: 1 with `result` written,
/// 0 when a C++ exception was contained.
unsafe extern "C" fn call_device_proc(
    proc: DeviceProc,
    device: Device,
    name: *const c_char,
    result: *mut rsf_vk_function,
) -> i32 {
    // The host callback, called with the C-unwind ABI so the guard can contain an exception.
    type ProcUnwind = unsafe extern "C-unwind" fn(Device, *const c_char) -> rsf_vk_function;
    let proc = unsafe { std::mem::transmute::<DeviceProc, ProcUnwind>(proc) };
    rsf_streamline_vk::sdk_api::guarded_or(0, || {
        unsafe { result.write(proc(device, name)) };
        1
    })
}

static NATIVE: Platform = Platform {
    dlss: crate::vulkan_dlss_sr::native_leaves(),
    xess: xess::native_ops(),
    ffx: FfxOps {
        loader: Loader {
            load: crate::sdk_module::rsf_core_vk_sdk_load,
            unload: crate::sdk_module::rsf_core_vk_sdk_unload,
        },
        allocate: graphics::allocate,
        close: graphics::close,
        symbol: crate::sdk_module::rsf_vkffx_symbol,
        bind_sdk: graphics::bind,
        lookup: call_device_proc,
        initialize_graphics: graphics::initialize_graphics,
        versions: graphics::versions,
        create_effect: graphics::create_effect,
        effective_version: graphics::effective_version,
        destroy_effect: graphics::destroy_effect,
        plan: graphics::plan,
        image_user: graphics::images,
        images: &crate::vulkan_fg_resources::device::DEVICE_PLATFORM,
        memory_type_count: graphics::memory_count,
        barrier: graphics::barrier,
        clear_color_zero: graphics::clear,
        dispatch: graphics::dispatch,
        copy: graphics::copy,
        sharpen: graphics::sharpen,
        clear_sharpen: graphics::clear_sharpen,
        capture_provider: graphics::capture_provider,
        capture_record: graphics::capture_record,
        capture_wants: graphics::capture_wants,
        capture_parameters: graphics::capture_parameters,
        retire_commands: graphics::retire,
        flush_capture: graphics::flush,
    },
    dump_begin: crate::input_dump::abi::rsf_input_dump_begin_record,
    dump_wants: crate::input_dump::abi::rsf_input_dump_wants,
    dump_result: crate::input_dump::abi::rsf_input_dump_result,
};

/// The table of this build: none without the FidelityFX Vulkan SR runtime (the `ffx-vk`
/// feature, which CMake sets beside RSF_VULKAN_SR_ENABLED), so every backend reports
/// NOT_COMPILED, as the C platform selection did.
fn platform() -> Option<&'static Platform> {
    cfg!(feature = "ffx-vk").then_some(&NATIVE)
}

fn image_descriptor(device: Device, image: &OwnedImage, layout: u32) -> Image {
    Image {
        device,
        image: image.image,
        width: image.width,
        height: image.height,
        format: image.format,
        layout,
        copy_source: u32::from(image.usage & TRANSFER_SRC_USAGE != 0),
    }
}

struct CreateError<T> {
    status: i32,
    cleanup: Option<T>,
}

impl<T> From<i32> for CreateError<T> {
    fn from(status: i32) -> Self {
        Self {
            status,
            cleanup: None,
        }
    }
}

impl<T> CreateError<T> {
    fn map<U>(self, wrap: impl FnOnce(T) -> U) -> CreateError<U> {
        CreateError {
            status: self.status,
            cleanup: self.cleanup.map(wrap),
        }
    }
}

struct DispatchLease(Device);

impl Drop for DispatchLease {
    fn drop(&mut self) {
        dispatch_unregister(self.0);
    }
}

struct FidelityFx {
    ops: &'static FfxOps,
    handle: Handle,
    dispatch_lease: Option<DispatchLease>,
    _module: SdkModule,
    effect_live: bool,
    initialized: bool,
    external_exposure: bool,
    output: OwnedImage,
    zero_mask: OwnedImage,
    history: History,
}

impl FfxOps {
    fn open_sdk(&self, setup: &Setup, module: &SdkModule) -> Result<Handle, i32> {
        let handle = unsafe { (self.allocate)(setup) };
        if handle.is_null() {
            return Err(INIT_FAILED);
        }
        let exports = FFX_CONTEXT_EXPORTS
            .map(|name| unsafe { (self.symbol)(module.as_ptr(), name.as_ptr()) });
        if exports.iter().any(Option::is_none) {
            unsafe { (self.close)(handle) };
            return Err(MISSING_ENTRY_POINT);
        }
        unsafe { (self.bind_sdk)(handle, &exports) };
        Ok(handle)
    }

    fn prepare_graphics(&self, handle: Handle, setup: &Setup) -> Result<(), i32> {
        let mut entries = [None; FFX_DEVICE_NAMES.len()];
        for (slot, name) in entries.iter_mut().zip(FFX_DEVICE_NAMES) {
            *slot =
                unsafe { rsf_core_srvk_dispatch_lookup(setup.device, name.as_ptr(), self.lookup) };
            if slot.is_none() {
                return Err(MISSING_ENTRY_POINT);
            }
        }
        let mut memory = None;
        let instance_proc = setup.instance_proc.ok_or(INIT_FAILED)?;
        if unsafe {
            (self.lookup)(
                instance_proc,
                setup.instance,
                c"vkGetPhysicalDeviceMemoryProperties".as_ptr(),
                &mut memory,
            )
        } == 0
        {
            return Err(INIT_FAILED);
        }
        if memory.is_none() {
            return Err(MISSING_ENTRY_POINT);
        }
        succeeded(unsafe { (self.initialize_graphics)(handle, setup, &entries, memory) })
    }
}

impl FidelityFx {
    // The partial owner travels with the error so its retirement stays with the caller.
    #[allow(clippy::type_complexity)]
    unsafe fn create(
        ops: &'static FfxOps,
        setup: &Setup,
        extent: &mut EngineInputs,
    ) -> Result<(Box<Self>, [u32; 2]), CreateError<Box<Self>>> {
        let output = [setup.output_width, setup.output_height];
        let module =
            unsafe { SdkModule::open(ops.loader, setup.runtime_directory_utf8, FIDELITYFX_DLL) }?;
        let handle = ops.open_sdk(setup, &module)?;
        let mut owner = Box::new(Self {
            ops,
            handle,
            dispatch_lease: None,
            _module: module,
            effect_live: false,
            initialized: false,
            external_exposure: extent.external_exposure,
            output: OwnedImage::default(),
            zero_mask: OwnedImage::default(),
            history: History::default(),
        });
        match unsafe { owner.initialize(setup, output, extent) } {
            Ok(render) => Ok((owner, render)),
            Err(status) => {
                let cleanup = (owner.effect_live && owner.destroy_effect() != 0).then_some(owner);
                Err(CreateError { status, cleanup })
            }
        }
    }

    unsafe fn initialize(
        &mut self,
        setup: &Setup,
        output: [u32; 2],
        extent: &mut EngineInputs,
    ) -> Result<[u32; 2], i32> {
        let (ops, handle) = (self.ops, self.handle);
        succeeded(dispatch_register_with_lookup(
            setup.device,
            setup.device_proc,
            Some(ops.lookup),
        ))?;
        self.dispatch_lease = Some(DispatchLease(setup.device));
        ops.prepare_graphics(handle, setup)?;
        let mut versions = [Version::default(); MAX_VERSIONS];
        let mut count = 0;
        succeeded(unsafe { (ops.versions)(handle, &mut versions, &mut count) })?;
        let count = usize::try_from(count).map_err(|_| NOT_SUPPORTED)?;
        let version = ffx_version::select(
            versions.get(..count).ok_or(NOT_SUPPORTED)?,
            setup.backend,
            0,
        )
        .ok_or(NOT_SUPPORTED)?
        .id;
        let flags = FFX_HDR
            | if self.external_exposure {
                0
            } else {
                FFX_AUTO_EXPOSURE
            }
            | (setup.depth_inverted * FFX_INVERTED_DEPTH)
            | (setup.depth_infinite * FFX_INFINITE_DEPTH)
            | (setup.motion_jittered * FFX_JITTER_CANCELLATION);
        // Creation can leave a partial context for the cleanup leaf.
        self.effect_live = true;
        succeeded(unsafe { (ops.create_effect)(handle, setup, version, flags) })?;
        let mut effective = 0;
        succeeded(unsafe { (ops.effective_version)(handle, &mut effective) })?;
        if effective != version {
            return Err(NOT_SUPPORTED);
        }
        unsafe { (ops.capture_provider)(handle, version, setup.backend) };

        let planned = |setup: &Setup| -> Result<[u32; 2], i32> {
            let (mut width, mut height) = (0, 0);
            succeeded(unsafe { (ops.plan)(handle, setup, &mut width, &mut height) })?;
            Ok([width, height])
        };
        let plan = if setup.backend == RSF_SR_FSR2 && setup.quality == 0 {
            output
        } else {
            planned(setup)?
        };
        if plan.contains(&0) {
            return Err(INIT_FAILED);
        }
        // The context takes every input up to the output size (its maxRenderSize). AMD has no query
        // for a range: the smallest size it plans is the other end.
        let smallest = if extent.asked {
            planned(&Setup {
                quality: ULTRA_PERFORMANCE,
                ..*setup
            })?
        } else {
            plan
        };
        let render = extent.settle("FSR", Range::of(plan, smallest, output))?;
        let mask_usage = TRANSFER_DST_USAGE | SAMPLED_USAGE;
        let output_usage = mask_usage | STORAGE_USAGE | TRANSFER_SRC_USAGE;
        let user = unsafe { (ops.image_user)(handle) };
        let type_count = unsafe { (ops.memory_type_count)(handle) };
        for (image, extent, format, usage) in [
            (&mut self.output, output, RGBA16_FLOAT, output_usage),
            (&mut self.zero_mask, render, R8_UNORM, mask_usage),
        ] {
            ensure_image_with_memory(
                ops.images,
                user,
                image,
                extent,
                format,
                usage,
                (false, MemoryChoice::PreferDeviceLocal { type_count }),
            )
            .map_err(|_| INIT_FAILED)?;
        }
        Ok(render)
    }

    fn record_capture(
        &self,
        commands: Handle,
        image: &Image,
        record: &rsf_frame_record,
        role: &CStr,
        reset: u32,
    ) {
        unsafe {
            (self.ops.capture_record)(self.handle, commands, image, record, role.as_ptr(), reset)
        };
    }

    fn evaluate(
        &mut self,
        platform: &Platform,
        setup: &Setup,
        commands: Handle,
        frame: &Frame,
        record: &rsf_frame_record,
    ) -> i32 {
        let ops = self.ops;
        let handle = self.handle;
        if unsafe { (platform.dump_wants)(record) } != 0 {
            self.record_capture(
                commands,
                &frame.color,
                record,
                c"sr-source-jittered",
                record.flags & RSF_FRAME_FLAG_RESET,
            );
            for (image, role) in [
                (&frame.bias_current_color, c"sr-bias-mask"),
                (&frame.reactive, c"sr-reactive-mask"),
                (&frame.composition, c"sr-transparency-mask"),
            ] {
                if image.image != 0 {
                    self.record_capture(commands, image, record, role, 0);
                }
            }
        }
        let output = image_descriptor(setup.device, &self.output, GENERAL);
        let zero = image_descriptor(setup.device, &self.zero_mask, SHADER_READ);
        let barrier = |image, from, to, source_access, target_access| {
            let plan = Barrier::with_access(image, from, to, source_access, target_access);
            unsafe { (ops.barrier)(handle, commands, &plan) };
        };
        if !self.initialized {
            // The ABI requires submission in recording order, including a
            // failed dispatch. First-use layouts survive a rejected SR result.
            barrier(
                zero.image,
                UNDEFINED,
                TRANSFER_DST,
                0,
                TRANSFER_WRITE_ACCESS,
            );
            unsafe { (ops.clear_color_zero)(handle, commands, zero.image, TRANSFER_DST) };
            barrier(
                zero.image,
                TRANSFER_DST,
                SHADER_READ,
                TRANSFER_WRITE_ACCESS,
                SHADER_READ_ACCESS,
            );
            barrier(output.image, UNDEFINED, GENERAL, 0, SHADER_WRITE_ACCESS);
            self.initialized = true;
        }
        let reset = u32::from(self.history.needs_reset(record));
        let settings = &frame.sharpening;
        let dispatch = FfxDispatch {
            frame,
            reactive: if frame.reactive.image != 0 {
                frame.reactive
            } else {
                zero
            },
            composition: if frame.composition.image != 0 {
                frame.composition
            } else {
                zero
            },
            output,
            exposure: self.external_exposure.then_some(frame.exposure),
            far_plane: if record.camera.far_plane > 0.0 {
                record.camera.far_plane
            } else {
                f32::MAX
            },
            sharpness: if settings.struct_size != 0 && settings.mode == SHARPENING_VENDOR {
                settings.sharpness
            } else {
                0.0
            },
            reset,
        };
        unsafe { (ops.capture_parameters)(frame, setup.backend, reset) };
        if unsafe { (ops.capture_wants)(handle, record.frame_id) } != 0 {
            self.record_capture(commands, &frame.color, record, c"sr-linear-color", reset);
            self.record_capture(commands, &frame.depth, record, c"sr-depth", reset);
            self.record_capture(commands, &frame.motion, record, c"sr-motion-uv", reset);
        }
        let result = unsafe { (ops.dispatch)(handle, commands, &dispatch) };
        if result != 0 {
            self.history = History::default();
            return result;
        }
        self.record_capture(commands, &output, record, c"sr-output-linear", reset);
        unsafe { (ops.sharpen)(handle, setup, commands, frame, output.image) };
        barrier(
            output.image,
            GENERAL,
            TRANSFER_SRC,
            SHADER_WRITE_ACCESS,
            TRANSFER_READ_ACCESS,
        );
        let copy = ImageCopy::transfer(
            output.image,
            frame.output.image,
            [output.width, output.height],
        );
        unsafe { (ops.copy)(handle, commands, &copy) };
        barrier(
            output.image,
            TRANSFER_SRC,
            GENERAL,
            TRANSFER_READ_ACCESS,
            SHADER_WRITE_ACCESS,
        );
        self.history.commit(record);
        0
    }

    fn retire_commands(&self, commands: Handle) {
        // The host calls this after GPU completion and reset of the specified buffer.
        unsafe { (self.ops.retire_commands)(self.handle, commands) };
    }

    fn destroy(&mut self) -> i32 {
        // The ABI requires the caller to drain all work referencing this owner.
        unsafe { (self.ops.flush_capture)(self.handle) };
        self.destroy_effect()
    }

    fn destroy_effect(&mut self) -> i32 {
        let result = unsafe { (self.ops.destroy_effect)(self.handle) };
        if result == 0 {
            self.effect_live = false;
        }
        result
    }
}

impl Drop for FidelityFx {
    fn drop(&mut self) {
        // Checked destruction and constructor rollback clear the effect first.
        debug_assert!(!self.effect_live);
        unsafe {
            (self.ops.clear_sharpen)(self.handle);
            if self.output.image != 0 || self.zero_mask.image != 0 {
                let user = (self.ops.image_user)(self.handle);
                for image in [&mut self.output, &mut self.zero_mask] {
                    release_image(self.ops.images, user, image);
                }
            }
            (self.ops.close)(self.handle);
        }
    }
}

enum Backend {
    Dlss(Box<crate::vulkan_dlss_sr::Owner>),
    Ffx(Box<FidelityFx>),
    Xess(Box<xess::XessOwner>),
    Stuaa(Box<crate::vulkan_stuaa::Owner>),
}

struct Owner {
    setup: Setup,
    platform: &'static Platform,
    backend: Backend,
    render: [u32; 2],
    external_exposure: bool,
    depth_copies: HashMap<usize, Vec<depth_storage::Storage>>,
}

impl Owner {
    // The partial owner travels with the error so its retirement stays with the caller.
    #[allow(clippy::result_large_err)]
    unsafe fn create(
        platform: &'static Platform,
        mut setup: Setup,
        extent: &mut EngineInputs,
    ) -> Result<Self, CreateError<Self>> {
        let result = (|| -> Result<_, CreateError<Backend>> {
            let (backend, render) = match setup.backend {
                RSF_SR_DLSS => {
                    let ops = platform.dlss.ok_or(NOT_COMPILED)?;
                    let owner = crate::vulkan_dlss_sr::Owner::create(ops, &setup, extent)?;
                    let plan = owner.plan();
                    (Backend::Dlss(owner), plan)
                }
                RSF_SR_XESS => {
                    let ops = platform.xess.ok_or(NOT_COMPILED)?;
                    let owner = unsafe { xess::XessOwner::create(ops, &setup, extent) }
                        .map_err(|e| e.map(Backend::Xess))?;
                    let plan = owner.plan();
                    (Backend::Xess(owner), plan)
                }
                RSF_SR_STUAA => {
                    let owner = unsafe { crate::vulkan_stuaa::Owner::create(&setup) }?;
                    // It takes any size, so the range is every size.
                    let range = Range::of(owner.plan(), [2; 2], [u32::MAX; 2]);
                    let render = extent.settle("STUAA", range)?;
                    (Backend::Stuaa(owner), render)
                }
                _ => {
                    let (owner, render) =
                        unsafe { FidelityFx::create(&platform.ffx, &setup, extent) }
                            .map_err(|e| e.map(Backend::Ffx))?;
                    (Backend::Ffx(owner), render)
                }
            };
            Ok((backend, render))
        })();
        setup.runtime_directory_utf8 = ptr::null();
        let external_exposure = extent.external_exposure;
        let wrap = |backend, render| Self {
            setup,
            platform,
            backend,
            render,
            external_exposure,
            depth_copies: HashMap::new(),
        };
        result
            .map(|(backend, render)| wrap(backend, render))
            .map_err(|e| e.map(|backend| wrap(backend, [0; 2])))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_create(setup: *const Setup, out: *mut Handle) -> i32 {
    unsafe { rsf_core_srvk_create(platform(), setup, &mut EngineInputs::default(), out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_create_inputs(
    setup: *const Setup,
    extent: *mut rsf_srvk_engine_inputs,
    out: *mut Handle,
) -> i32 {
    unsafe { create_inputs(platform(), setup, extent, out) }
}

unsafe fn create_inputs(
    platform: Option<&'static Platform>,
    setup: *const Setup,
    wire: *mut rsf_srvk_engine_inputs,
    out: *mut Handle,
) -> i32 {
    if out.is_null() {
        return INVALID_ARGUMENT;
    }
    unsafe { out.write(ptr::null_mut()) };
    let mut extent = match unsafe { EngineInputs::read(wire) } {
        Ok(extent) => extent,
        Err(error) => return error,
    };
    let result = unsafe { rsf_core_srvk_create(platform, setup, &mut extent, out) };
    let taken = (result == 0).then(|| unsafe { (*(*out).cast::<Owner>()).render });
    unsafe { extent.write(wire, taken) };
    result
}

// SDK lookup and optimal-size query run under the shared session on the recording thread.
// The worker receives a private owner and builds only Vulkan resources for that plan.
pub(super) fn begin_dlss(setup: &Setup) -> Result<Box<crate::vulkan_dlss_sr::Owner>, i32> {
    let result = unsafe { setup_admit(setup) };
    if result != 0 {
        return Err(result);
    }
    let ops = platform().and_then(|p| p.dlss).ok_or(NOT_COMPILED)?;
    crate::vulkan_dlss_sr::Owner::begin(ops, setup, &mut EngineInputs::default())
}

pub(super) fn finish_dlss(
    candidate: Box<crate::vulkan_dlss_sr::Owner>,
    mut setup: Setup,
    preset: u32,
) -> Result<Handle, i32> {
    let platform = platform().ok_or(NOT_COMPILED)?;
    setup.runtime_directory_utf8 = ptr::null();
    let mut owner = candidate.finish(&setup)?;
    let result = owner.set_preset(preset);
    if result != 0 {
        return Err(result);
    }
    let render = owner.plan();
    Ok(Box::into_raw(Box::new(Owner {
        setup,
        platform,
        render,
        external_exposure: false,
        backend: Backend::Dlss(owner),
        depth_copies: HashMap::new(),
    }))
    .cast())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_spatial_fallback(call: *const rsf_srvk_fallback) -> i32 {
    // Spatial recovery resolves its commands through the same guarded lookup.
    let lookup = cfg!(feature = "ffx-vk").then_some(call_device_proc as Lookup);
    unsafe { fallback::rsf_core_srvk_spatial_fallback(lookup, call) }
}

unsafe fn rsf_core_srvk_create(
    platform: Option<&'static Platform>,
    setup: *const Setup,
    extent: &mut EngineInputs,
    out: *mut Handle,
) -> i32 {
    if out.is_null() {
        return INVALID_ARGUMENT;
    }
    unsafe { out.write(ptr::null_mut()) };
    let admission = unsafe { setup_admit(setup) };
    if admission != 0 {
        return admission;
    }
    // STUAA needs nothing of a vendor's, so every build has it.
    let own = (unsafe { (*setup).backend } == RSF_SR_STUAA).then_some(&NATIVE);
    let Some(platform) = platform.or(own) else {
        return NOT_COMPILED;
    };
    match unsafe { Owner::create(platform, *setup, extent) } {
        Ok(owner) => {
            unsafe { out.write(Box::into_raw(Box::new(owner)).cast()) };
            0
        }
        Err(error) => {
            if let Some(cleanup) = error.cleanup {
                unsafe { out.write(Box::into_raw(Box::new(cleanup)).cast()) };
            }
            error.status
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_plan(owner: *const Owner, width: *mut u32, height: *mut u32) -> i32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID_ARGUMENT;
    };
    if width.is_null() || height.is_null() {
        return INVALID_ARGUMENT;
    }
    if owner.render == [0; 2] {
        return NOT_READY;
    }
    unsafe {
        width.write(owner.render[0]);
        height.write(owner.render[1]);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_evaluate(
    owner: *mut Owner,
    commands: Handle,
    frame: *const Frame,
) -> i32 {
    if owner.is_null() || commands.is_null() {
        return INVALID_ARGUMENT;
    }
    let mut frame = match unsafe { normalize_frame(frame) } {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    if frame.sharpening.struct_size != 0 && !sharpening_policy::valid(&frame.sharpening) {
        return INVALID_ARGUMENT;
    }
    let owner = unsafe { &mut *owner };
    if owner.render == [0; 2] {
        return NOT_READY;
    }
    let admission = unsafe { frame_admit(&owner.setup, &frame, owner.render) };
    if admission != 0 {
        return admission;
    }
    if owner.external_exposure && !exposure_there(&frame, owner.setup.device) {
        return INVALID_ARGUMENT;
    }
    if frame.depth.format == D32_S8 {
        // A combined format cannot be relabelled as a float image. Extract
        // its depth plane without exposing a stencil view to the backend.
        let depth = &mut frame.depth;
        let storage =
            match unsafe { depth_storage::Storage::new(&owner.setup, depth.width, depth.height) } {
                Ok(storage) => storage,
                Err(error) => return error,
            };
        let copies = owner.depth_copies.entry(commands as usize).or_default();
        if copies.try_reserve(1).is_err() {
            return INIT_FAILED;
        }
        if let Err(error) = unsafe {
            depth_copy::record(
                &owner.setup,
                commands,
                depth,
                storage.image(),
                storage.buffer(),
            )
        } {
            return error;
        }
        depth.image = storage.image();
        depth.format = R32_FLOAT;
        depth.copy_source = 1;
        // Even a refused backend may leave recorded work. Keep every
        // evaluation of this command buffer until its completion receipt.
        copies.push(storage);
    }
    let record = unsafe { &*frame.record };
    unsafe { (owner.platform.dump_begin)(record, owner.setup.backend) };
    let result = match &mut owner.backend {
        Backend::Dlss(dlss) => dlss.evaluate(commands, &frame, record),
        Backend::Ffx(ffx) => ffx.evaluate(owner.platform, &owner.setup, commands, &frame, record),
        Backend::Xess(xess) => xess.evaluate(commands, &frame),
        Backend::Stuaa(stuaa) => unsafe { stuaa.evaluate(commands, &frame) },
    };
    unsafe { (owner.platform.dump_result)(record, c"sr".as_ptr(), owner.setup.backend, result) };
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_retire_commands(owner: *mut Owner, commands: Handle) {
    if commands.is_null() {
        return;
    }
    if let Some(owner) = unsafe { owner.as_mut() } {
        if owner.render == [0; 2] {
            return;
        }
        match &mut owner.backend {
            Backend::Dlss(dlss) => dlss.retire_commands(commands),
            Backend::Ffx(ffx) => ffx.retire_commands(commands),
            Backend::Xess(xess) => xess.retire_commands(commands),
            Backend::Stuaa(stuaa) => stuaa.retire_commands(commands),
        }
        owner.depth_copies.remove(&(commands as usize));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_destroy(owner: *mut Owner) -> i32 {
    let Some(raw) = NonNull::new(owner) else {
        return 0;
    };
    let result = match &mut unsafe { &mut *owner }.backend {
        Backend::Dlss(dlss) => dlss.destroy(),
        Backend::Ffx(ffx) => ffx.destroy(),
        Backend::Xess(xess) => xess.destroy(),
        Backend::Stuaa(stuaa) => stuaa.destroy(),
    };
    if result == 0 {
        drop(unsafe { Box::from_raw(raw.as_ptr()) });
    }
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_srvk_dlss_preset(owner: *mut Owner, preset: u32) -> i32 {
    let Some(owner) = (unsafe { owner.as_mut() }) else {
        return INVALID_ARGUMENT;
    };
    if owner.render == [0; 2] {
        return NOT_READY;
    }
    if let Backend::Dlss(dlss) = &mut owner.backend {
        return dlss.set_preset(preset);
    }
    NOT_SUPPORTED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xess_actual_extent_may_differ_from_the_plan() {
        let device = std::ptr::dangling_mut::<u8>().cast();
        let mut setup = Setup {
            device,
            output_width: 128,
            output_height: 72,
            depth_infinite: 1,
            backend: RSF_SR_XESS,
            ..unsafe { std::mem::zeroed() }
        };
        let mut record: rsf_frame_record = unsafe { std::mem::zeroed() };
        record.struct_size = size_of::<rsf_frame_record>() as u32;
        record.abi_version = RSF_GAME_FRAME_ABI_VERSION;
        record.frame_id = 9;
        record.session_id = 1;
        record.render_width = 64;
        record.render_height = 36;
        record.output_width = 128;
        record.output_height = 72;
        record.frame_time_ms = 16.0;
        record.camera.struct_size = size_of_val(&record.camera) as u32;
        record.camera.abi_version = RSF_GAME_CAMERA_ABI_VERSION;
        record.camera.render_width = 64;
        record.camera.render_height = 36;
        record.camera.output_width = 128;
        record.camera.output_height = 72;
        record.camera.near_plane = 0.1;
        record.camera.vertical_fov_radians = 1.0;
        let image = |id, format| Image {
            device,
            image: id,
            width: 64,
            height: 36,
            format,
            layout: SHADER_READ,
            copy_source: 1,
        };
        let mut frame = Frame {
            record: &record,
            color: image(1, RGBA16_FLOAT),
            depth: image(2, D32_FLOAT),
            motion: image(3, RG16_FLOAT),
            output: Image {
                width: 128,
                height: 72,
                layout: TRANSFER_DST,
                ..image(4, RGBA16_FLOAT)
            },
            motion_scale_x: -1.0,
            motion_scale_y: 1.0,
            pre_exposure: 1.0,
            ..unsafe { std::mem::zeroed() }
        };
        unsafe {
            assert_eq!(frame_admit(&setup, &frame, [80, 45]), 0);
            frame.depth.format = D32_S8;
            frame.depth.copy_source = 0;
            assert_eq!(frame_admit(&setup, &frame, [80, 45]), INVALID_ARGUMENT);
            frame.depth.copy_source = 1;
            assert_eq!(frame_admit(&setup, &frame, [80, 45]), 0);
            frame.depth.format = D32_FLOAT;
            setup.backend = RSF_SR_FSR3;
            assert_eq!(frame_admit(&setup, &frame, [80, 45]), INVALID_ARGUMENT);
            setup.backend = RSF_SR_XESS;
            frame.depth.width = 80;
            assert_eq!(frame_admit(&setup, &frame, [80, 45]), INVALID_ARGUMENT);
        }
    }

    unsafe extern "C" fn promoted() {}
    unsafe extern "C" fn original() {}

    unsafe extern "C" fn adapter(_: Device, name: *const c_char) -> rsf_vk_function {
        match unsafe { CStr::from_ptr(name) }.to_bytes() {
            b"vkGetBufferMemoryRequirements2" => Some(promoted),
            b"vkOther" => Some(original),
            _ => None,
        }
    }

    unsafe extern "C" fn different(_: Device, _: *const c_char) -> rsf_vk_function {
        None
    }

    unsafe extern "C" fn call(
        proc: DeviceProc,
        device: Device,
        name: *const c_char,
        out: *mut rsf_vk_function,
    ) -> i32 {
        unsafe { out.write(proc(device, name)) };
        1
    }

    #[test]
    fn vulkan_dispatch_keeps_aliases_and_retires_only_after_last_registration() {
        let mut device_id = 0u8;
        let device = std::ptr::from_mut(&mut device_id).cast();
        assert_eq!(dispatch_register(device, Some(adapter)), 0);
        assert_eq!(dispatch_register(device, Some(adapter)), 0);
        assert_eq!(dispatch_register(device, Some(different)), WRONG_API);
        let alias = unsafe {
            rsf_core_srvk_dispatch_lookup(
                device,
                c"vkGetBufferMemoryRequirements2KHR".as_ptr(),
                call,
            )
        };
        assert!(alias.is_some_and(|p| std::ptr::fn_addr_eq(p, promoted as unsafe extern "C" fn())));
        dispatch_unregister(device);
        assert!(
            unsafe { rsf_core_srvk_dispatch_lookup(device, c"vkOther".as_ptr(), call) }.is_some()
        );
        dispatch_unregister(device);
        assert!(
            unsafe { rsf_core_srvk_dispatch_lookup(device, c"vkOther".as_ptr(), call) }.is_none()
        );
    }
}

#[cfg(test)]
macro_rules! leaf {
    (|$($arg:tt: $ty:ty),*| -> $ret:ty $body:block) => {{
        unsafe extern "C" fn callback($($arg: $ty),*) -> $ret $body
        callback
    }};
}

#[cfg(test)]
mod owner_tests;

mod depth_copy;
#[cfg(test)]
mod depth_device;
mod depth_storage;
mod fallback;
#[cfg(windows)]
mod ffx_descriptors;
#[cfg(windows)]
mod graphics;
pub(crate) mod xess;
