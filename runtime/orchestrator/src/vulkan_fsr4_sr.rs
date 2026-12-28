// SPDX-License-Identifier: MIT
use crate::allocate_handle;
use crate::dx12_vulkan_interop::Owner as Interop;
use crate::frame_capture_vk::sr_capture_inputs;
use crate::sharpening_policy;
use crate::sr_session::has_capacity;
use crate::sys::rsf_dx12vk_shared_image;
use crate::sys::*;
use crate::vulkan_dispatch::succeeded;
use crate::vulkan_external_copy::{self, Barrier, FAMILY_EXTERNAL, FAMILY_IGNORED, Transfer};
use crate::vulkan_sr::{
    GENERAL, R32_FLOAT, RG16_FLOAT, RGBA16_FLOAT, SAMPLED_USAGE, SHADER_READ, SHARPENING_VENDOR,
    STORAGE_USAGE, TRANSFER_DST, valid_frame_record, valid_image,
};
use crate::vulkan_sr_inputs::{EngineInputs, Range, ULTRA_PERFORMANCE, exposure_there};
use crate::vulkan_sr_split::{Provider, SplitLease};
use ash::vk;
use rsf_game_sys::{RSF_FRAME_FLAG_AMBIGUOUS_ID, RSF_FRAME_FLAG_NO_SR, RSF_FRAME_FLAG_RESET};
use std::ffi::{CStr, c_void};
use std::ptr;

use crate::sys::{
    RSF_FSR4_BRIDGE_ABI_MISMATCH as ABI_MISMATCH, RSF_FSR4_BRIDGE_ABI_VERSION,
    RSF_FSR4_BRIDGE_INVALID_ARGUMENT as INVALID, rsf_fsr4_bridge_create as BridgeCreate,
    rsf_fsr4_bridge_frame as BridgeFrame, rsf_fsr4_bridge_info as Info,
};

#[cfg(not(feature = "fixture-leaves"))]
#[path = "vulkan_fsr4_sr/graphics.rs"]
mod graphics;
#[cfg(feature = "fixture-leaves")]
pub(crate) mod state_fixture;

// The leaves the owner calls: the Vulkan graphics capsule (graphics.rs), the DX12 bridge in
// rsf-fsr4-compat and the host split callback; the state fixture's doubles in the fixture-leaves
// archive.
#[cfg(not(feature = "fixture-leaves"))]
mod leaf {
    use super::*;
    use rsf_fsr4_compat::vulkan_bridge as bridge;
    use rsf_game_sys::backend_result::FEATURE_FAILED;

    /// Runs a call that reaches foreign C++ code, the FidelityFX SDK through the bridge's C-unwind
    /// entry pointers or a host callback; a C++ exception becomes FEATURE_FAILED.
    pub(super) fn guarded(call: impl FnMut() -> i32) -> i32 {
        rsf_streamline_vk::sdk_api::guarded_or(FEATURE_FAILED, call)
    }

    pub(super) unsafe fn bridge_create(setup: *const BridgeCreate, out: *mut Handle) -> i32 {
        guarded(|| unsafe { bridge::create_public(setup, out.cast()) })
    }

    pub(super) unsafe fn bridge_warm_up(bridge: Handle, width: u32, height: u32) -> i32 {
        guarded(|| unsafe { bridge::warm_up(bridge.cast(), width, height) })
    }

    pub(super) unsafe fn bridge_plan(
        bridge: Handle,
        quality: u32,
        w: *mut u32,
        h: *mut u32,
    ) -> i32 {
        guarded(|| unsafe { bridge::plan(bridge.cast(), quality, w, h) })
    }

    pub(super) unsafe fn bridge_info(bridge: *const c_void, info: *mut Info) -> i32 {
        unsafe { bridge::info(bridge.cast(), info) }
    }

    pub(super) unsafe extern "C" fn create_fence(bridge: Handle, handle: *mut Handle) -> i32 {
        guarded(|| unsafe { bridge::create_fence(bridge.cast(), handle) })
    }

    /// The resource output is written on every path, including a contained exception.
    pub(super) unsafe fn create_image(
        bridge: Handle,
        width: u32,
        height: u32,
        format: u32,
        writable: u32,
        handle: *mut Handle,
        resource: *mut Handle,
    ) -> i32 {
        let mut image = ptr::null_mut();
        let result = guarded(|| unsafe {
            bridge::create_image(
                bridge.cast(),
                width,
                height,
                format,
                writable,
                handle,
                &mut image,
            )
        });
        unsafe { resource.write(image) };
        result
    }

