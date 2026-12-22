// SPDX-License-Identifier: MIT
//! The scenes: where the camera is, what moves and what changes, by frame.
use crate::gpu::{Gpu, Kernel, Result, Texture};
use windows::Win32::Graphics::Dxgi::Common::*;

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Constants {
    axes: [[f32; 4]; 4],
    old_axes: [[f32; 4]; 4],
    extent: [f32; 2],
    jitter: [f32; 2],
    now: f32,
    before: f32,
    light: f32,
    rain: f32,
    lod: f32,
    aspect: f32,
    samples: u32,
    recent: u32,
    stride: f32,
    unused: [f32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scenario {
    /// Nothing moves.
    Still,
    /// The camera turns by about a third of an output pixel a frame.
    Slow,
    /// The camera turns by some six output pixels a frame.
    Pan,
    /// The camera walks and turns.
    Walk,
    /// The camera stands, things cross the picture and leaves sway.
    Objects,
    /// A lamp goes on at once.
    Light,
    /// Rain that has neither depth nor motion.
    Rain,
    /// The same with the mask that says so.
    RainMask,
    /// The camera jumps and the host says so.
    Cut,
}

pub const ALL: [Scenario; 9] = [
    Scenario::Still,
    Scenario::Slow,
    Scenario::Pan,
    Scenario::Walk,
    Scenario::Objects,
    Scenario::Light,
    Scenario::Rain,
    Scenario::RainMask,
    Scenario::Cut,
];

/// The frame at which the lamp goes on, or the camera jumps.
pub const EVENT: u32 = 72;
pub const TAN_HALF_FOV: f32 = 0.57735026;
pub const NEAR: f32 = 0.1;

struct Pose {
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
}

impl Scenario {
    pub fn name(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Slow => "slow",
            Self::Pan => "pan",
            Self::Walk => "walk",
            Self::Objects => "objects",
            Self::Light => "light",
            Self::Rain => "rain",
            Self::RainMask => "rain-mask",
            Self::Cut => "cut",
        }
    }

    /// Frames before the first measured one, and measured frames.
    pub fn frames(self) -> (u32, u32) {
        match self {
            _ if self.has_event() => (EVENT, 32),
            _ => (80, 40),
        }
    }

    /// Whether something happens at the frame `EVENT`.
    pub fn has_event(self) -> bool {
        matches!(self, Self::Light | Self::Cut)
    }

    pub fn mask(self) -> bool {
        self == Self::RainMask
    }

    pub fn reset(self, frame: u32) -> bool {
        frame == 0 || self == Self::Cut && frame == EVENT
    }

    fn time(self, frame: u32) -> f32 {
        match self {
            Self::Objects | Self::Rain | Self::RainMask | Self::Walk => frame as f32 / 60.0,
            _ => 0.25,
        }
    }

    fn pose(self, frame: u32) -> Pose {
        let f = frame as f32;
        let mut pose = Pose {
            eye: [0.0, 2.0, 0.0],
            yaw: 0.0,
            pitch: 0.06,
        };
        match self {
            // At 2160 rows a radian is about 1871 pixels at the middle of the picture.
            Self::Slow => {
                pose.yaw = f * 0.00019;
                pose.pitch += f * 0.00007;
            }
            Self::Pan => pose.yaw = (f - 60.0) * 0.0032,
            Self::Walk => {
                pose.eye[2] = f * 0.03;
                pose.eye[0] = (f * 0.05).sin() * 0.3;
                pose.yaw = (f * 0.03).sin() * 0.05;
            }
            Self::Cut if frame < EVENT => {
                pose.yaw = 0.5;
                pose.eye[0] = -4.0;
            }
            _ => {}
        }
        pose
    }

    fn light(self, frame: u32) -> f32 {
        if self == Self::Light && frame >= EVENT {
            3.0
        } else {
            0.0
        }
    }

    pub fn constants(self, frame: u32, extent: [u32; 2]) -> Constants {
        // A host that cuts has no frame before.
        let last = if self.reset(frame) { frame } else { frame - 1 };
        Constants {
            axes: self.pose(frame).axes(),
            old_axes: self.pose(last).axes(),
            extent: extent.map(|v| v as f32),
            now: self.time(frame),
            before: self.time(last),
            light: self.light(frame),
            rain: f32::from(u8::from(matches!(self, Self::Rain | Self::RainMask))),
            aspect: extent[0] as f32 / extent[1] as f32,
            recent: if self == Self::Objects { 12 } else { 0 },
            stride: 1.0 / 60.0,
            ..Default::default()
        }
    }

    /// Row vectors: this frame's clip space to the one before, both without jitter.
    pub fn clip_to_previous(self, frame: u32, aspect: f32) -> [f32; 16] {
        let now = self.pose(frame).axes();
        let last = if self.reset(frame) { frame } else { frame - 1 };
        let old = self.pose(last).axes();
        let dot = |a: [f32; 4], b: [f32; 4]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let moved: [f32; 4] = std::array::from_fn(|i| now[3][i] - old[3][i]);
        // clip (x, y, NEAR, z) to view: x * sx, y * sy, z = w; the point is view / NEAR * depth.
        let (sx, sy) = (TAN_HALF_FOV * aspect, TAN_HALF_FOV);
        // Rows: what one unit of clip x, y, z, w gives in the old view (right, up, forward).
        let rows = [
            [0, 1, 2].map(|k| dot(now[0], old[k]) * sx),
            [0, 1, 2].map(|k| dot(now[1], old[k]) * sy),
            [0, 1, 2].map(|k| dot(moved, old[k]) / NEAR),
            [0, 1, 2].map(|k| dot(now[2], old[k])),
        ];
        let mut matrix = [0.0; 16];
        for (row, view) in rows.iter().enumerate() {
            matrix[row * 4] = view[0] / sx;
            matrix[row * 4 + 1] = view[1] / sy;
            matrix[row * 4 + 2] = if row == 2 { 1.0 } else { 0.0 };
            matrix[row * 4 + 3] = view[2];
        }
        matrix
    }
}

impl Pose {
    /// Right, up and forward, then the eye with the tangent of half the view.
    fn axes(&self) -> [[f32; 4]; 4] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        [
            [cy, 0.0, -sy, 0.0],
            [-sy * sp, cp, -cy * sp, 0.0],
            [sy * cp, sp, cy * cp, 0.0],
            [self.eye[0], self.eye[1], self.eye[2], TAN_HALF_FOV],
        ]
    }
}

