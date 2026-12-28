// SPDX-License-Identifier: MIT
//! The context of `rescaleframe/ray_reconstruction_vulkan.h`: what an engine enables before it has a
//! device, the decision, and DLSS Ray Reconstruction in the upscaler's place. AMD publishes its
//! provider for Direct3D 12 alone, so on Vulkan it is refused with that reason.
use super::common::{Common, Latch, Store, positive_or_one};
use super::ngx_vk::{Dlss, Evaluation, Made, NAME, Ngx, Place, TEXTURES};
use super::{Capability, Settings, input_names};
use crate::dlss_ngx::{
    AUTO_EXPOSURE, DEPTH_INVERTED, IS_HDR, MOTION_JITTERED, MOTION_LOW_RES, QUALITY_VALUES,
};
use crate::dx12_vulkan_platform::entry;
use crate::input_dump::Log;
use crate::sr_session::{checked, has_capacity};
use crate::sync::lock;
use crate::sys::*;
use crate::vulkan_sr_inputs::EngineInputs;
use ash::vk::{self, Handle as _};
use rsf_game_sys::backend_result::{
    ABI_MISMATCH, FEATURE_FAILED, INVALID_ARGUMENT, MISSING_ENTRY_POINT, NOT_READY, NOT_SUPPORTED,
    OK,
};
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};

type Handle = *mut c_void;
const NVIDIA: u32 = 0x10de;
const READ: u32 = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw() as u32;
const GENERAL: u32 = vk::ImageLayout::GENERAL.as_raw() as u32;
const SAMPLED: u32 = vk::ImageUsageFlags::SAMPLED.as_raw();
const STORAGE: u32 = vk::ImageUsageFlags::STORAGE.as_raw();
/// FidelityFX SDK 2.4.0 has `amd_fidelityfx_denoiser_dx12.dll` and no such file for Vulkan, and its
/// manual asks for DirectX 12.
const FSR: &str =
    "FSR Ray Regeneration: AMD has published it for Direct3D 12 only, not for Vulkan.";

// ---- What the images may be ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Float,
    Unorm,
    Snorm,
    Depth,
}

/// Channels and kind of the formats a guide can have. sRGB ones are not among them: NVIDIA's guide
/// says so for the albedos (3.4.1, 3.4.2).
fn format(raw: u32) -> Option<(u32, Kind)> {
    use Kind::{Depth, Float, Snorm, Unorm};
    Some(match vk::Format::from_raw(raw as i32) {
        vk::Format::R8_UNORM | vk::Format::R16_UNORM => (1, Unorm),
        vk::Format::R8G8_UNORM | vk::Format::R16G16_UNORM => (2, Unorm),
        vk::Format::R8G8B8A8_UNORM
        | vk::Format::B8G8R8A8_UNORM
        | vk::Format::A2B10G10R10_UNORM_PACK32
        | vk::Format::A2R10G10B10_UNORM_PACK32
        | vk::Format::R16G16B16A16_UNORM => (4, Unorm),
        vk::Format::R8G8B8A8_SNORM | vk::Format::R16G16B16A16_SNORM => (4, Snorm),
        vk::Format::R16_SFLOAT | vk::Format::R32_SFLOAT => (1, Float),
        vk::Format::R16G16_SFLOAT | vk::Format::R32G32_SFLOAT => (2, Float),
        vk::Format::B10G11R11_UFLOAT_PACK32 => (3, Float),
        vk::Format::R16G16B16A16_SFLOAT | vk::Format::R32G32B32A32_SFLOAT => (4, Float),
        vk::Format::D16_UNORM
        | vk::Format::X8_D24_UNORM_PACK32
        | vk::Format::D32_SFLOAT
        | vk::Format::D16_UNORM_S8_UINT
        | vk::Format::D24_UNORM_S8_UINT
        | vk::Format::D32_SFLOAT_S8_UINT => (1, Depth),
        _ => return None,
    })
}

pub(super) fn has_depth(raw: u32) -> bool {
    matches!(format(raw), Some((_, Kind::Depth)))
}