    pub(super) unsafe extern "C" fn release_image(resource: Handle) {
        unsafe { rsf_fsr4_compat::dx12_bridge::release_image(resource) };
    }

    pub(super) unsafe fn split(
        handoff: *const Handoff,
        commands: Handle,
        timeline: u64,
        previous: u64,
        ready: u64,
        done: u64,
        continuation: *mut Handle,
    ) -> i32 {
        let handoff = unsafe { &*handoff };
        let Some(record) = handoff.split_record else {
            return FEATURE_FAILED;
        };
        // The host callback, called with the C-unwind ABI so the guard can contain an exception.
        type Split = unsafe extern "C" fn(Handle, Handle, u64, u64, u64, u64, *mut Handle) -> i32;
        type SplitUnwind =
            unsafe extern "C-unwind" fn(Handle, Handle, u64, u64, u64, u64, *mut Handle) -> i32;
        let record = unsafe { std::mem::transmute::<Split, SplitUnwind>(record) };
        guarded(|| unsafe {
            record(
                handoff.user,
                commands,
                timeline,
                previous,
                ready,
                done,
                continuation,
            )
        })
    }

    pub(super) unsafe fn bridge_sharpness(bridge: Handle, amount: f32) -> i32 {
        unsafe { bridge::sharpness(bridge.cast(), amount) }
    }

    pub(super) unsafe fn bridge_exposure(bridge: Handle, resource: Handle) -> i32 {
        unsafe { bridge::exposure(bridge.cast(), resource) }
    }

    pub(super) unsafe fn bridge_evaluate(bridge: Handle, frame: *const BridgeFrame) -> i32 {
        guarded(|| unsafe { bridge::evaluate(bridge.cast(), frame) })
    }

    pub(super) unsafe fn bridge_prepare_destroy(bridge: Handle) -> i32 {
        guarded(|| unsafe { bridge::prepare_destroy(bridge.cast()) })
    }

    pub(super) unsafe fn bridge_destroy(bridge: Handle) -> i32 {
        guarded(|| unsafe { bridge::destroy(bridge.cast()) })
    }

    pub(super) use super::graphics::{
        capture_begin, capture_flush, capture_initialize, capture_parameters, capture_record,
        clear_sharpen, close, copy, idle, open, retire, sharpen, transition, wait,
    };
}
#[cfg(feature = "fixture-leaves")]
use state_fixture as leaf;
const _: () = assert!(size_of::<Info>() == size_of::<rsf_srvk_fsr4_provider_info>());

type Handle = *mut c_void;
type Setup = rsf_srvk_setup;
type Handoff = rsf_fsr4vk_handoff;
type Frame = rsf_srvk_frame;
type Record = rsf_game_sys::rsf_frame_record;
type Image = rsf_srvk_image;
type SharedImage = rsf_dx12vk_shared_image;

const OUT_OF_HOST_MEMORY: i32 = vk::Result::ERROR_OUT_OF_HOST_MEMORY.as_raw();
const INITIALIZATION_FAILED: i32 = vk::Result::ERROR_INITIALIZATION_FAILED.as_raw();
const NOT_READY: i32 = vk::Result::NOT_READY.as_raw();
const UNKNOWN: i32 = vk::Result::ERROR_UNKNOWN.as_raw();
const UNDEFINED: u32 = vk::ImageLayout::UNDEFINED.as_raw() as u32;
const TRANSFER_SRC: u32 = vk::ImageLayout::TRANSFER_SRC_OPTIMAL.as_raw() as u32;
const WAIT_NS: u64 = 10_000_000_000;
const INPUT_FORMATS: [u32; 3] = [RGBA16_FLOAT, R32_FLOAT, RG16_FLOAT];

pub(super) mod directory {
    use std::ffi::CStr;

    pub(crate) enum Error {
        Invalid,
        Allocation,
    }

