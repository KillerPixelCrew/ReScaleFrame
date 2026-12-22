// SPDX-License-Identifier: MIT
//! The runs: the same frames through each way of reconstructing them.
use crate::Options;
use crate::gpu::{Gpu, READ, Result, TO, Texture, WRITE};
use crate::picture::{self, Pixels, REGIONS};
use crate::scene::{self, CHECKED, CUT, Constants, FRAMES, STILL};
use rsf_game_sys::*;
// Links the Runtime this program carries.
use rsf_orchestrator as _;
use rsf_runtime_common as _;
use std::ffi::{CStr, CString, c_char, c_void};
use std::fmt::Write as _;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Mutex;
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const OK: i32 = 0;
/// Lists on their way at once, as an engine has them.
const SLOTS: u32 = 3;
/// Frames before this are not timed: networks load and pipelines are made.
const WARM: u32 = 16;
const CLEAN_RAYS: u32 = 192;
const PRE_EXPOSURE: f32 = 1.0;

static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "C" fn log(_: *mut c_void, text: *const c_char) {
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    // The upscaler's own periodic motion check is of no interest here.
    if !text.starts_with("Normalized motion samples") {
        SAID.lock().unwrap().push(text.into_owned());
    }
}

fn said() -> Vec<String> {
    std::mem::take(&mut SAID.lock().unwrap())
}

#[derive(Clone, Copy, PartialEq)]
enum Rays {
    /// The upscaler gets the picture as it is.
    None,
    /// DLSS ray reconstruction by the guides of rsf_sr12_inputs alone.
    Guides,
    /// By the ray reconstruction interface.
    Chosen(Choice),
}

#[derive(Clone, Copy, PartialEq)]
struct Choice {
    choice: u32,
    preset: u32,
    sample_jitter: bool,
    /// Taken from what the engine offers.
    without: u32,
    /// Another choice every few frames, and another model.
    switching: bool,
}

const fn by(choice: u32) -> Rays {
    Rays::Chosen(Choice {
        choice,
        preset: 0,
        sample_jitter: false,
        without: RSF_RR_INPUT_SPECULAR_MOTION,
        switching: false,
    })
}

struct Lane {
    name: &'static str,
    backend: u32,
    /// The rays have no noise: what a perfect denoiser would hand on.
    clean: bool,
    rays: Rays,
}

const fn lane(name: &'static str, backend: u32, clean: bool, rays: Rays) -> Lane {
    Lane {
        name,
        backend,
        clean,
        rays,
    }
}

const fn with(rays: Rays, preset: u32, sample_jitter: bool, without: u32, switching: bool) -> Rays {
    let Rays::Chosen(choice) = rays else {
        return rays;
    };
    Rays::Chosen(Choice {
        preset,
        sample_jitter,
        without,
        switching,
        ..choice
    })
}

const MOTION: u32 = RSF_RR_INPUT_SPECULAR_MOTION;
const DIFFUSE: u32 =
    RSF_RR_INPUT_DIFFUSE | RSF_RR_INPUT_DIFFUSE_DISTANCE | RSF_RR_INPUT_DIFFUSE_ALBEDO;