/// Whether NVIDIA's guide takes the format for an input (sections 3.4.1 to 3.4.9).
fn suits(input: u32, raw: u32) -> bool {
    let Some((channels, kind)) = format(raw) else {
        return false;
    };
    match input {
        RSF_RR_INPUT_COLOR => channels >= 3 && kind == Kind::Float,
        RSF_RR_INPUT_DEPTH => {
            kind == Kind::Depth
                || [vk::Format::R32_SFLOAT, vk::Format::R16_UNORM]
                    .contains(&vk::Format::from_raw(raw as i32))
        }
        RSF_RR_INPUT_MOTION | RSF_RR_INPUT_SPECULAR_MOTION => channels == 2 && kind == Kind::Float,
        RSF_RR_INPUT_NORMALS => channels == 4 && matches!(kind, Kind::Float | Kind::Snorm),
        RSF_RR_INPUT_ROUGHNESS => matches!(kind, Kind::Float | Kind::Unorm),
        RSF_RR_INPUT_DIFFUSE_ALBEDO | RSF_RR_INPUT_SPECULAR_ALBEDO => {
            channels >= 3 && matches!(kind, Kind::Float | Kind::Unorm)
        }
        RSF_RR_INPUT_SPECULAR_DISTANCE => channels == 1 && kind == Kind::Float,
        _ => false,
    }
}

/// What is wrong with an image, or nothing.
fn fault(
    image: &rsf_rrvk_image,
    extent: [u32; 2],
    layout: u32,
    usage: u32,
    suits: bool,
) -> Option<String> {
    if image.image == 0 || image.view == 0 {
        Some("is not handed in".to_owned())
    } else if image.width < extent[0] || image.height < extent[1] {
        Some(format!(
            "has {}x{} of {}x{} pixels",
            image.width, image.height, extent[0], extent[1]
        ))
    } else if !suits {
        Some(format!("has a format it does not take, {}", image.format))
    } else if image.layout != layout {
        Some(format!("is in layout {} instead of {layout}", image.layout))
    } else if image.usage & usage != usage {
        Some(format!("was made without usage {usage:#x}"))
    } else {
        None
    }
}

/// The inputs of DLSS in the order of `TEXTURES`, which the picture ends.
fn inputs(frame: &rsf_rrvk_frame) -> [(u32, &rsf_rrvk_image); TEXTURES.len() - 1] {
    [
        (RSF_RR_INPUT_COLOR, &frame.color),
        (RSF_RR_INPUT_DEPTH, &frame.depth),
        (RSF_RR_INPUT_MOTION, &frame.motion),
        (RSF_RR_INPUT_NORMALS, &frame.normals),
        (RSF_RR_INPUT_ROUGHNESS, &frame.roughness),
        (RSF_RR_INPUT_DIFFUSE_ALBEDO, &frame.diffuse_albedo),
        (RSF_RR_INPUT_SPECULAR_ALBEDO, &frame.specular_albedo),
        (RSF_RR_INPUT_SPECULAR_DISTANCE, &frame.specular_distance),
        (RSF_RR_INPUT_SPECULAR_MOTION, &frame.specular_motion),
    ]
}

// ---- Before there is a device ----

/// Names that live until the process ends, as the interface promises. Asking again gives the same.
struct Names {
    names: Vec<CString>,
    pointers: Vec<*const c_char>,
    text: CString,
}

// The pointers are into `names`, which nothing changes.
unsafe impl Send for Names {}
unsafe impl Sync for Names {}

fn keep(names: Vec<CString>, text: &str) -> &'static Names {
    static KEPT: Mutex<Vec<&'static Names>> = Mutex::new(Vec::new());
    let text = super::common::c_text(text);
    let mut kept = lock(&KEPT);
    if let Some(&same) = kept.iter().find(|it| it.names == names && it.text == text) {
        return same;
    }
    let pointers = names.iter().map(|name| name.as_ptr()).collect();
    let new: &'static Names = Box::leak(Box::new(Names {
        names,
        pointers,
        text,
    }));
    kept.push(new);
    new
}

/// The answer for the interface. `features` are what a provider wants beside its extensions.
fn requirements(
    needs: Result<Vec<CString>, Capability>,
    always: u32,
    features: u32,
) -> rsf_rrvk_requirements {
    let (reason, names, text, features) = match needs {
        Ok(names) => (
            RSF_RR_REASON_NONE,
            names,
            format!("{NAME} can run with this."),
            always | features,
        ),
        Err(no) => (no.reason, Vec::new(), no.text, always),
    };
    let kept = keep(names, &text);
    rsf_rrvk_requirements {
        struct_size: size_of::<rsf_rrvk_requirements>() as u32,
        reason,
        text_utf8: kept.text.as_ptr(),
        extension_count: kept.pointers.len() as u32,
        features,
        extensions: if kept.pointers.is_empty() {
            null()
        } else {
            kept.pointers.as_ptr()
        },
    }
}