    /// Convert a nonempty runtime directory to a NUL-terminated Windows path,
    /// with at most 32767 UTF-16 units including the terminator.
    pub(crate) fn encode(path: &CStr) -> Result<Vec<u16>, Error> {
        const MAX_UNITS: usize = 32767;
        let path = path.to_str().map_err(|_| Error::Invalid)?;
        if path.is_empty() || path.len() > (MAX_UNITS - 1) * 3 {
            return Err(Error::Invalid);
        }
        let units = path.encode_utf16().count() + 1;
        if units > MAX_UNITS {
            return Err(Error::Invalid);
        }
        let mut wide = Vec::new();
        wide.try_reserve_exact(units)
            .map_err(|_| Error::Allocation)?;
        wide.extend(path.encode_utf16());
        wide.push(0);
        Ok(wide)
    }
}

struct Graphics {
    handle: Handle,
}

impl Drop for Graphics {
    fn drop(&mut self) {
        unsafe { leaf::close(self.handle) };
    }
}

#[derive(Default)]
struct History {
    last_frame: u64,
    done: u64,
    session: u64,
    view: u32,
    generation: u32,
    valid: bool,
}

struct Owner {
    graphics: Graphics,
    bridge: Handle,
    interop: Option<Interop>,
    setup: Setup,
    handoff: Handoff,
    lease: SplitLease,
    render: [u32; 2],
    images: Option<[SharedImage; 4]>,
    /// The host's exposure on the way to the bridge, for a context that works by it.
    exposure: Option<SharedImage>,
    history: History,
    terminal: bool,
}

impl Owner {
    fn output(&self) -> [u32; 2] {
        [self.setup.output_width, self.setup.output_height]
    }

    fn info(&self, info: *mut Info) -> i32 {
        unsafe { leaf::bridge_info(self.bridge, info) }
    }

    fn query_info(&self) -> Result<Info, i32> {
        let mut info = Info {
            struct_size: size_of::<Info>() as u32,
            abi_version: RSF_FSR4_BRIDGE_ABI_VERSION,
            adapter_luid: 0,
            provider_version: 0,
            vendor_id: 0,
            int8_compatibility: 0,
        };
        succeeded(self.info(&mut info))?;
        Ok(info)
    }

    fn initialize(
        &mut self,
        luid: u64,
        directory: &[u16],
        extent: &mut EngineInputs,
    ) -> Result<(), i32> {
        let output = self.output();
        let request = BridgeCreate {
            struct_size: size_of::<BridgeCreate>() as u32,
            abi_version: RSF_FSR4_BRIDGE_ABI_VERSION,
            adapter_luid: luid,
            runtime_directory: directory.as_ptr(),
            render_width: output[0],
            render_height: output[1],
            output_width: output[0],
            output_height: output[1],
            depth_inverted: self.setup.depth_inverted,
            depth_infinite: self.setup.depth_infinite,
            motion_jittered: self.setup.motion_jittered,
            external_exposure: u32::from(extent.external_exposure),
        };
        succeeded(unsafe { leaf::bridge_create(&request, &mut self.bridge) })?;
        let planned = |quality| -> Result<[u32; 2], i32> {
            let (mut width, mut height) = (0, 0);
            succeeded(unsafe { leaf::bridge_plan(self.bridge, quality, &mut width, &mut height) })?;
            Ok([width, height])
        };
        let plan = planned(self.setup.quality)?;
        // As for FSR 3: up to the output size, which the context is made for, and down to the
        // smallest size AMD plans, since it has no query for a range.
        let smallest = if extent.asked {
            planned(ULTRA_PERFORMANCE)?
        } else {
            plan
        };
        self.render = extent.settle("FSR 4", Range::of(plan, smallest, output))?;
        let info = self.query_info()?;
        succeeded(unsafe {
            leaf::capture_initialize(self.graphics.handle, &self.setup, info.provider_version)
        })?;

        let interop = self.interop.as_mut().unwrap();
        interop.import_timeline(self.bridge, leaf::create_fence)?;
        let mut import = |format, extent: [u32; 2], writable| {
            let extra_usage = if writable {
                SAMPLED_USAGE | STORAGE_USAGE
            } else {
                0
            };
            interop.add_image(format, extent, extra_usage, |handle, resource| unsafe {
                leaf::create_image(
                    self.bridge,
                    extent[0],
                    extent[1],
                    format,
                    u32::from(writable),
                    handle,
                    resource,
                )
            })
        };
        let [color, depth, motion] = INPUT_FORMATS;
        self.images = Some([
            import(color, self.render, false)?,
            import(depth, self.render, false)?,
            import(motion, self.render, false)?,
            import(RGBA16_FLOAT, output, true)?,
        ]);
        if extent.external_exposure {
            let exposure = import(R32_FLOAT, [1; 2], false)?;
            succeeded(unsafe { leaf::bridge_exposure(self.bridge, exposure.dx12_resource) })?;
            self.exposure = Some(exposure);
        }
        // FSR4 builds its pipelines at its first dispatch: here, on the thread that creates the
        // owner (the Vulkan host's preparation worker), rather than in the first evaluate.
        let [width, height] = self.render;
        succeeded(unsafe { leaf::bridge_warm_up(self.bridge, width, height) })?;
        Ok(())
    }

