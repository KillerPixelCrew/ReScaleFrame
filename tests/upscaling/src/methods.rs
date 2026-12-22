// SPDX-License-Identifier: MIT
//! What is compared: every SR backend of the Runtime through `rsf_sr12`, and a plain TAA.
use crate::gpu::{Gpu, Kernel, Result, Texture};
use crate::scene::{Inputs, NEAR, Scenario, TAN_HALF_FOV};
use rsf_game_sys::{
    RSF_GAME_CAMERA_ABI_VERSION, RSF_GAME_RENDER_RESET, rsf_camera_frame, rsf_game_render_pass,
};
use rsf_orchestrator::sys::*;
use std::ffi::{CStr, CString, c_char, c_void};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

type Handle = *mut c_void;

// `rsf_quality` of backend.h, whose cast literals bindgen leaves out.
const RSF_QUALITY_NATIVE: u32 = 0;
const RSF_QUALITY_QUALITY: u32 = 1;
const RSF_QUALITY_BALANCED: u32 = 2;
const RSF_QUALITY_PERFORMANCE: u32 = 3;
const RSF_QUALITY_ULTRA_PERFORMANCE: u32 = 4;
const RSF_QUALITY_ULTRA_QUALITY: u32 = 5;

unsafe extern "C" {
    fn rsf_sr12_create(setup: *const rsf_sr12_setup, out: *mut Handle) -> i32;
    fn rsf_sr12_evaluate_inputs(
        owner: Handle,
        list: Handle,
        pass: *const rsf_game_render_pass,
        slot: u32,
        inputs: *const rsf_sr12_inputs,
    ) -> i32;
    fn rsf_stuaa_set_options(options: *const rsf_stuaa_options) -> i32;
    fn rsf_sr12_destroy(owner: Handle);
    fn rsf_sr12_dlss_register_ngx(
        device: Handle,
        setup: *const rsf_dlss_setup,
        out: *mut Handle,
    ) -> i32;
}

/// Where the vendors' files are; a method without its folder is left out, and that is said.
#[derive(Default)]
pub struct Folders {
    pub fsr: CString,
    pub xess: CString,
    pub dlss: CString,
}

pub static VERBOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe extern "C" fn log(_: Handle, message: *const c_char) {
    if message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let routine = ["Normalized motion", "SR provider history"]
        .iter()
        .any(|start| text.starts_with(start));
    if VERBOSE.load(std::sync::atomic::Ordering::Relaxed) || !routine {
        eprintln!("  runtime: {}", text.trim_end());
    }
}

pub struct Shape {
    pub render: [u32; 2],
    pub output: [u32; 2],
}

/// One frame for one method.
pub struct Frame<'a> {
    pub scenario: Scenario,
    pub number: u32,
    pub jitter: [f32; 2],
    pub previous_jitter: [f32; 2],
    pub inputs: &'a Inputs,
    pub exposure: &'a Texture,
    pub output: &'a Texture,
    /// What the colour was multiplied with.
    pub pre_exposure: f32,
}

pub trait Method {
    fn record(&mut self, gpu: &mut Gpu, shape: &Shape, frame: &Frame) -> Result<()>;
}

pub struct Rsf {
    owner: Handle,
    /// STUAA has one set of options for the process, so each method sets its own.
    pub stuaa: Option<rsf_stuaa_options>,
}

/// `rsf_quality` for the ratio. XeSS wants the mode whose range of input sizes holds it.
fn quality(backend: u32, shape: &Shape) -> u32 {
    let ratio = shape.output[0] as f32 / shape.render[0] as f32;
    let steps: &[(f32, u32)] = if backend == RSF_SR_XESS {
        &[
            (1.01, RSF_QUALITY_NATIVE),
            (1.51, RSF_QUALITY_ULTRA_QUALITY),
            (1.71, RSF_QUALITY_QUALITY),
            (2.01, RSF_QUALITY_BALANCED),
            (2.31, RSF_QUALITY_PERFORMANCE),
        ]
    } else {
        &[
            (1.01, RSF_QUALITY_NATIVE),
            (1.6, RSF_QUALITY_QUALITY),
            (1.85, RSF_QUALITY_BALANCED),
            (2.1, RSF_QUALITY_PERFORMANCE),
        ]
    };
    steps
        .iter()
        .find(|(up_to, _)| ratio <= *up_to)
        .map_or(RSF_QUALITY_ULTRA_PERFORMANCE, |(_, quality)| *quality)
}