/// NVIDIA's queries name extensions only. DLSS takes addresses of its buffers as well, which is an
/// error of Vulkan's rules without this feature (NgxDeviceRequirements.cs).
const DLSS_FEATURES: u32 = RSF_RRVK_FEATURE_BUFFER_DEVICE_ADDRESS;

pub(super) fn instance_needs(ngx: Result<Ngx, Capability>, place: &Place) -> rsf_rrvk_requirements {
    let needs = place.model().and_then(|()| ngx?.instance_extensions(place));
    requirements(needs, 0, 0)
}

pub(super) fn device_needs(
    ngx: impl FnOnce() -> Result<Ngx, Capability>,
    place: &Place,
    vendor: u32,
    [instance, physical]: [Handle; 2],
) -> rsf_rrvk_requirements {
    let needs = nvidia(vendor).and_then(|()| {
        place.model()?;
        let ngx = ngx()?;
        let support = ngx.support(place, instance, physical);
        if support.reason != RSF_RR_REASON_NONE {
            return Err(support);
        }
        ngx.device_extensions(place, instance, physical)
    });
    requirements(needs, RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE, DLSS_FEATURES)
}

fn nvidia(vendor: u32) -> Result<(), Capability> {
    if vendor == NVIDIA {
        return Ok(());
    }
    Err(Capability::no(
        RSF_RR_REASON_CARD,
        format!("{NAME} needs an NVIDIA RTX card."),
    ))
}

unsafe fn vendor(proc: rsf_vk_get_proc, instance: Handle, physical: Handle) -> Result<u32, i32> {
    let get: vk::PFN_vkGetPhysicalDeviceProperties =
        unsafe { entry(proc, instance, c"vkGetPhysicalDeviceProperties") }
            .ok_or(MISSING_ENTRY_POINT)?;
    let mut properties = vk::PhysicalDeviceProperties::default();
    unsafe {
        get(
            vk::PhysicalDevice::from_raw(physical as u64),
            &mut properties,
        )
    };
    Ok(properties.vendor_id)
}

// ---- The context ----

/// How far the engine's submissions have come.
struct Timeline {
    device: vk::Device,
    semaphore: vk::Semaphore,
    get: vk::PFN_vkGetSemaphoreCounterValue,
}

impl Timeline {
    fn completed(&self) -> u64 {
        let mut value = 0;
        match unsafe { (self.get)(self.device, self.semaphore, &mut value) } {
            vk::Result::SUCCESS => value,
            // Nothing runs on a lost device any more.
            vk::Result::ERROR_DEVICE_LOST => u64::MAX,
            _ => 0,
        }
    }
}

struct State {
    dlss: Option<Dlss>,
    /// The last value the engine gave a recording.
    last: u64,
    /// The last frame that was evaluated: its history goes on with the next number.
    evaluated: Option<u64>,
    /// The size the engine named, or why it cannot be used.
    size: Result<Size, String>,
}

#[derive(Clone, Copy)]
struct Size {
    render: [u32; 2],
    output: [u32; 2],
    /// One of `QUALITY_VALUES`.
    quality: i32,
}

/// The context. Its state is locked before what it has in common with the overlay.
pub(super) struct Context {
    log: Log,
    pub(super) common: Arc<Common>,
    timeline: Timeline,
    state: Mutex<State>,
}