pub struct Inputs {
    pub color: Texture,
    pub depth: Texture,
    pub motion: Texture,
    pub reactive: Texture,
}

impl Inputs {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        Ok(Self {
            color: gpu.texture(size, DXGI_FORMAT_R16G16B16A16_FLOAT, 1)?,
            depth: gpu.texture(size, DXGI_FORMAT_R32_FLOAT, 1)?,
            motion: gpu.texture(size, DXGI_FORMAT_R16G16_FLOAT, 1)?,
            reactive: gpu.texture(size, DXGI_FORMAT_R16_FLOAT, 1)?,
        })
    }
}

pub struct Scene {
    bricks: Texture,
    letters: Texture,
    draw: Kernel,
    truth: Kernel,
}

impl Scene {
    pub fn new(gpu: &mut Gpu) -> Result<Self> {
        let source = include_str!("scene.hlsl");
        Ok(Self {
            bricks: image(gpu, bricks)?,
            letters: image(gpu, letters)?,
            draw: gpu.kernel(source, "scene", &[])?,
            truth: gpu.kernel(source, "scene truth", &[("TRUTH", "1".into())])?,
        })
    }

    /// The frame a game would draw.
    pub fn draw(
        &self,
        gpu: &mut Gpu,
        (scenario, frame): (Scenario, u32),
        jitter: [f32; 2],
        lod_bias: f32,
        to: &Inputs,
    ) {
        let constants = Constants {
            jitter,
            lod: lod_bias.exp2(),
            ..scenario.constants(frame, to.color.size)
        };
        gpu.run(
            &self.draw,
            &constants,
            &[Some(&self.bricks), Some(&self.letters)],
            &[&to.color, &to.depth, &to.motion, &to.reactive],
            None,
            to.color.size,
        );
    }

    /// The mean of `samples` rays in each output pixel, and what the pixel shows.
    pub fn truth(
        &self,
        gpu: &mut Gpu,
        (scenario, frame): (Scenario, u32),
        samples: u32,
        picture: &Texture,
        [kinds, moved]: [&Texture; 2],
    ) {
        let constants = Constants {
            samples,
            lod: 1.0 / (samples as f32).sqrt(),
            ..scenario.constants(frame, picture.size)
        };
        gpu.run(
            &self.truth,
            &constants,
            &[Some(&self.bricks), Some(&self.letters)],
            &[picture, kinds, moved],
            None,
            picture.size,
        );
    }
}

