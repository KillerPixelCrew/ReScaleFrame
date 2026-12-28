// SPDX-License-Identifier: MIT
//! DLSS super resolution and ray reconstruction on the engine's D3D12 device through NGX, without
//! Streamline. Streamline's plugins make a feature for the render size NVIDIA plans for a mode, and
//! ray reconstruction takes another one for a change of size; here the feature is made for the size
//! the engine draws. It also needs no frame token, so an engine that records its upscaling before
//! it knows the frame's number can share the process with a Streamline that only generates frames.
//!
//! NGX is started once for a process and one device, and stays: Streamline's frame generation uses
//! the same NGX, and shutting it down would take it away there as well.
use crate::dlss_ngx::{
    API, AUTO_EXPOSURE, Code, CommonInfo, DEPTH_INVERTED, Description, Handle, IS_HDR,
    MOTION_LOW_RES, Parameters, QUALITY_VALUES, RAY_RECONSTRUCTION, SUCCESS, SUPER_SAMPLING,
    entries, load_core, returned, wide,
};
use crate::input_dump::Log;
use crate::sys::rsf_sr12_rr_guides as Guides;
use crate::sys::{rsf_dlss_setup as Setup, rsf_sr_frame as Frame};
use rsf_game_sys::backend_result::{
    FEATURE_FAILED, INIT_FAILED, INVALID_ARGUMENT, LOAD_FAILED, MISSING_ENTRY_POINT, NOT_SUPPORTED,
    OK, STALE_RESOURCES, WRONG_API,
};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard};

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

unsafe fn start(
    device: Handle,
    setup: &Setup,
    directories: Vec<Vec<u16>>,
    log: Log,
) -> Result<Started, i32> {
    let module = load_core().ok_or(LOAD_FAILED)?;
    let entries = unsafe { Entries::resolve(module) }.ok_or(MISSING_ENTRY_POINT)?;
    let pointers: Vec<*const u16> = directories.iter().map(|path| path.as_ptr()).collect();
    let info = Box::new(CommonInfo::over(&pointers));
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
    let range = parameters.plan(c"DLSSOptimalSettingsCallback", width, height, quality)?;
    Ok(range.planned.into())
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
    parameters.describe(&Description {
        prefix,
        preset,
        render: made.render,
        output: made.output,
        quality,
        flags: made.flags,
        packed_roughness: evaluation.guides.map(|_| made.packed_roughness),
    });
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