    fn admits(&self, frame: &Frame, record: &Record) -> bool {
        let history = &self.history;
        let device = self.setup.device;
        valid_frame_record(&self.setup, frame, record, self.render, self.output())
            && record.frame_id > history.last_frame
            && record.view_id != 0
            && record.resource_generation != 0
            && (history.session == 0
                || (history.session == record.session_id && history.view == record.view_id))
            && record.flags & (RSF_FRAME_FLAG_NO_SR | RSF_FRAME_FLAG_AMBIGUOUS_ID) == 0
            && frame.reactive.image == 0
            && frame.composition.image == 0
            && (self.exposure.is_none() || exposure_there(frame, device))
            && [&frame.color, &frame.depth, &frame.motion]
                .into_iter()
                .zip(INPUT_FORMATS)
                .all(|(image, format)| {
                    image.copy_source != 0
                        && image.image != frame.output.image
                        && valid_image(image, device, self.render, SHADER_READ, &[format])
                })
            && valid_image(
                &frame.output,
                device,
                self.output(),
                TRANSFER_DST,
                &[RGBA16_FLOAT],
            )
    }

    fn transition(&self, commands: Handle, barrier: &Barrier) {
        unsafe { leaf::transition(self.graphics.handle, commands, barrier) };
    }

    fn copy(&self, commands: Handle, source: u64, target: u64, [width, height]: [u32; 2]) {
        unsafe {
            leaf::copy(
                self.graphics.handle,
                commands,
                source,
                target,
                width,
                height,
            )
        };
    }

    fn capture(&self, commands: Handle, image: &Image, record: &Record, role: &CStr, reset: u32) {
        unsafe {
            leaf::capture_record(
                self.graphics.handle,
                commands,
                image,
                record,
                role.as_ptr(),
                reset,
            )
        };
    }

    fn record_inputs(
        &self,
        commands: Handle,
        frame: &Frame,
        record: &Record,
        images: &[SharedImage; 4],
        reset: u32,
    ) {
        unsafe { leaf::capture_begin(record) };
        for (image, role) in sr_capture_inputs(frame) {
            self.capture(commands, image, record, role, reset);
        }
        let initialized = self.history.done != 0;
        let family = self.handoff.queue_family;
        let guides = [frame.color, frame.depth, frame.motion]
            .into_iter()
            .zip(images)
            .map(|(source, target)| (source, target, self.render));
        let exposure = self
            .exposure
            .iter()
            .map(|target| (frame.exposure, target, [1; 2]));
        for (source, target, extent) in guides.chain(exposure) {
            let transfer = Transfer {
                source: source.image,
                target: target.image,
                source_extent: extent,
                target_extent: extent,
            };
            let plan = vulkan_external_copy::plan(
                transfer,
                source.layout,
                family,
                initialized,
                FAMILY_IGNORED,
            );
            for barrier in &plan.before {
                self.transition(commands, barrier);
            }
            self.copy(
                commands,
                plan.transfer.source,
                plan.transfer.target,
                plan.transfer.target_extent,
            );
            for barrier in &plan.after {
                self.transition(commands, barrier);
            }
        }
        if !initialized {
            let output = images[3].image;
            self.transition(
                commands,
                &Barrier::new(output, UNDEFINED, GENERAL, FAMILY_IGNORED, FAMILY_IGNORED),
            );
            self.transition(
                commands,
                &Barrier::new(output, GENERAL, GENERAL, family, FAMILY_EXTERNAL),
            );
        }
    }