/// DLSS on this device, or why it is not there.
fn dlss(
    setup: &rsf_rrvk_setup,
    place: Option<Place>,
    vendor: u32,
    ngx: impl FnOnce() -> Result<Ngx, Capability>,
    log: Log,
) -> Result<Dlss, Capability> {
    let refused = |text: String| Capability::no(RSF_RR_REASON_REFUSED, format!("{NAME}: {text}."));
    nvidia(vendor)?;
    let place = place.ok_or_else(|| {
        Capability::no(
            RSF_RR_REASON_RUNTIME_MISSING,
            format!("{NAME}: the engine named no folder for it."),
        )
    })?;
    place.model()?;
    if setup.features & DLSS_FEATURES != DLSS_FEATURES {
        return Err(refused(
            "the device was made without bufferDeviceAddress".to_owned(),
        ));
    }
    let ngx = ngx()?;
    let handles = [setup.instance, setup.physical_device, setup.device];
    let support = ngx.support(&place, handles[0], handles[1]);
    if support.reason != RSF_RR_REASON_NONE {
        return Err(support);
    }
    let enabled: &[*const c_char] = if setup.extensions.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(setup.extensions, setup.extension_count as usize) }
    };
    let lacking: Vec<_> = ngx
        .device_extensions(&place, handles[0], handles[1])?
        .into_iter()
        .filter(|name| {
            !enabled
                .iter()
                .any(|it| !it.is_null() && unsafe { CStr::from_ptr(*it) } == name.as_c_str())
        })
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    if !lacking.is_empty() {
        return Err(refused(format!(
            "the device was made without {}",
            lacking.join(", ")
        )));
    }
    Dlss::open(&ngx, place, handles, setup.ngx_shared != 0, log)
}

impl Context {
    pub(super) unsafe fn create(
        setup: *const rsf_rrvk_setup,
        ngx: impl FnOnce() -> Result<Ngx, Capability>,
    ) -> Result<Self, i32> {
        let setup = unsafe { checked(setup) }.ok_or(INVALID_ARGUMENT)?;
        if setup.abi_version != RSF_RRVK_ABI_VERSION {
            return Err(ABI_MISMATCH);
        }
        let place = if setup.runtime.is_null() {
            None
        } else {
            Some(unsafe { Place::read(setup.runtime) }?)
        };
        let handles = [setup.instance, setup.physical_device, setup.device];
        if handles.contains(&null_mut())
            || setup.timeline == 0
            || setup.features & RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE == 0
            || (setup.extensions.is_null() && setup.extension_count != 0)
        {
            return Err(INVALID_ARGUMENT);
        }
        let (store, settings) = unsafe {
            Store::open(
                setup.configuration_path.cast(),
                setup.configuration_section.cast(),
                setup.defaults,
            )
        }?;
        let log = Log::new(setup.log, setup.user);
        let timeline = Timeline {
            device: vk::Device::from_raw(setup.device as u64),
            semaphore: vk::Semaphore::from_raw(setup.timeline),
            get: unsafe {
                entry(
                    setup.device_proc,
                    setup.device,
                    c"vkGetSemaphoreCounterValue",
                )
            }
            .ok_or(MISSING_ENTRY_POINT)?,
        };
        let vendor = unsafe { vendor(setup.instance_proc, setup.instance, setup.physical_device) }?;
        let (dlss, there) = match dlss(setup, place, vendor, ngx, log) {
            Ok(dlss) => (Some(dlss), Capability::there(format!("{NAME} can run."))),
            Err(no) => (None, no),
        };
        // By the providers' order.
        let capabilities = [there, Capability::no(RSF_RR_REASON_API, FSR)];
        let sdr = setup.input_sdr != 0;
        Ok(Self {
            log,
            common: Arc::new(Common::new(sdr, log, store, capabilities, settings)),
            timeline,
            state: Mutex::new(State {
                dlss,
                last: 0,
                evaluated: None,
                size: Err("the engine has not named its size".to_owned()),
            }),
        })
    }

    /// Takes a size for the frames from now on, or remembers why it cannot.
    pub(super) fn set_size(
        &self,
        quality: u32,
        output: [u32; 2],
        extent: &mut EngineInputs,
    ) -> Result<[u32; 2], i32> {
        let Some(&value) = QUALITY_VALUES.get(quality as usize) else {
            return Err(INVALID_ARGUMENT);
        };
        if output.contains(&0) {
            return Err(INVALID_ARGUMENT);
        }
        let mut state = lock(&self.state);
        let planned = state
            .dlss
            .as_ref()
            .and_then(|dlss| dlss.plan(output, quality));
        let (range, render) = match planned {
            // Without a provider every decision says that already.
            None => return Err(NOT_SUPPORTED),
            Some(Ok(range)) => {
                extent.exposure_unused(NAME);
                (Some(range), extent.settle(NAME, range))
            }
            Some(Err(result)) => (None, Err(result)),
        };
        state.size = match (render, range) {
            (Ok(render), _) => Ok(Size {
                render,
                output,
                quality: value,
            }),
            (Err(_), Some(range)) => Err(range.refusal(NAME, extent.wanted())),
            (Err(result), None) => Err(format!("NVIDIA's library planned no size: {result}")),
        };
        if let Err(why) = &state.size {
            self.log.say(&format!("{why}."));
        }
        render
    }

