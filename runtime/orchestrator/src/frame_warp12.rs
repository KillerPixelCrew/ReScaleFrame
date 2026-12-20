// SPDX-License-Identifier: MIT
//! Late frame warp on Direct3D 12 (`rescaleframe/frame_warp_d3d12.h`).
//!
//! The owner records into the engine's list: the finished picture is moved to the newest view and
//! copied back where it was, and generation is handed the picture, depth, motion and camera of
//! that view. A generator fed this way needs no vendor's distortion field: Streamline's and FSR's
//! are for a picture that no longer matches its depth and motion, and here all of them match.
use crate::d3d11_d3d12::transition_barrier;
use crate::d3d12_host::device_of;
use crate::sr_session::{checked, has_capacity};
use crate::sys::{
    RSF_FRAME_WARP_AUTO, RSF_FRAME_WARP_FAILED, RSF_FRAME_WARP_INTERFACE_NOT_PUBLIC,
    RSF_FRAME_WARP_NVIDIA, RSF_FRAME_WARP_OK, RSF_FRAME_WARP_REPROJECTION, RSF_FRAME_WARP_RESET,
    RSF_FRAME_WARP_RUNTIME_MISSING, RSF_FRAME_WARP_STILL, RSF_FRAME_WARP_TOO_FAR,
    RSF_FRAME_WARP_UNKNOWN_BACKEND, RSF_FRAME_WARP_UNSUPPORTED_INPUT, RSF_FRAME_WARP12_ABI_VERSION,
    rsf_frame_warp12_frame as Frame, rsf_frame_warp12_result as Answer,
};
use rsf_game_sys::backend_result::{ABI_MISMATCH, INVALID_ARGUMENT, NOT_SUPPORTED, OK};
use rsf_game_sys::{RSF_FRAME_FLAG_RESET, RSF_GAME_FRAME_ABI_VERSION, rsf_frame_record as Record};
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

mod geometry;
mod gpu;
use geometry::{IDENTITY, Map, Matrix, Projection};
use gpu::{Constants, Inputs, Owner, SAMPLED, Shape, Textures, WRITTEN};

/// Less than this share of a pixel moves nothing worth another filtering.
const STILL_PIXELS: f64 = 1.0 / 32.0;

/// How one frame is moved.
#[derive(Clone, Copy)]
struct Plan {
    projection: Projection,
    to_source: Map,
    to_newest: Map,
    uncovered: [f64; 4],
    parallax: bool,
    /// Where the middle goes, in output pixels.
    moved: [f64; 2],
}

/// What the next frame has to know of the one before it.
#[derive(Clone, Copy)]
struct Past {
    session: u64,
    from_clip: Matrix,
    to_clip: Matrix,
    newest: Matrix,
    /// The rendered view to the newest, and what that uncovered.
    shown: Map,
    uncovered: [f64; 4],
}