impl Rsf {
    pub fn new(gpu: &Gpu, backend: u32, shape: &Shape, folders: &Folders) -> Result<Self> {
        let device = gpu.device.as_raw();
        let mut setup = rsf_sr12_setup {
            struct_size: size_of::<rsf_sr12_setup>() as u32,
            abi_version: 2,
            device,
            backend,
            quality: quality(backend, shape),
            output_width: shape.output[0],
            output_height: shape.output[1],
            inverted_depth: 1,
            fsr2_directory_utf8: folders.fsr.as_ptr(),
            fsr3_directory_utf8: folders.fsr.as_ptr(),
            fsr4_directory_utf8: folders.fsr.as_ptr(),
            xess_directory_utf8: folders.xess.as_ptr(),
            log: Some(log),
            render_width: shape.render[0],
            render_height: shape.render[1],
            engine_input_extents: 1,
            external_exposure: 1,
            output_unordered: 1,
            ..Default::default()
        };
        if backend == RSF_SR_DLSS {
            // NGX starts once for the process, so its registration is kept for the run.
            static REGISTRATION: std::sync::OnceLock<std::result::Result<usize, i32>> =
                std::sync::OnceLock::new();
            setup.dlss = rsf_dlss_setup {
                struct_size: size_of::<rsf_dlss_setup>() as u32,
                abi_version: RSF_DLSS_ABI_VERSION,
                plugin_directory_utf8: folders.dlss.as_ptr(),
                engine_version_utf8: c"1.0".as_ptr(),
                project_id_utf8: c"0f5b3c0e-7f0a-4b61-9d52-3f0a6f1f2a10".as_ptr(),
                require_signature: 1,
                log: Some(log),
                ..Default::default()
            };
            let made = REGISTRATION.get_or_init(|| {
                let mut made = std::ptr::null_mut();
                match unsafe { rsf_sr12_dlss_register_ngx(device, &setup.dlss, &mut made) } {
                    0 => Ok(made as usize),
                    refused => Err(refused),
                }
            });
            setup.dlss_registration =
                made.map_err(|result| format!("DLSS registration refused: {result}"))? as Handle;
        }
        let mut owner = std::ptr::null_mut();
        match unsafe { rsf_sr12_create(&setup, &mut owner) } {
            0 => Ok(Self { owner, stuaa: None }),
            result => Err(format!("SR backend {backend} refused: {result}")),
        }
    }
}

impl Rsf {
    fn set_stuaa(&self, options: &rsf_stuaa_options) -> Result<()> {
        match unsafe { rsf_stuaa_set_options(options) } {
            0 => Ok(()),
            result => Err(format!("STUAA options refused: {result}")),
        }
    }
}

impl Drop for Rsf {
    fn drop(&mut self) {
        unsafe { rsf_sr12_destroy(self.owner) };
    }
}

/// The camera of a scene as the Runtime is told of it.
pub fn camera(
    scenario: Scenario,
    number: u32,
    shape: &Shape,
    [jitter, previous]: [[f32; 2]; 2],
) -> rsf_camera_frame {
    let aspect = shape.output[0] as f32 / shape.output[1] as f32;
    let (sx, sy) = (TAN_HALF_FOV * aspect, TAN_HALF_FOV);
    rsf_camera_frame {
        struct_size: size_of::<rsf_camera_frame>() as u32,
        abi_version: RSF_GAME_CAMERA_ABI_VERSION,
        view_to_clip: [
            1.0 / sx,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0 / sy,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            NEAR,
            0.0,
        ],
        clip_to_view: [
            sx,
            0.0,
            0.0,
            0.0,
            0.0,
            sy,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0 / NEAR,
            0.0,
            0.0,
            1.0,
            0.0,
        ],
        clip_to_previous_clip: scenario.clip_to_previous(number, aspect),
        jitter_pixels: jitter,
        previous_jitter_pixels: previous,
        render_width: shape.render[0],
        render_height: shape.render[1],
        output_width: shape.output[0],
        output_height: shape.output[1],
        near_plane: NEAR,
        far_plane: 1000.0,
        vertical_fov_radians: TAN_HALF_FOV.atan() * 2.0,
        depth_inverted: 1,
        frame_time_seconds: 1.0 / 60.0,
        ..Default::default()
    }
}

impl Method for Rsf {
    fn record(&mut self, gpu: &mut Gpu, shape: &Shape, frame: &Frame) -> Result<()> {
        if let Some(options) = &self.stuaa {
            self.set_stuaa(options)?;
        }
        for texture in [
            &frame.inputs.color,
            &frame.inputs.depth,
            &frame.inputs.motion,
            &frame.inputs.reactive,
            frame.exposure,
        ] {
            gpu.read(texture);
        }
        gpu.write(frame.output);
        let jitters = [frame.jitter, frame.previous_jitter];
        let camera = camera(frame.scenario, frame.number, shape, jitters);
        let mask = if frame.scenario.mask() {
            frame.inputs.reactive.raw.as_raw()
        } else {
            std::ptr::null_mut()
        };
        let number = u64::from(frame.number) + 1;
        let pass = rsf_game_render_pass {
            struct_size: size_of::<rsf_game_render_pass>() as u32,
            session_id: 1,
            view_key: 1,
            history_key: 1,
            native_frame: number,
            source_frame_id: number,
            resource_generation: 1,
            flags: if frame.scenario.reset(frame.number) {
                RSF_GAME_RENDER_RESET
            } else {
                0
            },
            color_input: frame.inputs.color.raw.as_raw(),
            color_output: frame.output.raw.as_raw(),
            depth: frame.inputs.depth.raw.as_raw(),
            motion: frame.inputs.motion.raw.as_raw(),
            exposure: frame.exposure.raw.as_raw(),
            reactive_mask: mask,
            camera,
            camera_valid: 1,
            motion_to_uv: [1.0, 1.0],
            motion_camera_included: 1,
            ..Default::default()
        };
        let inputs = rsf_sr12_inputs {
            struct_size: size_of::<rsf_sr12_inputs>() as u32,
            flags: RSF_SR12_INPUT_NO_GENERATION,
            pre_exposure: frame.pre_exposure,
            view_space_to_meters: 1.0,
            ..Default::default()
        };
        match unsafe { rsf_sr12_evaluate_inputs(self.owner, gpu.list.as_raw(), &pass, 0, &inputs) }
        {
            0 => Ok(()),
            result => Err(format!("frame {} refused: {result}", frame.number)),
        }
    }
}