const LANES: [Lane; 25] = [
    lane("noise, DLSS", RSF_SR_DLSS, false, Rays::None),
    lane("no noise, DLSS", RSF_SR_DLSS, true, Rays::None),
    lane("noise, XeSS", RSF_SR_XESS, false, Rays::None),
    lane("no noise, XeSS", RSF_SR_XESS, true, Rays::None),
    lane("noise, FSR3", RSF_SR_FSR3, false, Rays::None),
    lane("no noise, FSR3", RSF_SR_FSR3, true, Rays::None),
    lane("noise, FSR4", RSF_SR_FSR4, false, Rays::None),
    lane("no noise, FSR4", RSF_SR_FSR4, true, Rays::None),
    lane("DLSS RR by guides", RSF_SR_DLSS, false, Rays::Guides),
    lane("DLSS RR by guides, again", RSF_SR_DLSS, false, Rays::Guides),
    lane("DLSS RR automatic", RSF_SR_DLSS, false, by(RSF_RR_AUTO)),
    lane(
        "DLSS RR with motion in mirrors",
        RSF_SR_DLSS,
        false,
        with(by(RSF_RR_DLSS), 0, false, 0, false),
    ),
    lane(
        "DLSS RR without distance",
        RSF_SR_DLSS,
        false,
        with(
            by(RSF_RR_DLSS),
            0,
            false,
            MOTION | RSF_RR_INPUT_SPECULAR_DISTANCE,
            false,
        ),
    ),
    lane(
        "DLSS RR model D",
        RSF_SR_DLSS,
        false,
        with(by(RSF_RR_DLSS), 4, false, MOTION, false),
    ),
    lane(
        "DLSS RR model E",
        RSF_SR_DLSS,
        false,
        with(by(RSF_RR_DLSS), 5, false, MOTION, false),
    ),
    lane(
        "DLSS RR model F",
        RSF_SR_DLSS,
        false,
        with(by(RSF_RR_DLSS), 6, false, MOTION, false),
    ),
    lane(
        "DLSS RR switching",
        RSF_SR_DLSS,
        false,
        with(by(RSF_RR_DLSS), 0, false, MOTION, true),
    ),
    lane("FSR RR, FSR4", RSF_SR_FSR4, false, by(RSF_RR_FSR)),
    lane("FSR RR, FSR3", RSF_SR_FSR3, false, by(RSF_RR_FSR)),
    lane("FSR RR, XeSS", RSF_SR_XESS, false, by(RSF_RR_FSR)),
    lane(
        "FSR RR, sample's jitter",
        RSF_SR_FSR3,
        false,
        with(by(RSF_RR_FSR), 0, true, MOTION, false),
    ),
    lane(
        "FSR RR, reflections alone",
        RSF_SR_FSR3,
        false,
        with(by(RSF_RR_FSR), 0, false, MOTION | DIFFUSE, false),
    ),
    lane(
        "FSR RR switching",
        RSF_SR_FSR3,
        false,
        with(by(RSF_RR_FSR), 0, false, MOTION, true),
    ),
    lane("automatic, FSR3", RSF_SR_FSR3, false, by(RSF_RR_AUTO)),
    lane(
        "automatic without normals",
        RSF_SR_AUTO,
        false,
        with(
            by(RSF_RR_AUTO),
            0,
            false,
            MOTION | RSF_RR_INPUT_NORMALS,
            false,
        ),
    ),
];

struct Pipelines {
    trace: ID3D12PipelineState,
    reference: ID3D12PipelineState,
    compose: ID3D12PipelineState,
}

/// What the tracing of one frame writes.
struct Traced {
    colour: Texture,
    diffuse: Texture,
    specular: Texture,
    depth: Texture,
    motion: Texture,
    normals: Texture,
    diffuse_albedo: Texture,
    specular_albedo: Texture,
    specular_distance: Texture,
    specular_motion: Texture,
    glass: Texture,
    emission: Texture,
}

impl Traced {
    fn create(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let four = DXGI_FORMAT_R16G16B16A16_FLOAT;
        Ok(Self {
            colour: gpu.texture(size, four)?,
            diffuse: gpu.texture(size, four)?,
            specular: gpu.texture(size, four)?,
            depth: gpu.texture(size, DXGI_FORMAT_R32_FLOAT)?,
            motion: gpu.texture(size, DXGI_FORMAT_R16G16_FLOAT)?,
            normals: gpu.texture(size, four)?,
            diffuse_albedo: gpu.texture(size, four)?,
            specular_albedo: gpu.texture(size, four)?,
            specular_distance: gpu.texture(size, DXGI_FORMAT_R16_FLOAT)?,
            specular_motion: gpu.texture(size, DXGI_FORMAT_R16G16_FLOAT)?,
            glass: gpu.texture(size, DXGI_FORMAT_R8_UNORM)?,
            emission: gpu.texture(size, four)?,
        })
    }

    fn all(&mut self) -> [&mut Texture; 12] {
        [
            &mut self.colour,
            &mut self.diffuse,
            &mut self.specular,
            &mut self.depth,
            &mut self.motion,
            &mut self.normals,
            &mut self.diffuse_albedo,
            &mut self.specular_albedo,
            &mut self.specular_distance,
            &mut self.specular_motion,
            &mut self.glass,
            &mut self.emission,
        ]
    }
}

struct Rig {
    gpu: Gpu,
    options: Options,
    render: [u32; 2],
    output: [u32; 2],
    pipelines: Pipelines,
    traced: Traced,
    denoised: [Texture; 2],
    composed: Texture,
    shown: Texture,
    /// By CHECKED.
    clean: Vec<Pixels>,
    registration: *mut c_void,
    texts: Texts,
    report: String,
}

/// The strings the Runtime borrows.
struct Texts {
    nvidia: CString,
    interposer: CString,
    fidelityfx: CString,
    xess: CString,
    logs: CString,
}

fn c(path: &Path) -> CString {
    CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default()
}

/// What a run gave.
#[derive(Default)]
struct Outcome {
    skipped: Option<String>,
    errors: Vec<(u32, picture::Error)>,
    flicker: f64,
    denoise_ms: f64,
    upscale_ms: f64,
    prints: Vec<u64>,
    provider: u32,
    reason: u32,
    text: String,
    problems: Vec<String>,
}

