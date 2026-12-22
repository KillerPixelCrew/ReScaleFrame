// SPDX-License-Identifier: MIT
//! Where the camera and the things are in every frame, and what the engine side of the interface
//! says of it.
use rsf_game_sys::camera_math::{inverse_4x4, multiply_4x4};
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};

/// The light goes out here and comes back there, the camera jumps, and at the end all stands still.
pub const DARK: std::ops::Range<u32> = 48..72;
pub const CUT: u32 = 96;
pub const STILL: u32 = 112;
pub const FRAMES: u32 = 128;
pub const NEAR: f64 = 0.05;
const FOV: f64 = 55.0;

/// The frames that are held against the clean picture, and what each of them shows.
pub const CHECKED: [(u32, &str); 9] = [
    (40, "moving"),
    (48, "light just out"),
    (52, "light out for 5 frames"),
    (70, "dark, moving"),
    (72, "light just back"),
    (76, "light back for 5 frames"),
    (CUT, "first frame after a cut"),
    (CUT + 8, "8 frames after a cut"),
    (FRAMES - 1, "standing still"),
];

type Matrix = [f64; 16];

/// The shader's `Frame`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Constants {
    to_world: [f32; 16],
    to_clip: [f32; 16],
    to_clip_before: [f32; 16],
    pub extent: [u32; 2],
    pub jitter: [f32; 2],
    slope: [f32; 2],
    pub seed: u32,
    pub samples: u32,
    ball_now: [f32; 3],
    light: f32,
    ball_before: [f32; 3],
    pub spread: u32,
    box_now: [f32; 3],
    pub first: u32,
    box_before: [f32; 3],
    pub bright: f32,
}

impl Constants {
    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts((&raw const *self).cast(), size_of::<Self>()) }
    }
}

/// The moment a frame shows: time stops for the last ones.
fn moment(frame: u32) -> f64 {
    f64::from(frame.min(STILL))
}

struct View {
    to_world: Matrix,
    to_clip: Matrix,
    projection: Matrix,
}

fn view(frame: u32, extent: [u32; 2]) -> View {
    let t = moment(frame);
    let jump = if frame >= CUT { -1.1 } else { 0.0 };
    let place = [
        0.2 + jump + 0.9 * (t * 0.03).sin(),
        1.7 + 0.1 * (t * 0.05).sin(),
        4.6 - 0.008 * t,
    ];
    let (sin, cos) = (-0.16 + 0.05 * (t * 0.021).sin()).sin_cos();
    let to_world = [
        cos, 0., -sin, 0., 0., 1., 0., 0., sin, 0., cos, 0., place[0], place[1], place[2], 1.,
    ];
    let y = 1.0 / (FOV.to_radians() / 2.0).tan();
    let x = y * f64::from(extent[1]) / f64::from(extent[0]);
    let projection = [
        x, 0., 0., 0., 0., y, 0., 0., 0., 0., 0., -1., 0., 0., NEAR, 0.,
    ];
    let to_view = inverse_4x4(&to_world).expect("a rigid camera");
    View {
        to_world,
        to_clip: multiply_4x4(&to_view, &projection),
        projection,
    }
}

fn ball(frame: u32) -> [f32; 3] {
    let t = moment(frame);
    [(-0.3 + 1.3 * (t * 0.07).sin()) as f32, 0.5, -0.9]
}

fn block(frame: u32) -> [f32; 3] {
    let t = moment(frame);
    [2.3, 0.6, (-3.4 + 1.1 * (t * 0.05).sin()) as f32]
}

fn halton(mut index: u32, base: u32) -> f32 {
    let (mut fraction, mut result) = (1.0, 0.0);
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

/// 32 places at least, as NVIDIA's guide for ray reconstruction asks.
pub fn jitter(frame: u32) -> [f32; 2] {
    let index = frame % 64 + 1;
    [halton(index, 2) - 0.5, halton(index, 3) - 0.5]
}

fn narrow(matrix: &Matrix) -> [f32; 16] {
    matrix.map(|value| value as f32)
}

/// A cut has no frame before it.
fn before(frame: u32) -> u32 {
    if frame == CUT {
        frame
    } else {
        frame.saturating_sub(1)
    }
}

pub fn constants(frame: u32, extent: [u32; 2]) -> Constants {
    let (now, was) = (view(frame, extent), view(before(frame), extent));
    let p = &now.projection;
    Constants {
        to_world: narrow(&now.to_world),
        to_clip: narrow(&now.to_clip),
        to_clip_before: narrow(&was.to_clip),
        extent,
        jitter: jitter(frame),
        slope: [(1.0 / p[0]) as f32, (1.0 / p[5]) as f32],
        seed: frame,
        samples: 1,
        ball_now: ball(frame),
        light: if DARK.contains(&frame) { 0.0 } else { 1.0 },
        ball_before: ball(before(frame)),
        spread: 0,
        box_now: block(frame),
        first: 0,
        box_before: block(before(frame)),
        bright: 1.0,
    }
}

pub fn camera(frame: u32, render: [u32; 2], output: [u32; 2]) -> rsf_camera_frame {
    let (now, was) = (view(frame, render), view(before(frame), render));
    let inverse = |matrix: &Matrix| inverse_4x4(matrix).expect("an invertible camera");
    let to_previous = multiply_4x4(&inverse(&now.to_clip), &was.to_clip);
    rsf_camera_frame {
        struct_size: size_of::<rsf_camera_frame>() as u32,
        abi_version: RSF_GAME_CAMERA_ABI_VERSION,
        view_to_clip: narrow(&now.projection),
        clip_to_view: narrow(&inverse(&now.projection)),
        view_to_world: narrow(&now.to_world),
        world_to_view: narrow(&inverse(&now.to_world)),
        clip_to_previous_clip: narrow(&to_previous),
        jitter_pixels: jitter(frame),
        previous_jitter_pixels: jitter(before(frame)),
        render_width: render[0],
        render_height: render[1],
        output_width: output[0],
        output_height: output[1],
        near_plane: NEAR as f32,
        // None, as the upscalers want to be told.
        far_plane: 0.0,
        vertical_fov_radians: FOV.to_radians() as f32,
        depth_inverted: 1,
        motion_jittered: 0,
        frame_time_seconds: 1.0 / 60.0,
    }
}