const SIDE: usize = 1024;

fn noise(x: usize, y: usize, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(73_856_093)
        ^ (y as u32).wrapping_mul(19_349_663)
        ^ salt.wrapping_mul(83_492_791);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / 16_777_216.0
}

/// Four rows of bricks with grain, eight times over the side.
fn bricks(x: usize, y: usize) -> [f32; 3] {
    let row = y / 64;
    let along = (x + if row % 2 == 1 { 64 } else { 0 }) % SIDE;
    let mortar = y % 64 < 5 || along % 128 < 5;
    let grain = 0.75 + 0.5 * noise(x, y, 1);
    let brick = 0.6 + 0.8 * noise(along / 128, row, 2);
    if mortar {
        [0.62, 0.6, 0.56].map(|c| c * grain)
    } else {
        [0.42 * brick, 0.2 * brick, 0.13 * brick].map(|c| c * grain)
    }
}

// 5x7 dots of the signs in WORDS, a row in five bits.
const GLYPHS: [(char, [u8; 7]); 14] = [
    ('A', [14, 17, 17, 31, 17, 17, 17]),
    ('E', [31, 16, 16, 30, 16, 16, 31]),
    ('G', [14, 17, 16, 23, 17, 17, 14]),
    ('H', [17, 17, 17, 31, 17, 17, 17]),
    ('I', [14, 4, 4, 4, 4, 4, 14]),
    ('L', [16, 16, 16, 16, 16, 16, 31]),
    ('N', [17, 25, 21, 19, 17, 17, 17]),
    ('O', [14, 17, 17, 17, 17, 17, 14]),
    ('P', [30, 17, 17, 30, 16, 16, 16]),
    ('R', [30, 17, 17, 30, 20, 18, 17]),
    ('S', [15, 16, 16, 14, 1, 1, 30]),
    ('T', [31, 4, 4, 4, 4, 4, 4]),
    ('U', [17, 17, 17, 17, 17, 17, 14]),
    ('X', [17, 10, 4, 4, 4, 10, 17]),
];
const WORDS: &str =
    "THE SIGN PRINTS A LONG LINE OR SO UNTIL THE EIGHT PIXEL HEIGHTS RUN OUT AT THE ";

/// Lines of writing in three sizes, dark on light and light on dark.
fn letters(x: usize, y: usize) -> [f32; 3] {
    let (dot, top, light) = match y {
        0..512 => (8, 0, false),
        512..768 => (4, 512, true),
        _ => (2, 768, false),
    };
    let (column, line) = (x / dot, (y - top) / dot);
    let sign = WORDS
        .chars()
        .nth((column / 6 + line / 10 * 7) % WORDS.len())
        .unwrap_or(' ');
    let (across, down) = (column % 6, line % 10);
    let on = across < 5
        && (1..8).contains(&down)
        && GLYPHS
            .iter()
            .find(|(c, _)| *c == sign)
            .is_some_and(|(_, rows)| rows[down - 1] >> (4 - across) & 1 == 1);
    match (on, light) {
        (false, false) => [0.85, 0.83, 0.78],
        (true, false) => [0.03, 0.03, 0.05],
        (false, true) => [0.05, 0.12, 0.3],
        (true, true) => [0.95, 0.9, 0.5],
    }
}

fn image(gpu: &mut Gpu, texel: fn(usize, usize) -> [f32; 3]) -> Result<Texture> {
    let mips = SIDE.ilog2() as u16 + 1;
    let texture = gpu.texture([SIDE as u32; 2], DXGI_FORMAT_R16G16B16A16_UNORM, mips)?;
    let mut level: Vec<[f32; 3]> = (0..SIDE * SIDE)
        .map(|i| texel(i % SIDE, i / SIDE))
        .collect();
    let mut side = SIDE;
    for mip in 0..mips {
        let bytes: Vec<u8> = level
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 1.0])
            .flat_map(|v| ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes())
            .collect();
        gpu.fill(&texture, u32::from(mip), &bytes)?;
        let half = (side / 2).max(1);
        level = (0..half * half)
            .map(|i| {
                let (x, y) = (i % half * 2, i / half * 2);
                std::array::from_fn(|c| {
                    let at =
                        |x: usize, y: usize| level[y.min(side - 1) * side + x.min(side - 1)][c];
                    (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0
                })
            })
            .collect();
        side = half;
    }
    Ok(texture)
}