/// The time a frame takes with the card to itself: a tenth of the frames are quicker. The middle one
/// is longer wherever another program draws, or the card lowers its clock between two lists.
fn undisturbed(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 10).copied().unwrap_or(f64::NAN)
}

impl Rig {
    fn create(gpu: Gpu, options: Options) -> Result<Self> {
        let render = options.render;
        let output = render.map(|length| length * 2);
        let source = include_bytes!("scene.hlsl");
        let four = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let texts = Texts {
            nvidia: c(&options.nvidia),
            interposer: c(&options.nvidia.join("sl.interposer.dll")),
            fidelityfx: c(&options.fidelityfx),
            xess: c(&options.xess),
            logs: c(&options.out),
        };
        let mut rig = Self {
            pipelines: Pipelines {
                trace: gpu.pipeline(source, c"TraceMain")?,
                reference: gpu.pipeline(source, c"ReferenceMain")?,
                compose: gpu.pipeline(source, c"ComposeMain")?,
            },
            traced: Traced::create(&gpu, render)?,
            denoised: [gpu.texture(render, four)?, gpu.texture(render, four)?],
            composed: gpu.texture(render, four)?,
            shown: gpu.texture(output, four)?,
            clean: Vec::new(),
            registration: null_mut(),
            texts,
            report: String::new(),
            render,
            output,
            gpu,
            options,
        };
        rig.register();
        Ok(rig)
    }

    fn say(&mut self, text: &str) {
        println!("{text}");
        self.report.push_str(text);
        self.report.push('\n');
    }

    fn dlss(&self) -> rsf_dlss_setup {
        rsf_dlss_setup {
            struct_size: size_of::<rsf_dlss_setup>() as u32,
            abi_version: RSF_DLSS_ABI_VERSION,
            interposer_path_utf8: self.texts.interposer.as_ptr(),
            plugin_directory_utf8: self.texts.nvidia.as_ptr(),
            log_directory_utf8: self.texts.logs.as_ptr(),
            engine_version_utf8: c"1.0".as_ptr(),
            project_id_utf8: c"a3ed1f08-3542-4698-b85c-e1a9908e861a".as_ptr(),
            require_signature: 1,
            log: Some(log),
            ..Default::default()
        }
    }

    fn register(&mut self) {
        let setup = self.dlss();
        let device = self.gpu.device.as_raw();
        let to = &mut self.registration;
        let result = if self.options.streamline {
            unsafe { rsf_sr12_dlss_register(device, &setup, null_mut(), to) }
        } else {
            unsafe { rsf_sr12_dlss_register_ngx(device, &setup, to) }
        };
        self.say(&format!("DLSS registration: {result}"));
    }

    /// The clean pictures, by many samples over the whole pixel of the output.
    fn references(&mut self) -> Result<()> {
        let mut sum = self
            .gpu
            .texture(self.output, DXGI_FORMAT_R32G32B32A32_FLOAT)?;
        let (each, passes) = if self.options.quick { (8, 8) } else { (16, 48) };
        for (frame, _) in CHECKED {
            for pass in 0..passes {
                let mut constants = scene::constants(frame, self.output);
                constants.samples = each;
                constants.first = pass * each;
                constants.seed = 0x5eed_0000 + frame;
                let buffer = self.gpu.constants(constants.bytes())?;
                self.gpu.state(&mut sum, WRITE);
                let mut writes = [None; 12];
                writes[0] = Some(&sum);
                self.gpu.dispatch(
                    &self.pipelines.reference,
                    &buffer,
                    [None; 2],
                    writes,
                    self.output,
                );
                self.gpu.run()?;
            }
            let mut pixels = self.gpu.read(&mut sum)?;
            for pixel in &mut pixels {
                for value in &mut pixel[..3] {
                    *value /= (each * passes) as f32;
                }
            }
            self.clean.push(pixels);
        }
        Ok(())
    }