fn plan(frame: &Frame, record: &Record) -> Result<Plan, u32> {
    let newest = geometry::wide(&frame.view_to_newest_view);
    let to_clip = geometry::wide(&record.camera.view_to_clip);
    let projection = Projection::of(&to_clip).ok_or(RSF_FRAME_WARP_UNSUPPORTED_INPUT)?;
    if !geometry::is_rigid(&newest) || !frame.attached_distance.is_finite() {
        return Err(RSF_FRAME_WARP_UNSUPPORTED_INPUT);
    }
    let to_source = projection.map(&geometry::rigid_inverse(&newest));
    let to_newest = projection.map(&newest);
    let size = [record.output_width, record.output_height].map(f64::from);
    let pixels = |at: [f64; 2]| {
        geometry::apply(&to_newest, at, 0.0).map(|to| {
            [
                (to[0] - at[0]) * size[0] / 2.0,
                (at[1] - to[1]) * size[1] / 2.0,
            ]
        })
    };
    let translated = newest[12..15].iter().any(|value| *value != 0.0);
    let still = |at| pixels(at).is_some_and(|by| by.iter().all(|value| value.abs() < STILL_PIXELS));
    let places = [
        [1.0, 1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [-1.0, -1.0],
        [0.0, 0.0],
    ];
    if !translated && places.into_iter().all(still) {
        return Err(RSF_FRAME_WARP_STILL);
    }
    Ok(Plan {
        projection,
        uncovered: geometry::uncovered(&to_source).ok_or(RSF_FRAME_WARP_TOO_FAR)?,
        to_source,
        to_newest,
        parallax: translated || frame.attached_distance > 0.0,
        moved: pixels([0.0; 2]).ok_or(RSF_FRAME_WARP_TOO_FAR)?,
    })
}

fn rows(map: &Map) -> [[f32; 4]; 4] {
    map.map(|row| [row[0] as f32, row[1] as f32, row[2] as f32, 0.0])
}

fn constants(frame: &Frame, record: &Record, plan: &Plan, past: Option<&Past>) -> Constants {
    let still = plan.projection.map(&IDENTITY);
    let before = geometry::wide(&record.camera.clip_to_previous_clip);
    let gone = past.map_or([0.0; 4], |past| past.uncovered);
    let bands = plan.uncovered.map(geometry::band);
    Constants {
        to_source: rows(&plan.to_source),
        to_newest: rows(&plan.to_newest),
        to_previous: rows(&plan.projection.clip_map(&before)),
        previous_to_newest: rows(past.map_or(&still, |past| &past.shown)),
        band: [bands.map(|side| side[0]), bands.map(|side| side[1])],
        previous_band: [
            gone.map(|side| geometry::band(side)[0]),
            gone.map(|side| side as f32),
        ],
        output: [record.output_width as f32, record.output_height as f32],
        render: [record.render_width as f32, record.render_height as f32],
        motion_scale: [frame.motion_scale_x, frame.motion_scale_y],
        depth: [plan.projection.bias as f32, plan.projection.slope as f32],
        attached: if frame.attached_distance > 0.0 {
            1.0 / frame.attached_distance
        } else {
            f32::MAX
        },
        parallax: u32::from(plan.parallax),
        unused: [0; 2],
    }
}

/// The record of a frame seen from its newest view.
fn warped_record(record: &Record, newest: &Matrix, past: Option<&Past>) -> Record {
    let camera = &record.camera;
    let [to_clip, from_clip, to_world, from_world, before] = [
        &camera.view_to_clip,
        &camera.clip_to_view,
        &camera.view_to_world,
        &camera.world_to_view,
        &camera.clip_to_previous_clip,
    ]
    .map(geometry::wide);
    let multiply = rsf_game_sys::camera_math::multiply_4x4::<f64>;
    let mut out = *record;
    let back = geometry::rigid_inverse(newest);
    out.camera.view_to_world = geometry::single(&multiply(&back, &to_world));
    out.camera.world_to_view = geometry::single(&multiply(&from_world, newest));
    out.camera.clip_to_previous_clip = geometry::single(&geometry::clip_to_previous(
        &to_clip,
        &from_clip,
        newest,
        &before,
        past.map(|past| (&past.from_clip, &past.newest, &past.to_clip)),
    ));
    out
}

struct Shared {
    owner: Option<Owner>,
    past: Option<Past>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    owner: None,
    past: None,
});