    fn record_output(
        &self,
        commands: Handle,
        frame: &Frame,
        record: &Record,
        output: SharedImage,
        reset: u32,
    ) {
        let family = self.handoff.queue_family;
        self.transition(
            commands,
            &Barrier::new(output.image, GENERAL, GENERAL, FAMILY_EXTERNAL, family),
        );
        // Capture the SDK output after acquiring it and before RSF sharpening.
        let captured = Image {
            device: self.setup.device,
            image: output.image,
            format: output.format,
            width: output.width,
            height: output.height,
            layout: GENERAL,
            copy_source: 1,
        };
        unsafe { leaf::capture_parameters(frame, reset) };
        self.capture(commands, &captured, record, c"sr-output-linear", reset);
        unsafe {
            leaf::sharpen(
                self.graphics.handle,
                &self.setup,
                commands,
                frame,
                output.image,
            )
        };
        self.transition(
            commands,
            &Barrier::new(
                output.image,
                GENERAL,
                TRANSFER_SRC,
                FAMILY_IGNORED,
                FAMILY_IGNORED,
            ),
        );
        self.copy(commands, output.image, frame.output.image, self.output());
        self.transition(
            commands,
            &Barrier::new(output.image, TRANSFER_SRC, GENERAL, family, FAMILY_EXTERNAL),
        );
    }

    fn evaluate(
        &mut self,
        commands: Handle,
        frame: &Frame,
        record: &Record,
        images: [SharedImage; 4],
        continuation: &mut Handle,
    ) -> Result<(), i32> {
        let Some(done) = self.history.done.checked_add(2) else {
            return Err(INVALID);
        };
        if self.lease.pending() {
            return Err(NOT_READY);
        }
        let reset = u32::from(
            !self.history.valid
                || self.history.last_frame.checked_add(1) != Some(record.frame_id)
                || record.flags & RSF_FRAME_FLAG_RESET != 0
                || self.history.generation != record.resource_generation,
        );
        self.record_inputs(commands, frame, record, &images, reset);
        let timeline = self.interop.as_ref().unwrap().timeline();
        let ready = done - 1;
        self.lease.begin(commands);
        *continuation = ptr::null_mut();
        let result = unsafe {
            leaf::split(
                &self.handoff,
                commands,
                timeline,
                self.history.done,
                ready,
                done,
                continuation,
            )
        };
        if result != 0 || continuation.is_null() || *continuation == commands {
            *continuation = ptr::null_mut();
            self.terminal = true;
            return Err(if result == 0 {
                INITIALIZATION_FAILED
            } else {
                result
            });
        }

        self.lease.resume(*continuation);
        self.history = History {
            last_frame: record.frame_id,
            done,
            session: record.session_id,
            view: record.view_id,
            generation: record.resource_generation,
            valid: false,
        };
        let camera = &record.camera;
        let [color, depth, motion, output] = images.map(|image| image.dx12_resource);
        let [output_width, output_height] = self.output();
        let dispatch = BridgeFrame {
            struct_size: size_of::<BridgeFrame>() as u32,
            abi_version: RSF_FSR4_BRIDGE_ABI_VERSION,
            color,
            depth,
            motion,
            output,
            render_width: self.render[0],
            render_height: self.render[1],
            output_width,
            output_height,
            jitter_x: camera.jitter_pixels[0],
            jitter_y: camera.jitter_pixels[1],
            motion_scale_x: frame.motion_scale_x,
            motion_scale_y: frame.motion_scale_y,
            delta_ms: record.frame_time_ms,
            near_plane: camera.near_plane,
            far_plane: camera.far_plane,
            vertical_fov: camera.vertical_fov_radians,
            pre_exposure: frame.pre_exposure,
            reset,
            ready_value: ready,
            done_value: done,
        };
        let settings = &frame.sharpening;
        let strength = if settings.struct_size != 0 && settings.mode == SHARPENING_VENDOR {
            settings.sharpness
        } else {
            0.0
        };
        unsafe { leaf::bridge_sharpness(self.bridge, strength) };
        // The bridge orders its done signal after the producer's ready value
        // even when the SDK refuses the dispatch. The host can record fallback
        // on this continuation, with no copy from the failed provider output.
        succeeded(unsafe { leaf::bridge_evaluate(self.bridge, &dispatch) })?;
        self.history.valid = true;
        self.record_output(*continuation, frame, record, images[3], dispatch.reset);
        Ok(())
    }