    /// Whether the engine's submissions have passed everything recorded here.
    pub(super) fn idle(&self) -> bool {
        lock(&self.state).last <= self.timeline.completed()
    }

    pub(super) fn begin(&self, request: &rsf_rr_request) -> Result<rsf_rr_decision, i32> {
        let render = [request.render_width, request.render_height];
        if render.contains(&0) {
            return Err(INVALID_ARGUMENT);
        }
        let mut state = lock(&self.state);
        if let Some(answer) = self.common.decided(request.frame) {
            return Ok(answer);
        }
        // Rays stay raw only for a frame that can be carried out.
        let hindrance = match &state.size {
            _ if state.dlss.is_none() => None,
            Ok(size) if size.render == render => None,
            Ok(size) => Some(format!(
                "{NAME} was set to {}x{}, and the frame has {}x{}.",
                size.render[0], size.render[1], render[0], render[1]
            )),
            Err(why) => Some(format!("{NAME} is left out: {why}.")),
        };
        let decision = match hindrance {
            None => self.common.decide(request),
            Some(why) => {
                let mut capabilities = self.common.capabilities.clone();
                capabilities[0] = Capability::no(RSF_RR_REASON_REFUSED, why);
                self.common.decide_by(request, &capabilities)
            }
        };
        if let Some(dlss) = &mut state.dlss {
            if decision.provider != RSF_RR_DLSS {
                dlss.retire();
            }
            dlss.collect(self.timeline.completed());
        }
        Ok(self.common.latch(request, decision))
    }

    fn denoise(&self, frame: &rsf_rrvk_frame) -> i32 {
        self.log.say(&format!(
            "Ray reconstruction of frame {} was asked to denoise by itself, which its decision did \
             not say: no provider on Vulkan does.",
            frame.frame
        ));
        NOT_READY
    }

    pub(super) fn evaluate(&self, commands: Handle, frame: &rsf_rrvk_frame, value: u64) -> i32 {
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let latched = self
            .common
            .latched(frame.frame)
            .filter(|it| it.kind == RSF_RR_KIND_JOINT);
        let Some(latched) = latched.filter(|_| state.evaluated != Some(frame.frame)) else {
            self.log.say(&format!(
                "Frame {} was given to ray reconstruction without a decision for it, or twice.",
                frame.frame
            ));
            return NOT_READY;
        };
        match self.carry_out(state, latched, commands, frame, value) {
            Ok(()) => {
                state.evaluated = Some(frame.frame);
                OK
            }
            Err((result, why)) => {
                self.common.fail(RSF_RR_DLSS);
                if let Some(dlss) = &mut state.dlss {
                    dlss.retire();
                }
                self.log.say(&format!(
                    "{NAME} did not take frame {}: {why}. The game's own denoiser runs from the \
                     next frame on.",
                    frame.frame
                ));
                result
            }
        }
    }