    /// Traces a frame and leaves it readable.
    fn trace(
        &mut self,
        constants: &Constants,
    ) -> Result<windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
        let buffer = self.gpu.constants(constants.bytes())?;
        for texture in self.traced.all() {
            self.gpu.state(texture, WRITE);
        }
        let t = &self.traced;
        let writes = [
            Some(&t.colour),
            Some(&t.diffuse),
            Some(&t.specular),
            Some(&t.depth),
            Some(&t.motion),
            Some(&t.normals),
            Some(&t.diffuse_albedo),
            Some(&t.specular_albedo),
            Some(&t.specular_distance),
            Some(&t.specular_motion),
            Some(&t.glass),
            Some(&t.emission),
        ];
        self.gpu.dispatch(
            &self.pipelines.trace,
            &buffer,
            [None; 2],
            writes,
            self.render,
        );
        for texture in self.traced.all() {
            self.gpu.state(texture, READ);
        }
        Ok(buffer)
    }

    /// The scene from the denoised signals; a signal that is not denoised is taken as traced.
    fn compose(
        &mut self,
        signals: u32,
        constants: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    ) {
        let Self {
            gpu,
            traced,
            denoised,
            composed,
            pipelines,
            render,
            ..
        } = self;
        let [diffuse, specular] = denoised;
        gpu.state(diffuse, READ);
        gpu.state(specular, READ);
        for texture in [
            &mut traced.diffuse_albedo,
            &mut traced.specular_albedo,
            &mut traced.emission,
        ] {
            gpu.state(texture, WRITE);
        }
        gpu.state(composed, WRITE);
        let from = |bit: u32, clean: &'_ Texture, noisy: &'_ Texture| {
            if signals & bit != 0 {
                std::ptr::from_ref(clean)
            } else {
                std::ptr::from_ref(noisy)
            }
        };
        let reads = [
            Some(unsafe { &*from(RSF_RR_INPUT_DIFFUSE, diffuse, &traced.diffuse) }),
            Some(unsafe { &*from(RSF_RR_INPUT_SPECULAR, specular, &traced.specular) }),
        ];
        let mut writes = [None; 12];
        writes[0] = Some(&*composed);
        writes[6] = Some(&traced.diffuse_albedo);
        writes[7] = Some(&traced.specular_albedo);
        writes[11] = Some(&traced.emission);
        gpu.dispatch(&pipelines.compose, constants, reads, writes, *render);
        gpu.state(composed, READ);
        for texture in [
            &mut traced.diffuse_albedo,
            &mut traced.specular_albedo,
            &mut traced.emission,
        ] {
            gpu.state(texture, READ);
        }
        gpu.state(diffuse, WRITE);
        gpu.state(specular, WRITE);
    }

    fn upscaler(&self, backend: u32, render: [u32; 2]) -> (i32, *mut rsf_sr12) {
        let mut context = null_mut();
        let setup = rsf_sr12_setup {
            struct_size: size_of::<rsf_sr12_setup>() as u32,
            abi_version: 2,
            device: self.gpu.device.as_raw(),
            backend,
            quality: 3,
            output_width: render[0] * 2,
            output_height: render[1] * 2,
            render_width: render[0],
            render_height: render[1],
            inverted_depth: 1,
            engine_input_extents: 1,
            fsr2_directory_utf8: self.texts.fidelityfx.as_ptr(),
            fsr3_directory_utf8: self.texts.fidelityfx.as_ptr(),
            fsr4_directory_utf8: self.texts.fidelityfx.as_ptr(),
            xess_directory_utf8: self.texts.xess.as_ptr(),
            dlss: self.dlss(),
            dlss_registration: self.registration,
            log: Some(log),
            ..Default::default()
        };
        let result = unsafe { rsf_sr12_create(&setup, &mut context) };
        (result, context)
    }

    fn rays(&self, choice: Choice) -> (i32, *mut rsf_rr12) {
        let mut context = null_mut();
        let defaults = options_of(choice);
        let setup = rsf_rr12_setup {
            struct_size: size_of::<rsf_rr12_setup>() as u32,
            abi_version: RSF_RR12_ABI_VERSION,
            device: self.gpu.device.as_raw(),
            max_render_width: self.render[0],
            max_render_height: self.render[1],
            dlss_registration: self.registration,
            fidelityfx_directory_utf8: self.texts.fidelityfx.as_ptr(),
            defaults: &defaults,
            validate: u32::from(self.options.validate),
            log: Some(log),
            ..Default::default()
        };
        let result = unsafe { rsf_rr12_create(&setup, &mut context) };
        (result, context)
    }

    fn frame(&self, frame: u32, camera: *const rsf_camera_frame, lacks: u32) -> rsf_rr12_frame {
        let t = &self.traced;
        let unless = |bit: u32, texture: &Texture| {
            if lacks & bit != 0 {
                null_mut()
            } else {
                texture.raw()
            }
        };
        rsf_rr12_frame {
            struct_size: size_of::<rsf_rr12_frame>() as u32,
            flags: RSF_RR12_DIFFUSE_DISTANCE_IN_ALPHA
                | if frame == 0 || frame == CUT {
                    RSF_RR12_RESET
                } else {
                    0
                },
            frame: u64::from(frame) + 1,
            camera,
            depth: t.depth.raw(),
            motion: t.motion.raw(),
            motion_to_uv: [1.0; 2],
            motion_camera_included: 1,
            normals: unless(RSF_RR_INPUT_NORMALS, &t.normals),
            diffuse_albedo: t.diffuse_albedo.raw(),
            specular_albedo: t.specular_albedo.raw(),
            diffuse: t.diffuse.raw(),
            specular: t.specular.raw(),
            specular_distance: unless(RSF_RR_INPUT_SPECULAR_DISTANCE, &t.specular_distance),
            specular_motion: unless(RSF_RR_INPUT_SPECULAR_MOTION, &t.specular_motion),
            transparency: t.glass.raw(),
            diffuse_output: self.denoised[0].raw(),
            specular_output: self.denoised[1].raw(),
            pre_exposure: PRE_EXPOSURE,
            view_space_to_meters: 1.0,
            ..Default::default()
        }
    }

    /// One run over all frames.
    fn run(&mut self, lane: &Lane) -> Result<Outcome> {
        let mut outcome = Outcome::default();
        said();
        let mut rays = null_mut();
        if let Rays::Chosen(choice) = lane.rays {
            let (result, context) = self.rays(choice);
            if result != OK {
                return Err(format!("rsf_rr12_create: {result}").into());
            }
            rays = context;
            if choice.choice > RSF_RR_AUTO {
                let mut provider = rsf_rr12_provider {
                    struct_size: size_of::<rsf_rr12_provider>() as u32,
                    ..Default::default()
                };
                unsafe { rsf_rr12_get_provider(context, choice.choice, &mut provider) };
                if provider.reason != RSF_RR_REASON_NONE {
                    let text = unsafe { CStr::from_ptr(provider.text_utf8) };
                    outcome.skipped = Some(text.to_string_lossy().into_owned());
                }
            }
        }
        // Automatic as the upscaler: what the card has, as a host resolves it.
        let backend = if lane.backend == RSF_SR_AUTO {
            unsafe { rsf_gpu_default_sr_backend(self.gpu.vendor, u32::from(self.options.warp)) }
        } else {
            lane.backend
        };
        let mut upscaler = null_mut();
        if backend == RSF_SR_NONE {
            outcome.skipped = Some("this card has no upscaler that automatic would take".into());
        }
        if outcome.skipped.is_none() {
            let (result, context) = self.upscaler(backend, self.render);
            upscaler = context;
            if result != OK {
                outcome.skipped = Some(format!("the upscaler did not start: {result}"));
            }
        }
        if outcome.skipped.is_none() {
            self.frames(lane, backend, rays, upscaler, &mut outcome)?;
        }
        unsafe {
            rsf_sr12_destroy(upscaler);
            rsf_rr12_destroy(rays);
        }
        for complaint in self.gpu.complaints() {
            outcome.problems.push(format!("Direct3D: {complaint}"));
        }
        for line in said() {
            let _ = writeln!(self.report, "    {line}");
        }
        Ok(outcome)
    }

    fn frames(
        &mut self,
        lane: &Lane,
        backend: u32,
        rays: *mut rsf_rr12,
        upscaler: *mut rsf_sr12,
        outcome: &mut Outcome,
    ) -> Result<()> {
        let mut still = Vec::new();
        let (mut denoise, mut upscale) = (Vec::new(), Vec::new());
        for number in 0..FRAMES {
            let slot = number % SLOTS;
            let camera = scene::camera(number, self.render, self.output);
            // The decision comes first: it says which rays to trace for.
            let mut decision = rsf_rr12_decision {
                struct_size: size_of::<rsf_rr12_decision>() as u32,
                sr_backend: backend,
                ..Default::default()
            };
            let mut lacks = RSF_RR_INPUT_SPECULAR_MOTION;
            if let Rays::Chosen(choice) = lane.rays {
                lacks = choice.without;
                if choice.switching && number % 11 == 10 {
                    let next = [RSF_RR_OFF, choice.choice, choice.choice][number as usize / 11 % 3];
                    let preset = [0, 5, 6][number as usize / 11 % 3];
                    let options = options_of(Choice {
                        choice: next,
                        preset,
                        ..choice
                    });
                    unsafe { rsf_rr12_set_options(rays, &options) };
                }
                let everything = (1 << 14) - 1;
                let request = rsf_rr12_request {
                    struct_size: size_of::<rsf_rr12_request>() as u32,
                    sr_backend: lane.backend,
                    frame: u64::from(number) + 1,
                    inputs: everything & !lacks,
                    render_width: self.render[0],
                    render_height: self.render[1],
                };
                let result = unsafe { rsf_rr12_begin_frame(rays, &request, &mut decision) };
                if result != OK {
                    outcome
                        .problems
                        .push(format!("frame {number}: begin {result}"));
                }
                outcome.provider = decision.provider;
                outcome.reason = decision.reason;
                let text = unsafe { CStr::from_ptr(decision.text_utf8) };
                outcome.text = text.to_string_lossy().into_owned();
            }
            // Where the interface has nobody for the noise, the game's own denoiser runs. This room
            // has none, so rays without noise stand for it in a run that switches.
            let game = matches!(lane.rays, Rays::Chosen(choice) if choice.switching)
                && decision.raw_signals == 0;
            let mut constants = scene::constants(number, self.render);
            constants.bright = self.options.bright;
            constants.samples = if lane.clean || game { CLEAN_RAYS } else { 1 };
            let buffer = self.trace(&constants)?;
            let frame = self.frame(number, &camera, lacks);
            let list = self.gpu.list.as_raw();
            let mut colour = self.traced.colour.raw();
            self.gpu.stamp(0);
            if decision.denoise != 0 {
                let result = unsafe { rsf_rr12_denoise(rays, list, &frame, slot) };
                self.gpu.stamp(1);
                if result == OK {
                    self.compose(decision.raw_signals, &buffer);
                    colour = self.composed.raw();
                } else {
                    outcome
                        .problems
                        .push(format!("frame {number}: denoise {result}"));
                }
            } else {
                self.gpu.stamp(1);
            }
            self.gpu.state(&mut self.shown, TO);
            let guides = rsf_sr12_rr_guides {
                struct_size: size_of::<rsf_sr12_rr_guides>() as u32,
                diffuse_albedo: frame.diffuse_albedo,
                specular_albedo: frame.specular_albedo,
                normals: frame.normals,
                specular_hit_distance: frame.specular_distance,
                ..Default::default()
            };
            let mut inputs = inputs();
            match lane.rays {
                Rays::None => {}
                Rays::Guides => inputs.rr_guides = &guides,
                Rays::Chosen(_) => {
                    inputs.ray_reconstruction = rays;
                    inputs.rr_frame = &frame;
                }
            }
            let pass = self.pass(number, &frame, camera, colour);
            self.gpu.stamp(2);
            let result = unsafe { rsf_sr12_evaluate_inputs(upscaler, list, &pass, slot, &inputs) };
            self.gpu.stamp(3);
            self.gpu.resolve_times();
            if result != OK {
                outcome
                    .problems
                    .push(format!("frame {number}: upscaling {result}"));
            }
            let joint = decision.kind == RSF_RR_KIND_JOINT || lane.rays == Rays::Guides;
            let was = unsafe { rsf_sr12_ray_reconstructed(upscaler) } != 0;
            if result == OK && was != joint {
                outcome.problems.push(format!(
                    "frame {number}: ray reconstruction {was}, not {joint}"
                ));
            }
            self.gpu.run()?;
            let [first, second] = self.gpu.times()?;
            if number >= WARM {
                denoise.push(first);
                upscale.push(second);
            }
            let checked = CHECKED.iter().position(|(frame, _)| *frame == number);
            if checked.is_some() || number >= STILL + 8 {
                let mut picture = self.gpu.read(&mut self.shown)?;
                for value in picture.iter_mut().flat_map(|pixel| &mut pixel[..3]) {
                    *value /= self.options.bright;
                }
                if let Some(at) = checked {
                    outcome
                        .errors
                        .push((number, picture::error(&picture, &self.clean[at])));
                    outcome.prints.push(picture::fingerprint(&picture));
                    if !self.options.quick {
                        self.keep(lane.name, number, &picture)?;
                    }
                }
                if number >= STILL + 8 {
                    still.push(picture);
                }
            }
        }
        outcome.flicker = picture::flicker(&still);
        outcome.denoise_ms = undisturbed(denoise);
        outcome.upscale_ms = undisturbed(upscale);
        Ok(())
    }

    /// The window changes its size twice while the provider runs: other upscalers, one ray
    /// reconstruction context. Gives what went wrong.
    fn resized(&mut self, choice: u32, backend: u32) -> Result<Vec<String>> {
        let Rays::Chosen(plain) = by(choice) else {
            return Ok(Vec::new());
        };
        let mut problems = Vec::new();
        let (result, rays) = self.rays(plain);
        if result != OK {
            return Err(format!("rsf_rr12_create: {result}").into());
        }
        let whole = self.render;
        let small = whole.map(|length| (length * 3 / 4) & !7);
        let mut number = 0;
        for render in [whole, small, whole] {
            let (result, upscaler) = self.upscaler(backend, render);
            if result != OK {
                problems.push(format!("{render:?}: the upscaler did not start: {result}"));
                break;
            }
            for _ in 0..6 {
                let camera = scene::camera(number, render, render.map(|length| length * 2));
                let mut decision = rsf_rr12_decision {
                    struct_size: size_of::<rsf_rr12_decision>() as u32,
                    ..Default::default()
                };
                let request = rsf_rr12_request {
                    struct_size: size_of::<rsf_rr12_request>() as u32,
                    sr_backend: backend,
                    frame: u64::from(number) + 1,
                    inputs: ((1 << 14) - 1) & !plain.without,
                    render_width: render[0],
                    render_height: render[1],
                };
                let begun = unsafe { rsf_rr12_begin_frame(rays, &request, &mut decision) };
                let constants = scene::constants(number, render);
                self.render = render;
                let buffer = self.trace(&constants)?;
                let frame = self.frame(number, &camera, plain.without);
                let list = self.gpu.list.as_raw();
                let mut colour = self.traced.colour.raw();
                let mut denoised = OK;
                if decision.denoise != 0 {
                    denoised = unsafe { rsf_rr12_denoise(rays, list, &frame, number % SLOTS) };
                    self.compose(decision.raw_signals, &buffer);
                    colour = self.composed.raw();
                }
                self.render = whole;
                self.gpu.state(&mut self.shown, TO);
                let pass = self.pass(number, &frame, camera, colour);
                let mut inputs = inputs();
                inputs.ray_reconstruction = rays;
                inputs.rr_frame = &frame;
                let slot = number % SLOTS;
                let upscaled =
                    unsafe { rsf_sr12_evaluate_inputs(upscaler, list, &pass, slot, &inputs) };
                self.gpu.run()?;
                let results = [begun, denoised, upscaled];
                if results != [OK; 3] || decision.provider != choice {
                    problems.push(format!(
                        "{render:?} frame {number}: provider {}, results {results:?}",
                        decision.provider
                    ));
                }
                number += 1;
            }
            // The list has run, so the old size can go.
            unsafe { rsf_sr12_destroy(upscaler) };
        }
        unsafe { rsf_rr12_destroy(rays) };
        problems.extend(self.gpu.complaints());
        for line in said() {
            let _ = writeln!(self.report, "    {line}");
        }
        Ok(problems)
    }

    fn pass(
        &self,
        number: u32,
        frame: &rsf_rr12_frame,
        camera: rsf_camera_frame,
        colour: *mut c_void,
    ) -> rsf_game_render_pass {
        let cut = number == 0 || number == CUT;
        rsf_game_render_pass {
            struct_size: size_of::<rsf_game_render_pass>() as u32,
            role: RSF_GAME_RENDER_SR,
            session_id: 1,
            view_key: 1,
            native_frame: frame.frame,
            source_frame_id: frame.frame,
            resource_generation: 1,
            flags: if cut { RSF_GAME_RENDER_RESET } else { 0 },
            color_input: colour,
            color_output: self.shown.raw(),
            depth: frame.depth,
            motion: frame.motion,
            camera,
            camera_valid: 1,
            history_key: 1,
            motion_to_uv: [1.0; 2],
            motion_camera_included: 1,
            screen: RSF_SCREEN_GAMEPLAY,
            ..Default::default()
        }
    }

    fn keep(&self, name: &str, frame: u32, pixels: &Pixels) -> Result<()> {
        if ![40, 72, FRAMES - 1].contains(&frame) {
            return Ok(());
        }
        let name: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let shrink = if self.output[0] > 2000 { 2 } else { 1 };
        let (size, bytes) = picture::bytes(pixels, self.output, shrink);
        let path = self.options.out.join(format!("{frame:03}-{name}.png"));
        Ok(picture::write_png(&path, size, &bytes)?)
    }
}