    fn destroy(&mut self) -> Result<(), i32> {
        if self.terminal || self.lease.pending() {
            return Err(NOT_READY);
        }
        let graphics = self.graphics.handle;
        if self.history.done != 0 {
            succeeded(unsafe {
                leaf::wait(
                    graphics,
                    self.interop.as_ref().unwrap().timeline(),
                    self.history.done,
                    WAIT_NS,
                )
            })?;
        }
        // DX12 done protects the shared payload. Vulkan idle additionally
        // covers the continuation, including copies, captures and sharpening.
        succeeded(unsafe { leaf::idle(graphics) })?;
        // Once SDK teardown starts, keep the imports for retries but close
        // admission. A capture or SDK failure can leave the context half retired.
        self.images = None;
        self.exposure = None;
        if !self.bridge.is_null() {
            succeeded(unsafe { leaf::bridge_prepare_destroy(self.bridge) })?;
        }
        if unsafe { leaf::capture_flush(graphics) } == 0 {
            return Err(UNKNOWN);
        }

        self.history.done = 0;
        unsafe { leaf::clear_sharpen(graphics) };
        drop(self.interop.take());
        succeeded(unsafe { leaf::bridge_destroy(self.bridge) })
    }
}

/// Admits the caller's setup and handoff records, then creates the owner.
#[cfg(feature = "fixture-leaves")]
unsafe fn create(setup: *const Setup, handoff: *const Handoff, output: *mut *mut Owner) -> i32 {
    if output.is_null() {
        return INVALID;
    }
    unsafe { output.write(ptr::null_mut()) };
    use crate::vulkan_sr_split::{admit_setup, private_setup_result};
    let (setup, handoff) = match unsafe { admit_setup(setup, handoff) } {
        Ok(args) => args,
        Err(error) => return private_setup_result(error),
    };
    unsafe { create_admitted(setup, handoff, &mut EngineInputs::default(), output) }
}

/// The split dispatcher's provider (vulkan_sr_split.rs), which has admitted and copied the setup
/// and handoff records.
pub(crate) static PROVIDER: Provider = Provider {
    create: |setup, handoff, extent, owner| unsafe {
        create_admitted(*setup, *handoff, extent, owner.cast())
    },
    plan: |owner, width, height| unsafe { rsf_fsr4vk_plan(owner.cast(), width, height) },
    evaluate: |owner, commands, frame, next| unsafe {
        rsf_fsr4vk_evaluate(owner.cast(), commands, frame, next)
    },
    destroy: |owner| unsafe { rsf_fsr4vk_destroy(owner.cast()) },
    retire: |owner, commands| unsafe { rsf_fsr4vk_retire_commands(owner.cast(), commands) },
    submitted: |owner, commands| unsafe { rsf_fsr4vk_submitted(owner.cast(), commands) },
    info: |owner, info| unsafe { public_info(owner.cast(), &mut *info) },
};

unsafe fn create_admitted(
    mut setup: Setup,
    handoff: Handoff,
    extent: &mut EngineInputs,
    output: *mut *mut Owner,
) -> i32 {
    let wide = match directory::encode(unsafe { CStr::from_ptr(setup.runtime_directory_utf8) }) {
        Ok(wide) => wide,
        Err(directory::Error::Invalid) => return INVALID,
        Err(directory::Error::Allocation) => return OUT_OF_HOST_MEMORY,
    };
    setup.runtime_directory_utf8 = ptr::null();
    let mut graphics = ptr::null_mut();
    let result = unsafe { leaf::open(&setup, &mut graphics) };
    if result != 0 {
        return result;
    }
    let graphics = Graphics { handle: graphics };
    let interop = match Interop::open(&setup, leaf::release_image) {
        Ok(interop) => interop,
        Err(error) => return error,
    };
    let luid = match Interop::adapter_luid(&setup) {
        Ok(luid) => luid,
        Err(error) => return error,
    };
    let owner = allocate_handle(Owner {
        graphics,
        bridge: ptr::null_mut(),
        interop: Some(interop),
        setup,
        handoff,
        lease: SplitLease::new(handoff.abi_version),
        render: [0; 2],
        images: None,
        exposure: None,
        history: History::default(),
        terminal: false,
    });
    if owner.is_null() {
        return OUT_OF_HOST_MEMORY;
    }
    unsafe { output.write(owner) };
    if let Err(error) = unsafe { &mut *owner }.initialize(luid, &wide, extent) {
        if unsafe { rsf_fsr4vk_destroy(owner) } == 0 {
            unsafe { output.write(ptr::null_mut()) };
        }
        return error;
    }
    0
}