/// Streamline 2.14.16 publishes the feature's number, the type of one optional mask and the camera
/// a Reflex frame may carry, but neither the feature's options nor its resources nor what NGX
/// wants of them, and NVIDIA's developer page offers a notice for when Frame Warp can be
/// integrated. The way to call it goes here once it is documented.
fn vendor_backend(directory: Option<&Path>) -> u32 {
    if directory.is_some_and(|folder| folder.join("nvngx_latewarp.dll").is_file()) {
        RSF_FRAME_WARP_INTERFACE_NOT_PUBLIC
    } else {
        RSF_FRAME_WARP_RUNTIME_MISSING
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn rsf_frame_warp12_backend(
    backend: u32,
    vendor_directory_utf8: *const c_char,
) -> u32 {
    let directory = (!vendor_directory_utf8.is_null())
        .then(|| unsafe { CStr::from_ptr(vendor_directory_utf8) })
        .and_then(|folder| folder.to_str().ok())
        .filter(|folder| !folder.is_empty());
    match backend {
        RSF_FRAME_WARP_AUTO | RSF_FRAME_WARP_REPROJECTION => RSF_FRAME_WARP_OK,
        RSF_FRAME_WARP_NVIDIA => vendor_backend(directory.map(Path::new)),
        _ => RSF_FRAME_WARP_UNKNOWN_BACKEND,
    }
}

// Unit tests do not build frame generation's owner.
#[cfg_attr(test, allow(unused_variables))]
unsafe fn hand_over(
    list: *mut c_void,
    frame: &Frame,
    record: &Record,
    depth_and_motion: [*mut c_void; 2],
    scale: [f32; 2],
) {
    #[cfg(not(test))]
    unsafe {
        crate::fg12::handoff_presented(
            list,
            record,
            depth_and_motion,
            scale,
            frame.picture,
            frame.picture_state,
            frame.picture_format,
        );
    }
}

fn attempt(
    owner: &mut Option<Owner>,
    list: &ID3D12GraphicsCommandList,
    frame: &Frame,
    record: &Record,
    past: Option<&Past>,
) -> Result<(Plan, Textures), u32> {
    if record.flags & RSF_FRAME_FLAG_RESET != 0 {
        return Err(RSF_FRAME_WARP_RESET);
    }
    let plan = plan(frame, record)?;
    let device = device_of(list).ok_or(RSF_FRAME_WARP_FAILED)?;
    let shape = Shape {
        output: [record.output_width, record.output_height],
        render: [record.render_width, record.render_height],
        format: DXGI_FORMAT(frame.picture_format as i32),
    };
    let inputs =
        unsafe { Inputs::of(frame, &device, &shape) }.ok_or(RSF_FRAME_WARP_UNSUPPORTED_INPUT)?;
    if owner.as_ref().is_none_or(|owner| owner.device != device) {
        *owner = Some(Owner::create(device).ok_or(RSF_FRAME_WARP_FAILED)?);
    }
    let owner = owner.as_mut().ok_or(RSF_FRAME_WARP_FAILED)?;
    let constants = constants(frame, record, &plan, past);
    let textures = owner.record(list, &inputs, shape, &constants, frame.generate != 0)?;
    Ok((plan, textures))
}

/// Hands the frame to generation, warped or as it is, and keeps what the next one has to know.
unsafe fn generate(
    list: &ID3D12GraphicsCommandList,
    frame: &Frame,
    record: &Record,
    past: Option<&Past>,
    warped: Option<&(Plan, Textures)>,
) -> Option<Past> {
    let raw = list.as_raw();
    let newest = if warped.is_some() {
        geometry::wide(&frame.view_to_newest_view)
    } else {
        IDENTITY
    };
    if let Some((_, textures)) = warped {
        let moved = warped_record(record, &newest, past);
        let inputs = [textures.depth.as_raw(), textures.motion.as_raw()];
        unsafe {
            hand_over(raw, frame, &moved, inputs, [1.0; 2]);
            // Generation has its copies: ready for the next list.
            list.ResourceBarrier(&[
                transition_barrier(&textures.depth, SAMPLED, WRITTEN),
                transition_barrier(&textures.motion, SAMPLED, WRITTEN),
            ]);
        }
    } else {
        // The engine's motion leads to where the last frame was rendered. When that one was shown
        // from elsewhere, this frame follows on none.
        let mut record = *record;
        if past.is_some_and(|past| past.newest != IDENTITY) {
            record.flags |= RSF_FRAME_FLAG_RESET;
        }
        let scale = [frame.motion_scale_x, frame.motion_scale_y];
        unsafe { hand_over(raw, frame, &record, [frame.depth, frame.motion], scale) };
    }
    let to_clip = geometry::wide(&record.camera.view_to_clip);
    Projection::of(&to_clip).map(|projection| Past {
        session: record.session_id,
        from_clip: geometry::wide(&record.camera.clip_to_view),
        to_clip,
        newest,
        shown: projection.map(&newest),
        uncovered: warped.map_or([0.0; 4], |(plan, _)| plan.uncovered),
    })
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn rsf_frame_warp12_record(
    command_list: *mut c_void,
    frame: *const Frame,
    result: *mut Answer,
) -> i32 {
    let Some(frame) = (unsafe { checked(frame) }) else {
        return INVALID_ARGUMENT;
    };
    let Some(record) = (unsafe { checked(frame.record) }) else {
        return INVALID_ARGUMENT;
    };
    let Some(list) = (unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&command_list) })
    else {
        return INVALID_ARGUMENT;
    };
    if !unsafe { has_capacity(result) } {
        return INVALID_ARGUMENT;
    }
    if frame.abi_version != RSF_FRAME_WARP12_ABI_VERSION
        || record.abi_version != RSF_GAME_FRAME_ABI_VERSION
    {
        return ABI_MISMATCH;
    }
    if frame.backend > RSF_FRAME_WARP_REPROJECTION {
        return NOT_SUPPORTED;
    }
    let sizes = [
        record.output_width,
        record.output_height,
        record.render_width,
        record.render_height,
    ];
    if frame.picture.is_null()
        || frame.depth.is_null()
        || (frame.generate != 0 && frame.motion.is_null())
        || sizes.contains(&0)
    {
        return INVALID_ARGUMENT;
    }
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    let reset = record.flags & RSF_FRAME_FLAG_RESET != 0;
    let past = shared
        .past
        .take()
        .filter(|past| !reset && past.session == record.session_id);
    let outcome = attempt(&mut shared.owner, list, frame, record, past.as_ref());
    let mut answer = Answer {
        struct_size: size_of::<Answer>() as u32,
        warped: u32::from(outcome.is_ok()),
        ..unsafe { std::mem::zeroed() }
    };
    match &outcome {
        Ok((plan, _)) => {
            [answer.moved_x, answer.moved_y] = plan.moved.map(|by| by as f32);
            let [right, left, top, bottom] = plan.uncovered;
            answer.uncovered_x = ((right + left) / 2.0) as f32;
            answer.uncovered_y = ((top + bottom) / 2.0) as f32;
        }
        Err(reason) => answer.reason = *reason,
    }
    if frame.generate != 0 {
        let warped = outcome.as_ref().ok();
        shared.past = unsafe { generate(list, frame, record, past.as_ref(), warped) };
    }
    unsafe { result.write(answer) };
    OK
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn rsf_frame_warp12_submitted(command_queue: *mut c_void) {
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(owner) = shared.owner.as_mut()
        && let Some(queue) = unsafe { ID3D12CommandQueue::from_raw_borrowed(&command_queue) }
    {
        owner.submitted(queue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::RSF_FRAME_WARP_STILL;

    #[test]
    fn nvidias_warp_is_named_and_never_offered() {
        let ask = |backend, folder: Option<&CStr>| unsafe {
            rsf_frame_warp12_backend(backend, folder.map_or(std::ptr::null(), CStr::as_ptr))
        };
        assert_eq!(ask(RSF_FRAME_WARP_AUTO, None), RSF_FRAME_WARP_OK);
        assert_eq!(ask(RSF_FRAME_WARP_REPROJECTION, None), RSF_FRAME_WARP_OK);
        assert_eq!(
            ask(RSF_FRAME_WARP_NVIDIA, None),
            RSF_FRAME_WARP_RUNTIME_MISSING
        );
        assert_eq!(ask(7, None), RSF_FRAME_WARP_UNKNOWN_BACKEND);
        let folder = std::env::temp_dir().join(format!("rsf-late-warp-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("nvngx_latewarp.dll"), b"").unwrap();
        let text = std::ffi::CString::new(folder.to_str().unwrap()).unwrap();
        let there = ask(RSF_FRAME_WARP_NVIDIA, Some(&text));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(there, RSF_FRAME_WARP_INTERFACE_NOT_PUBLIC);
    }

    fn frame() -> (Frame, Record) {
        let mut record: Record = unsafe { std::mem::zeroed() };
        (record.output_width, record.output_height) = (3840, 2160);
        (record.render_width, record.render_height) = (1920, 1080);
        let clip = &mut record.camera.view_to_clip;
        (clip[0], clip[5], clip[10], clip[11], clip[14]) = (1.0, 16.0 / 9.0, 0.0001, -1.0, 0.1);
        let mut frame: Frame = unsafe { std::mem::zeroed() };
        frame.view_to_newest_view = geometry::single(&IDENTITY);
        (frame, record)
    }

    fn turn(frame: &mut Frame, angle: f32) {
        let (sin, cos) = angle.sin_cos();
        let m = &mut frame.view_to_newest_view;
        (m[0], m[2], m[8], m[10]) = (cos, -sin, sin, cos);
    }

    #[test]
    fn a_view_that_stands_still_or_hardly_turns_moves_nothing() {
        let (mut frame, record) = frame();
        assert_eq!(plan(&frame, &record).err(), Some(RSF_FRAME_WARP_STILL));
        turn(&mut frame, 1e-6);
        assert_eq!(plan(&frame, &record).err(), Some(RSF_FRAME_WARP_STILL));
        turn(&mut frame, 0.02);
        let right = plan(&frame, &record).ok().unwrap();
        assert!((right.moved[0] + 1920.0 * 0.02f64.tan()).abs() < 0.1);
        assert!(!right.parallax && right.uncovered[0] > 0.0 && right.uncovered[1] == 0.0);
        frame.view_to_newest_view[12] = 0.01;
        assert!(plan(&frame, &record).ok().unwrap().parallax);
        turn(&mut frame, 0.6);
        assert_eq!(plan(&frame, &record).err(), Some(RSF_FRAME_WARP_TOO_FAR));
    }

    #[test]
    fn malformed_calls_are_refused_before_anything_is_recorded() {
        let mut answer = Answer {
            struct_size: size_of::<Answer>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let (mut frame, record) = frame();
        let none = std::ptr::null_mut();
        unsafe {
            assert_eq!(
                rsf_frame_warp12_record(none, std::ptr::null(), &mut answer),
                INVALID_ARGUMENT
            );
            frame.struct_size = size_of::<Frame>() as u32;
            frame.record = &record;
            assert_eq!(
                rsf_frame_warp12_record(none, &frame, &mut answer),
                INVALID_ARGUMENT
            );
            rsf_frame_warp12_submitted(none);
        }
    }
}

#[cfg(test)]
#[path = "frame_warp12/passes_tests.rs"]
mod passes_tests;
