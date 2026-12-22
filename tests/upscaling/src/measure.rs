// SPDX-License-Identifier: MIT
//! How far a picture is from the true one, by what the pixels show.
use crate::gpu::{Gpu, Kernel, Result, Texture, map_copy};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub const KINDS: [&str; 10] = [
    "sky",
    "ground",
    "writing",
    "walls",
    "wires",
    "leaves",
    "movers",
    "lamps",
    "shadow",
    "uncovered",
];
const WORDS: usize = 16;

/// Sums over pixels and frames for each kind.
#[derive(Clone, Copy, Default, Debug)]
pub struct Sums {
    error: f64,
    change: f64,
    steep: f64,
    steep_true: f64,
    pub count: f64,
    pub broken: f64,
}

impl Sums {
    pub fn add(&mut self, other: &Self) {
        self.error += other.error;
        self.change += other.change;
        self.steep += other.steep;
        self.steep_true += other.steep_true;
        self.count += other.count;
        self.broken += other.broken;
    }

    /// Root mean square error in 255ths of the display's range.
    pub fn error(&self) -> f64 {
        (self.error / self.count.max(1.0)).sqrt() * 255.0
    }

    /// The same for how much the error changes from frame to frame: flicker.
    pub fn flicker(&self) -> f64 {
        (self.change / self.count.max(1.0)).sqrt() * 255.0
    }

    /// Steepness of the picture against the true one: below 1 is softer.
    pub fn sharpness(&self) -> f64 {
        (self.steep / self.steep_true.max(1e-12)).sqrt()
    }
}

#[derive(Clone, Default, Debug)]
pub struct Measured(pub [Sums; KINDS.len()]);

impl Measured {
    pub fn add(&mut self, other: &Self) {
        for (sum, more) in self.0.iter_mut().zip(&other.0) {
            sum.add(more);
        }
    }

    pub fn all(&self) -> Sums {
        let mut all = Sums::default();
        for sums in &self.0 {
            all.add(sums);
        }
        all
    }
}

pub struct Meter {
    kernel: Kernel,
    counters: ID3D12Resource,
    zeros: ID3D12Resource,
    back: ID3D12Resource,
    errors: [Texture; 2],
    turn: usize,
    first: bool,
}

const BYTES: u64 = (KINDS.len() * WORDS * 4) as u64;

impl Meter {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let error = || gpu.texture(size, DXGI_FORMAT_R16G16B16A16_FLOAT, 1);
        Ok(Self {
            kernel: gpu.kernel(include_str!("measure.hlsl"), "measure", &[])?,
            counters: gpu.buffer(BYTES, false)?,
            zeros: gpu.buffer(BYTES, false)?,
            back: gpu.buffer(BYTES, true)?,
            errors: [error()?, error()?],
            turn: 0,
            first: true,
        })
    }

    pub fn record(
        &mut self,
        gpu: &mut Gpu,
        shown: &Texture,
        truth: &Texture,
        [kinds, moved]: [&Texture; 2],
    ) {
        #[derive(Clone, Copy)]
        #[repr(C)]
        struct Constants {
            extent: [u32; 2],
            first: u32,
            gain: f32,
        }
        let constants = Constants {
            extent: truth.size,
            first: u32::from(self.first),
            gain: 1.0,
        };
        // The zeros buffer is never written: committed memory starts as zeros.
        unsafe {
            gpu.list
                .CopyBufferRegion(&self.counters, 0, &self.zeros, 0, BYTES);
        }
        let (copy, write) = (
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        gpu.move_buffer(&self.counters, copy, write);
        let [a, b] = &self.errors;
        let (old, new) = if self.turn == 0 { (a, b) } else { (b, a) };
        gpu.run(
            &self.kernel,
            &constants,
            &[
                Some(shown),
                Some(truth),
                Some(old),
                Some(kinds),
                Some(moved),
            ],
            &[new],
            Some(&self.counters),
            truth.size,
        );
        gpu.move_buffer(&self.counters, write, D3D12_RESOURCE_STATE_COPY_SOURCE);
        unsafe {
            gpu.list
                .CopyBufferRegion(&self.back, 0, &self.counters, 0, BYTES);
        }
        self.turn ^= 1;
        self.first = false;
    }

    /// The counters of the recording that was just submitted.
    pub fn read(&self) -> Result<Measured> {
        let words = map_copy::<u64>(&self.back, KINDS.len() * WORDS / 2)?;
        let mut measured = Measured::default();
        for (sums, words) in measured.0.iter_mut().zip(words.chunks_exact(WORDS / 2)) {
            let fixed = |index: usize| words[index] as f64 / 1_048_576.0;
            *sums = Sums {
                error: fixed(0),
                change: fixed(1),
                steep: fixed(2),
                steep_true: fixed(3),
                count: words[5] as f64,
                broken: words[6] as f64,
            };
        }
        Ok(measured)
    }
}