    fn carry_out(
        &self,
        state: &mut State,
        latched: Latch,
        commands: Handle,
        frame: &rsf_rrvk_frame,
        value: u64,
    ) -> Result<(), (i32, String)> {
        let no = |why: &str| (INVALID_ARGUMENT, why.to_owned());
        if value == 0 || value < state.last {
            return Err(no("the timeline's value fell"));
        }
        // The size may have changed since the decision.
        let size = match &state.size {
            Ok(size) if size.render == latched.render => *size,
            _ => return Err(no("its size was changed after the decision")),
        };
        let output = size.output;
        let camera = camera(frame, size)
            .ok_or_else(|| no("its camera is not there, not finite or of another size"))?;
        let motion_scale = [0, 1].map(|at| -(latched.render[at] as f32) * frame.motion_to_uv[at]);
        if motion_scale.iter().any(|it| !it.is_finite() || *it == 0.0) {
            return Err(no("motion_to_uv is zero or not finite"));
        }
        let (images, packed_roughness) = pictures(frame, latched, output)
            .map_err(|faults| (INVALID_ARGUMENT, faults.join("; ")))?;
        let flag = |on: bool, flag: i32| if on { flag } else { 0 };
        let settings: Settings = self.common.settings();
        let evaluation = Evaluation {
            commands,
            made: Made {
                render: latched.render,
                output,
                quality: size.quality,
                // As on Direct3D 12 without an exposure texture. NVIDIA's guide says that ray
                // reconstruction does not read an exposure (3.7).
                flags: IS_HDR
                    | MOTION_LOW_RES
                    | AUTO_EXPOSURE
                    | flag(camera.depth_inverted != 0, DEPTH_INVERTED)
                    | flag(camera.motion_jittered != 0, MOTION_JITTERED),
                packed_roughness,
                preset: settings.dlss_preset,
            },
            images,
            camera,
            motion_scale,
            pre_exposure: positive_or_one(frame.pre_exposure),
            reset: frame.flags & RSF_RRVK_RESET != 0
                || state.evaluated.map(|last| last.wrapping_add(1)) != Some(frame.frame),
        };
        let dlss = state
            .dlss
            .as_mut()
            .ok_or_else(|| (NOT_SUPPORTED, "it is not there".to_owned()))?;
        // From here on the command buffer may use it.
        state.last = value;
        dlss.collect(self.timeline.completed());
        dlss.evaluate(&evaluation, value)
            .map_err(|why| (FEATURE_FAILED, why))
    }

    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        lock(&self.state).dlss.as_ref().map_or(0, Dlss::waiting)
    }
}

fn camera(frame: &rsf_rrvk_frame, size: Size) -> Option<&rsf_camera_frame> {
    let camera = unsafe { checked(frame.camera) }?;
    let numbers = camera
        .world_to_view
        .iter()
        .chain(&camera.view_to_clip)
        .chain(&camera.jitter_pixels)
        .chain([&camera.frame_time_seconds]);
    (camera.abi_version == RSF_GAME_CAMERA_ABI_VERSION
        && [camera.render_width, camera.render_height] == size.render
        && [camera.output_width, camera.output_height] == size.output
        && numbers.into_iter().all(|it| it.is_finite()))
    .then_some(camera)
}

type Images<'a> = [Option<&'a rsf_rrvk_image>; TEXTURES.len()];

/// The images NGX gets and whether the roughness is in the normals, or everything that is wrong with
/// what the decision was promised.
fn pictures(
    frame: &rsf_rrvk_frame,
    latched: Latch,
    output: [u32; 2],
) -> Result<(Images<'_>, bool), Vec<String>> {
    let mut images = [None; TEXTURES.len()];
    let mut faults = Vec::new();
    let mut packed = false;
    for (to, (input, image)) in images.iter_mut().zip(inputs(frame)) {
        if latched.inputs & input == 0 {
            continue;
        }
        if input == RSF_RR_INPUT_ROUGHNESS && image.image == 0 {
            // The normals are held against their own rule, which has a fourth channel.
            packed = true;
            continue;
        }
        let suits = suits(input, image.format);
        match fault(image, latched.render, READ, SAMPLED, suits) {
            Some(fault) => faults.push(format!("{} {fault}", input_names(input))),
            None => *to = Some(image),
        }
    }
    let picture = &frame.output;
    let suits = suits(RSF_RR_INPUT_COLOR, picture.format);
    if let Some(fault) = fault(picture, output, GENERAL, STORAGE, suits) {
        faults.push(format!("the output {fault}"));
    } else if inputs(frame)
        .iter()
        .any(|(_, image)| image.image == picture.image)
    {
        faults.push("the output is one of the inputs".to_owned());
    }
    images[TEXTURES.len() - 1] = Some(picture);
    if faults.is_empty() {
        Ok((images, packed))
    } else {
        Err(faults)
    }
}

// ---- The interface ----