unsafe fn rsf_fsr4vk_plan(owner: *const Owner, width: *mut u32, height: *mut u32) -> i32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID;
    };
    if owner.images.is_none() || owner.terminal || width.is_null() || height.is_null() {
        return INVALID;
    }
    unsafe {
        width.write(owner.render[0]);
        height.write(owner.render[1]);
    }
    0
}

/// Called by the C contract test (tests/native_sr_fsr4_vulkan_main.c).
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_fsr4vk_info(owner: *const Owner, info: *mut Info) -> i32 {
    unsafe { owner.as_ref() }.map_or(INVALID, |owner| owner.info(info))
}

unsafe fn public_info(owner: *const Owner, public: &mut rsf_srvk_fsr4_provider_info) -> i32 {
    let Some(owner) = (unsafe { owner.as_ref() }) else {
        return INVALID;
    };
    match owner.query_info() {
        Ok(native) => {
            public.adapter_luid = native.adapter_luid;
            public.provider_version = native.provider_version;
            public.vendor_id = native.vendor_id;
            public.int8_compatibility = native.int8_compatibility;
            0
        }
        Err(error) => error,
    }
}

unsafe fn rsf_fsr4vk_evaluate(
    owner: *mut Owner,
    commands: Handle,
    frame: *const Frame,
    continuation: *mut Handle,
) -> i32 {
    let Some(continuation) = (unsafe { continuation.as_mut() }) else {
        return INVALID;
    };
    *continuation = ptr::null_mut();
    let owner = unsafe { owner.as_mut() };
    if owner
        .as_ref()
        .is_some_and(|owner| owner.terminal || owner.images.is_none())
    {
        return INVALID;
    }
    *continuation = commands;
    let Some(owner) = owner else {
        return INVALID;
    };
    if commands.is_null() || !unsafe { has_capacity(frame) } || unsafe { (*frame).record.is_null() }
    {
        return INVALID;
    }
    let frame = unsafe { &*frame };
    if frame.abi_version != RSF_SRVK_ABI_VERSION {
        return ABI_MISMATCH;
    }
    if frame.sharpening.struct_size != 0 && !sharpening_policy::valid(&frame.sharpening) {
        return INVALID;
    }
    if !unsafe { has_capacity(frame.record) } {
        return INVALID;
    }
    let record = unsafe { &*frame.record };
    if !owner.admits(frame, record) {
        return INVALID;
    }
    owner
        .evaluate(commands, frame, record, owner.images.unwrap(), continuation)
        .err()
        .unwrap_or(0)
}

unsafe fn rsf_fsr4vk_destroy(owner: *mut Owner) -> i32 {
    let Some(owned) = (unsafe { owner.as_mut() }) else {
        return 0;
    };
    if let Err(error) = owned.destroy() {
        return error;
    }
    unsafe { drop(Box::from_raw(owner)) };
    0
}

unsafe fn rsf_fsr4vk_retire_commands(owner: *mut Owner, commands: Handle) {
    if let Some(owner) = unsafe { owner.as_ref() } {
        unsafe { leaf::retire(owner.graphics.handle, commands) };
    }
}

unsafe fn rsf_fsr4vk_submitted(owner: *mut Owner, commands: Handle) -> i32 {
    if let Some(owner) = unsafe { owner.as_mut() }
        && owner.lease.submitted(commands)
    {
        return 0;
    }
    INVALID
}

/// The public bridge entry's refusals, called by the FSR4 SR Vulkan ctest with that entry.
#[cfg(feature = "test-fixtures")]
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_fixture_fsr4sr_public_abi(
    create: unsafe extern "C" fn(*const BridgeCreate, *mut Handle) -> i32,
) -> i32 {
    let mut output = ptr::without_provenance_mut(1);
    let mut setup = BridgeCreate {
        struct_size: size_of::<BridgeCreate>() as u32 - 1,
        abi_version: RSF_FSR4_BRIDGE_ABI_VERSION,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { create(&setup, &mut output) } != INVALID || !output.is_null() {
        return 1;
    }
    setup.struct_size += 1;
    setup.abi_version += 1;
    if unsafe { create(&setup, &mut output) } != ABI_MISMATCH || !output.is_null() {
        return 2;
    }
    let relative: Vec<u16> = "relative".encode_utf16().chain([0]).collect();
    setup.abi_version = RSF_FSR4_BRIDGE_ABI_VERSION;
    setup.runtime_directory = relative.as_ptr();
    if unsafe { create(&setup, &mut output) } != INVALID || !output.is_null() {
        return 3;
    }
    0
}