pub struct Taa {
    kernel: Kernel,
    history: [Texture; 2],
}

impl Taa {
    pub fn new(gpu: &Gpu, shape: &Shape) -> Result<Self> {
        let history = || gpu.texture(shape.output, DXGI_FORMAT_R16G16B16A16_FLOAT, 1);
        Ok(Self {
            kernel: gpu.kernel(include_str!("taa.hlsl"), "taa", &[])?,
            history: [history()?, history()?],
        })
    }
}

impl Method for Taa {
    fn record(&mut self, gpu: &mut Gpu, shape: &Shape, frame: &Frame) -> Result<()> {
        #[derive(Clone, Copy)]
        #[repr(C)]
        struct Constants {
            sizes: [[f32; 2]; 2],
            jitter: [f32; 2],
            reset: u32,
            unused: f32,
        }
        let constants = Constants {
            sizes: [shape.render, shape.output].map(|size| size.map(|v| v as f32)),
            jitter: frame.jitter,
            reset: u32::from(frame.scenario.reset(frame.number)),
            unused: 0.0,
        };
        let turn = frame.number as usize % 2;
        gpu.run(
            &self.kernel,
            &constants,
            &[
                Some(&frame.inputs.color),
                Some(&frame.inputs.depth),
                Some(&frame.inputs.motion),
                Some(&self.history[turn ^ 1]),
            ],
            &[frame.output, &self.history[turn]],
            None,
            shape.output,
        );
        Ok(())
    }
}

/// STAA at full size, for what STUAA is measured against (staa.hlsl).
pub struct Staa {
    stages: [Kernel; 2],
    /// Seven frames, their count and depth, twice.
    kept: [[Texture; 9]; 2],
}

impl Staa {
    pub fn new(gpu: &Gpu, shape: &Shape, reads: &str) -> Result<Self> {
        if shape.render != shape.output {
            return Err("STAA has no upscaling".into());
        }
        let stage = |stage: u32| {
            let defines = [("STAGE", stage.to_string()), ("CUBIC", reads.to_owned())];
            gpu.kernel(include_str!("staa.hlsl"), "staa", &defines)
        };
        let bank = || -> Result<[Texture; 9]> {
            let made: Vec<Texture> = (0..9)
                .map(|index| {
                    let format = match index {
                        0..7 => DXGI_FORMAT_R16G16B16A16_FLOAT,
                        7 => DXGI_FORMAT_R16_FLOAT,
                        _ => DXGI_FORMAT_R32_FLOAT,
                    };
                    gpu.texture(shape.output, format, 1)
                })
                .collect::<Result<_>>()?;
            made.try_into().map_err(|_| "nine textures".to_owned())
        };
        Ok(Self {
            stages: [stage(0)?, stage(1)?],
            kept: [bank()?, bank()?],
        })
    }
}

impl Method for Staa {
    fn record(&mut self, gpu: &mut Gpu, shape: &Shape, frame: &Frame) -> Result<()> {
        #[derive(Clone, Copy)]
        #[repr(C)]
        struct Constants {
            size: [f32; 2],
            jitter: [f32; 2],
            reset: u32,
            unused: [f32; 3],
        }
        let constants = Constants {
            size: shape.output.map(|v| v as f32),
            jitter: frame.jitter,
            reset: u32::from(frame.scenario.reset(frame.number)),
            unused: [0.0; 3],
        };
        let turn = frame.number as usize % 2;
        let (new, old) = (&self.kept[turn], &self.kept[turn ^ 1]);
        let mut reads = vec![
            Some(&frame.inputs.color),
            Some(&frame.inputs.depth),
            Some(&frame.inputs.motion),
            Some(&old[8]),
            Some(&old[7]),
        ];
        reads.extend(old[..7].iter().map(Some));
        let first: Vec<&Texture> = new[..4].iter().collect();
        gpu.run(
            &self.stages[0],
            &constants,
            &reads,
            &first,
            None,
            shape.output,
        );
        reads.extend(new[..4].iter().map(Some));
        let second = [&new[4], &new[5], &new[6], &new[7], &new[8], frame.output];
        gpu.run(
            &self.stages[1],
            &constants,
            &reads,
            &second,
            None,
            shape.output,
        );
        Ok(())
    }
}