unsafe fn context<'a>(raw: *const rsf_rrvk) -> Option<&'a Context> {
    unsafe { raw.cast::<Context>().as_ref() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_instance_requirements(
    runtime: *const rsf_rrvk_runtime,
    out: *mut rsf_rrvk_requirements,
) -> i32 {
    if !unsafe { has_capacity(out) } {
        return INVALID_ARGUMENT;
    }
    match unsafe { Place::read(runtime) } {
        Ok(place) => {
            unsafe { out.write(instance_needs(Ngx::load(), &place)) };
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_device_requirements(
    runtime: *const rsf_rrvk_runtime,
    instance: Handle,
    physical: Handle,
    proc: rsf_vk_get_proc,
    out: *mut rsf_rrvk_requirements,
) -> i32 {
    if !unsafe { has_capacity(out) } || instance.is_null() || physical.is_null() {
        return INVALID_ARGUMENT;
    }
    let answer = unsafe { Place::read(runtime) }.and_then(|place| {
        let vendor = unsafe { vendor(proc, instance, physical) }?;
        Ok(device_needs(
            Ngx::load,
            &place,
            vendor,
            [instance, physical],
        ))
    });
    match answer {
        Ok(needs) => {
            unsafe { out.write(needs) };
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_create(setup: *const rsf_rrvk_setup, out: *mut *mut rsf_rrvk) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return INVALID_ARGUMENT;
    };
    *out = null_mut();
    match unsafe { Context::create(setup, Ngx::load) } {
        Ok(context) => {
            super::panel::show(&context.common);
            *out = Box::into_raw(Box::new(context)).cast();
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_destroy(raw: *mut rsf_rrvk) -> i32 {
    match unsafe { context(raw) } {
        None => OK,
        Some(context) if !context.idle() => NOT_READY,
        Some(_) => {
            drop(unsafe { Box::from_raw(raw.cast::<Context>()) });
            OK
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_set_size(
    raw: *mut rsf_rrvk,
    quality: u32,
    output_width: u32,
    output_height: u32,
    wire: *mut rsf_srvk_engine_inputs,
) -> i32 {
    let Some(context) = (unsafe { context(raw) }) else {
        return INVALID_ARGUMENT;
    };
    let mut extent = match unsafe { EngineInputs::read(wire) } {
        Ok(extent) => extent,
        Err(error) => return error,
    };
    let taken = context.set_size(quality, [output_width, output_height], &mut extent);
    unsafe { extent.write(wire, taken.ok()) };
    taken.err().unwrap_or(OK)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_begin_frame(
    raw: *mut rsf_rrvk,
    request: *const rsf_rr_request,
    decision: *mut rsf_rr_decision,
) -> i32 {
    let (Some(context), Some(request)) = (unsafe { context(raw) }, unsafe { checked(request) })
    else {
        return INVALID_ARGUMENT;
    };
    if !unsafe { has_capacity(decision) } {
        return INVALID_ARGUMENT;
    }
    match context.begin(request) {
        Ok(answer) => {
            unsafe { decision.write(answer) };
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_denoise(
    raw: *mut rsf_rrvk,
    commands: Handle,
    frame: *const rsf_rrvk_frame,
    _value: u64,
) -> i32 {
    match (unsafe { context(raw) }, unsafe { checked(frame) }) {
        (Some(context), Some(frame)) if !commands.is_null() => context.denoise(frame),
        _ => INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_evaluate(
    raw: *mut rsf_rrvk,
    commands: Handle,
    frame: *const rsf_rrvk_frame,
    value: u64,
) -> i32 {
    match (unsafe { context(raw) }, unsafe { checked(frame) }) {
        (Some(context), Some(frame)) if !commands.is_null() => {
            context.evaluate(commands, frame, value)
        }
        _ => INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_get_options(
    raw: *const rsf_rrvk,
    options: *mut rsf_rr_options,
) -> i32 {
    match unsafe { context(raw) } {
        Some(context) if unsafe { has_capacity(options) } => {
            unsafe { options.write(context.common.settings().write()) };
            OK
        }
        _ => INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_set_options(
    raw: *mut rsf_rrvk,
    options: *const rsf_rr_options,
) -> i32 {
    let settings = unsafe { checked(options) }.and_then(Settings::read);
    let (Some(context), Some(settings)) = (unsafe { context(raw) }, settings) else {
        return INVALID_ARGUMENT;
    };
    context.common.set_settings(settings);
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rrvk_get_provider(
    raw: *const rsf_rrvk,
    id: u32,
    out: *mut rsf_rr_provider,
) -> i32 {
    let provider = unsafe { context(raw) }.and_then(|context| context.common.provider(id));
    match provider {
        Some(provider) if unsafe { has_capacity(out) } => {
            unsafe { out.write(provider) };
            OK
        }
        _ => INVALID_ARGUMENT,
    }
}