fn inputs() -> rsf_sr12_inputs {
    rsf_sr12_inputs {
        struct_size: size_of::<rsf_sr12_inputs>() as u32,
        flags: RSF_SR12_INPUT_NO_GENERATION,
        pre_exposure: PRE_EXPOSURE,
        view_space_to_meters: 1.0,
        ..Default::default()
    }
}

fn options_of(choice: Choice) -> rsf_rr12_options {
    rsf_rr12_options {
        struct_size: size_of::<rsf_rr12_options>() as u32,
        choice: choice.choice,
        dlss_preset: choice.preset,
        fsr: [-1.0; RSF_RR_FSR_VALUES as usize],
        fsr_jitter_as_in_sample: u32::from(choice.sample_jitter),
    }
}

/// Runs everything and writes the report. False: something did not work as it says it does.
pub fn all(gpu: Gpu, options: Options) -> Result<bool> {
    let only = options.only.clone();
    let mut rig = Rig::create(gpu, options)?;
    let (card, driver) = (rig.gpu.card.clone(), rig.gpu.driver.clone());
    rig.say(&format!(
        "rr-check {}\ncard: {card} (vendor {:#06x})\ndriver: {driver}\nrender {}x{}, output {}x{}, {FRAMES} frames",
        env!("CARGO_PKG_VERSION"),
        rig.gpu.vendor,
        rig.render[0],
        rig.render[1],
        rig.output[0],
        rig.output[1],
    ));
    for line in said() {
        rig.say(&format!("  {line}"));
    }
    rig.references()?;
    if !rig.options.quick {
        for (at, (frame, _)) in CHECKED.into_iter().enumerate() {
            rig.keep("clean", frame, &rig.clean[at])?;
        }
    }
    let mut sound = true;
    let mut outcomes = Vec::new();
    for lane in LANES.iter().filter(|lane| lane.name.contains(&only)) {
        rig.say(&format!("\n== {}", lane.name));
        let outcome = rig.run(lane)?;
        if let Some(why) = &outcome.skipped {
            rig.say(&format!("  not run: {why}"));
            continue;
        }
        if !outcome.text.is_empty() {
            rig.say(&format!(
                "  provider {}, reason {}: {}",
                outcome.provider, outcome.reason, outcome.text
            ));
        }
        rig.say(&format!(
            "  denoise {:.2} ms, upscale {:.2} ms, flicker {:.2}/255",
            outcome.denoise_ms, outcome.upscale_ms, outcome.flicker
        ));
        let mut head = format!(
            "  {:<26}{:>7}{:>8}",
            "PSNR in dB of what is seen", "all", "light"
        );
        for region in REGIONS {
            let _ = write!(head, "{region:>10}");
        }
        rig.say(&head);
        for (frame, error) in &outcome.errors {
            let what = CHECKED
                .iter()
                .find(|(at, _)| at == frame)
                .map_or("", |it| it.1);
            let mut line = format!(
                "  {frame:>3} {what:<22}{:>7.2}{:>+7.1}%",
                error.all,
                error.bias * 100.0
            );
            for value in error.regions {
                let _ = if value.is_nan() {
                    write!(line, "{:>10}", "-")
                } else {
                    write!(line, "{value:>10.2}")
                };
            }
            if error.broken != 0 {
                sound = false;
                let _ = write!(line, "  {} values are not finite", error.broken);
            }
            rig.say(&line);
        }
        for problem in outcome.problems.iter().take(12) {
            sound = false;
            rig.say(&format!("  PROBLEM: {problem}"));
        }
        outcomes.push((lane.name, outcome));
    }
    for (name, choice, backend) in [
        ("DLSS RR", RSF_RR_DLSS, RSF_SR_DLSS),
        ("FSR RR, FSR3", RSF_RR_FSR, RSF_SR_FSR3),
    ] {
        // Where the provider ran at all.
        if !outcomes.iter().any(|(_, it)| it.provider == choice) {
            continue;
        }
        let problems = rig.resized(choice, backend)?;
        let done = if problems.is_empty() {
            "sound"
        } else {
            "PROBLEMS"
        };
        rig.say(&format!(
            "\n{name}, another size twice while running: {done}"
        ));
        for problem in problems.iter().take(12) {
            sound = false;
            rig.say(&format!("  PROBLEM: {problem}"));
        }
    }
    let of = |name: &str| {
        outcomes
            .iter()
            .find(|(at, it)| *at == name && it.problems.is_empty())
            .map(|it| &it.1.prints)
    };
    if let (Some(old), Some(again), Some(new)) = (
        of("DLSS RR by guides"),
        of("DLSS RR by guides, again"),
        of("DLSS RR automatic"),
    ) {
        let (repeats, same) = (old == again, old == new);
        sound &= same || !repeats;
        rig.say(&format!(
            "\nDLSS RR by guides gives the same bits twice: {repeats}; by the interface: {same}"
        ));
    }
    let result = match (sound, outcomes.is_empty()) {
        (true, true) => "nothing could run here, see above",
        (true, false) => "sound",
        (false, _) => "PROBLEMS, see above",
    };
    rig.say(&format!("\nresult: {result}"));
    unsafe { rsf_sr12_dlss_release(rig.registration) };
    // The report goes to somebody else: a folder's name can be a person's.
    let mut report = std::mem::take(&mut rig.report);
    for (folder, name) in [
        (&rig.options.nvidia, "<nvidia>"),
        (&rig.options.fidelityfx, "<fidelityfx>"),
        (&rig.options.xess, "<xess>"),
        (&rig.options.out, "<out>"),
    ] {
        report = report.replace(&*folder.to_string_lossy(), name);
    }
    std::fs::write(rig.options.out.join("report.txt"), report)?;
    println!("written to {}", rig.options.out.display());
    Ok(sound)
}
