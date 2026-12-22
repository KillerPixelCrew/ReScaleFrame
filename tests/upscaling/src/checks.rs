// SPDX-License-Identifier: MIT
//! What STUAA promises, on the software adapter, so without a GPU: no kept frame outlives its turn,
//! a picture that stands still does not flicker, and broken input does not spread.
use crate::gpu::{Gpu, Texture};
use crate::half;
use crate::methods::{Folders, Frame, Method, Rsf, Shape};
use crate::scene::{Inputs, Scenario};
use rsf_game_sys::sampling::{halton_f32, vendor_sampling};
use rsf_orchestrator::sys::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const OUTPUT: [u32; 2] = [96, 64];

pub struct Bench {
    gpu: Gpu,
    pub shape: Shape,
    inputs: Inputs,
    exposure: Texture,
    output: Texture,
    pub method: Rsf,
    number: u32,
    phases: u32,
    pre_exposure: f32,
}

pub fn to_half(value: f32) -> u16 {
    if value.is_nan() {
        return 0x7e00;
    }
    // Halves are in order as their bits are.
    let (mut low, mut high) = (0u16, 0x7bffu16);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if half(middle) <= value {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

impl Bench {
    pub fn new(scale: f32, software: bool) -> Self {
        let mut gpu = Gpu::new(false, software).unwrap();
        let shape = Shape {
            render: OUTPUT.map(|v| (v as f32 / scale) as u32),
            output: OUTPUT,
        };
        let inputs = Inputs::new(&gpu, shape.render).unwrap();
        let exposure = gpu.texture([1, 1], DXGI_FORMAT_R32_FLOAT, 1).unwrap();
        gpu.fill(&exposure, 0, &1f32.to_le_bytes()).unwrap();
        let output = gpu
            .texture(OUTPUT, DXGI_FORMAT_R16G16B16A16_FLOAT, 1)
            .unwrap();
        let method = Rsf::new(&gpu, RSF_SR_STUAA, &shape, &Folders::default()).unwrap();
        let phases = vendor_sampling(RSF_SR_STUAA, shape.render[0], OUTPUT[0]).phases;
        Self {
            gpu,
            shape,
            inputs,
            exposure,
            output,
            method,
            number: 0,
            phases,
            pre_exposure: 1.0,
        }
    }

    pub fn jitter(&self, number: u32) -> [f32; 2] {
        [2, 3].map(|base| halton_f32(number % self.phases + 1, base) - 0.5)
    }

    /// Colour, depth and motion of a scene that says for a place (in output pixels, without
    /// jitter) its brightness, its depth and how far it moves to the right a frame.
    pub fn inputs_of(
        &self,
        jitter: [f32; 2],
        scene: impl Fn(f32, f32) -> (f32, f32, f32),
    ) -> [Vec<u8>; 3] {
        let [width, height] = self.shape.render;
        let scale = [0, 1].map(|i| OUTPUT[i] as f32 / self.shape.render[i] as f32);
        let mut made = [const { Vec::new() }; 3];
        for y in 0..height {
            for x in 0..width {
                let at = [x as f32 + 0.5 - jitter[0], y as f32 + 0.5 - jitter[1]];
                let (color, depth, moved) = scene(at[0] * scale[0], at[1] * scale[1]);
                let value = to_half(color);
                for channel in [value, value, value, 0x3c00] {
                    made[0].extend(channel.to_le_bytes());
                }
                made[1].extend(depth.to_le_bytes());
                for part in [to_half(moved / OUTPUT[0] as f32), 0] {
                    made[2].extend(part.to_le_bytes());
                }
            }
        }
        made
    }

    /// Records one frame of these inputs; the red channel of what is shown.
    pub fn record(&mut self, [color, depth, motion]: [&[u8]; 3], jitter: [f32; 2]) -> Vec<f32> {
        let inputs = &self.inputs;
        for (texture, bytes) in [
            (&inputs.color, color),
            (&inputs.depth, depth),
            (&inputs.motion, motion),
        ] {
            self.gpu.fill(texture, 0, bytes).unwrap();
        }
        let frame = Frame {
            scenario: Scenario::Still,
            number: self.number,
            jitter,
            previous_jitter: jitter,
            inputs: &self.inputs,
            exposure: &self.exposure,
            output: &self.output,
            pre_exposure: self.pre_exposure,
        };
        self.method
            .record(&mut self.gpu, &self.shape, &frame)
            .unwrap();
        self.gpu.submit().unwrap();
        self.number += 1;
        self.gpu
            .download(&self.output, 8)
            .unwrap()
            .chunks_exact(8)
            .map(|texel| half(u16::from_le_bytes([texel[0], texel[1]])))
            .collect()
    }

    /// One frame of a flat scene at rest whose colour at a place is `color`.
    fn frame(&mut self, pre_exposure: f32, color: impl Fn(f32, f32) -> f32) -> Vec<f32> {
        self.pre_exposure = pre_exposure;
        let jitter = self.jitter(self.number);
        let made = self.inputs_of(jitter, |x, y| (color(x, y) * pre_exposure, 0.01, 0.0));
        self.record([&made[0], &made[1], &made[2]], jitter)
    }
}

pub fn options(frames: u32) -> rsf_stuaa_options {
    rsf_stuaa_options {
        struct_size: size_of::<rsf_stuaa_options>() as u32,
        abi_version: RSF_STUAA_ABI_VERSION,
        frames,
        wide_color: 1,
        debug: 0,
    }
}

fn farthest(shown: &[f32], value: f32) -> f32 {
    shown.iter().map(|v| (v - value).abs()).fold(0.0, f32::max)
}

/// The options are the process's, so the tests take turns.
pub static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn stuaa_keeps_its_promises() {
    let _turn = TURN.lock();
    for scale in [1.0, 1.5, 3.0] {
        println!("scale {scale}");
        // One context a scale: the software adapter takes long over each new pipeline. The checks
        // follow on each other, which holds because nothing outlives the kept frames.
        let mut bench = Bench::new(scale, true);
        a_flat_picture_stays(&mut bench);
        nothing_outlives_the_kept_frames(&mut bench);
        a_still_picture_does_not_flicker(&mut bench);
        what_is_no_number_does_not_spread(&mut bench);
    }
}

fn a_flat_picture_stays(bench: &mut Bench) {
    bench.method.stuaa = Some(options(0));
    // Pre-exposure that changes from frame to frame leaves the scene as it is.
    for pre_exposure in [1.0, 1.0, 0.5, 2.0, 1.7, 0.3] {
        let shown = bench.frame(pre_exposure, |_, _| 0.5);
        let error = farthest(&shown, 0.5 * pre_exposure) / pre_exposure;
        assert!(error < 0.005, "pre-exposure {pre_exposure}: {error}");
    }
}

fn nothing_outlives_the_kept_frames(bench: &mut Bench) {
    bench.method.stuaa = Some(options(8));
    let checks = |x: f32, y: f32| if (x + y) % 14.0 < 7.0 { 0.9 } else { 0.1 };
    for _ in 0..10 {
        bench.frame(1.0, checks);
    }
    let mut last = Vec::new();
    for _ in 0..8 {
        last = bench.frame(1.0, |_, _| 0.4);
    }
    let error = farthest(&last, 0.4);
    assert!(error < 0.001, "left after eight frames: {error}");
}

fn a_still_picture_does_not_flicker(bench: &mut Bench) {
    bench.method.stuaa = Some(options(0));
    // Lines thinner than a pixel and points far brighter than white.
    let color = |x: f32, y: f32| match () {
        () if (x - 0.3 * y).rem_euclid(9.0) < 0.6 => 0.02,
        () if (x - 40.0).hypot(y - 30.0) < 0.6 => 80.0,
        () => 0.3,
    };
    let mut before = Vec::new();
    for _ in 0..bench.phases * 2 {
        before = bench.frame(1.0, color);
    }
    for _ in 0..bench.phases {
        let now = bench.frame(1.0, color);
        let display = |v: f32| v / (1.0 + v);
        let change = now
            .iter()
            .zip(&before)
            .map(|(a, b)| (display(*a) - display(*b)).powi(2))
            .sum::<f32>();
        let change = (change / now.len() as f32).sqrt();
        assert!(change < 0.01, "changes by {change}");
        before = now;
    }
}

fn what_is_no_number_does_not_spread(bench: &mut Bench) {
    bench.method.stuaa = Some(options(4));
    bench.frame(1.0, |_, _| 0.5);
    let broken = |x: f32, y: f32| {
        if (x - 48.0).hypot(y - 32.0) < 4.0 {
            f32::NAN
        } else {
            0.5
        }
    };
    assert!(bench.frame(1.0, broken).iter().all(|v| v.is_finite()));
    let mut last = Vec::new();
    for _ in 0..4 {
        last = bench.frame(1.0, |_, _| 0.5);
        assert!(last.iter().all(|v| v.is_finite()));
    }
    let error = farthest(&last, 0.5);
    assert!(error < 0.001, "left after four frames: {error}");
}
