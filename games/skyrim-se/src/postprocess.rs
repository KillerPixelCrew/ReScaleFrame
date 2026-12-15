// SPDX-License-Identifier: MIT
//! Skyrim's guarded pre-HDR reconstruction and temporary native TAA bypass.

use crate::compatibility::{HdrCall, matches_postprocess, render_allowed};
use crate::cpu_events::render_source;
use crate::layout::target_slot;
use crate::platform::Platform;
use crate::render_inputs;
use crate::render_native::thread;
use crate::session;
use crate::taa;
use rsf_game_sys::ffi_util::lock_or_recover;
use rsf_game_sys::rsf_game_host_services;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::core::Interface;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TaaReceipt {
    manager: usize,
    taa: usize,
    enabled: u8,
    trace_frame: u64,
}

const _: () = {
    assert!(size_of::<TaaReceipt>() == 32 && std::mem::offset_of!(TaaReceipt, enabled) == 16);
};

static OBSERVATIONS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn trace(host: &rsf_game_host_services, frame: u64, step: &str) {
    if frame != 0 {
        Platform.log_text(host, &format!("Skyrim SR handoff native={frame} {step}"));
    }
}

#[unsafe(no_mangle)]
extern "C" fn rsf_skyrim_processor_boundary(receipt: &TaaReceipt, stage: u32) {
    if receipt.trace_frame != 0 {
        trace(
            &services(),
            receipt.trace_frame,
            match stage {
                0 => "before native imagespace",
                1 => "native imagespace returned",
                _ => "native imagespace unwound",
            },
        );
    }
}

fn services() -> rsf_game_host_services {
    // The C record consists of numeric fields, raw pointers and nullable callbacks.
    let mut host = unsafe { std::mem::zeroed() };
    unsafe { session::lease(true, &mut host) };
    host
}

enum Restore {
    Idle,
    Bypassing,
    Pending(TaaReceipt),
}

static RESTORE: Mutex<Restore> = Mutex::new(Restore::Idle);

fn drain(platform: &Platform, state: &mut Restore) -> bool {
    match state {
        Restore::Idle => return true,
        Restore::Bypassing => return false,
        Restore::Pending(receipt) => {
            let Some(current) = taa::owner(platform, receipt.manager) else {
                return false;
            };
            if current == receipt.taa
                && !taa::write(platform, receipt.taa + taa::ENABLED, &[receipt.enabled])
            {
                return false;
            }
        }
    }
    *state = Restore::Idle;
    true
}

fn bypass(platform: &Platform, manager: usize) -> Option<TaaReceipt> {
    let mut state = lock_or_recover(&RESTORE);
    if !drain(platform, &mut state) {
        return None;
    }
    let taa = taa::owner(platform, manager).filter(|&taa| taa != 0)?;
    let enabled_address = taa.checked_add(taa::ENABLED)?;
    let mut enabled = [0; 1];
    if !platform.read(enabled_address, &mut enabled)
        || taa::clear_main_history(platform, taa).is_none()
        || !taa::write(platform, enabled_address, &[0])
    {
        return None;
    }
    *state = Restore::Bypassing;
    Some(TaaReceipt {
        manager,
        taa,
        enabled: enabled[0],
        trace_frame: 0,
    })
}

pub(crate) fn reset_observations() {
    OBSERVATIONS.store(0, Ordering::Relaxed);
    crate::camera::render::reset_history();
}

pub(crate) fn cleanup_pending() -> bool {
    let platform = &Platform;
    crate::auxiliary::pending() || !drain(platform, &mut lock_or_recover(&RESTORE))
}

#[unsafe(no_mangle)]
extern "C" fn rsf_skyrim_postprocess_prepare(
    call: &HdrCall,
    receipt: &mut TaaReceipt,
    late: &mut rsf_game_sys::rsf_game_render_pass,
) {
    *receipt = TaaReceipt::default();
    let platform = &Platform;
    if !drain(platform, &mut lock_or_recover(&RESTORE)) {
        return;
    }
    let mut reconstructed = false;
    if session::accepting()
        && render_allowed()
        && call.input == 1
        && call.output == 0
        && matches_postprocess(call)
    {
        let host = services();
        // Pre-mutation FG facts must reach the Runtime before SR can write these resources.
        let _ = render_inputs::produce(
            platform,
            call.manager,
            &host,
            true,
            late,
            &mut receipt.trace_frame,
        );
        reconstructed = render_inputs::produce(
            platform,
            call.manager,
            &host,
            false,
            late,
            &mut receipt.trace_frame,
        )
        .unwrap_or(false);
    }
    if session::accepting() {
        let number = OBSERVATIONS.fetch_add(1, Ordering::Relaxed);
        if number < 16 {
            let host = services();
            if host.log.is_some() {
                report_postprocess(platform, call, &host, number);
            }
        }
    }
    if reconstructed {
        let frame = receipt.trace_frame;
        if frame != 0 {
            trace(
                &services(),
                frame,
                "before native TAA history clear and bypass",
            );
        }
        *receipt = bypass(platform, call.manager).unwrap_or_default();
        receipt.trace_frame = frame;
        if frame != 0 {
            trace(
                &services(),
                frame,
                if receipt.taa != 0 {
                    "native TAA bypass applied"
                } else {
                    "native TAA bypass refused"
                },
            );
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn rsf_skyrim_postprocess_restore(receipt: &TaaReceipt) {
    if receipt.taa == 0 {
        return;
    }
    let platform = &Platform;
    if receipt.trace_frame != 0 {
        trace(
            &services(),
            receipt.trace_frame,
            "before native TAA restore",
        );
    }
    let restored = {
        let mut state = lock_or_recover(&RESTORE);
        *state = Restore::Pending(*receipt);
        drain(platform, &mut state)
    };
    if receipt.trace_frame != 0 {
        trace(
            &services(),
            receipt.trace_frame,
            if restored {
                "native TAA restored"
            } else {
                "native TAA restore pending"
            },
        );
    }
    if !restored {
        let mut retained: rsf_game_host_services = unsafe { std::mem::zeroed() };
        unsafe { session::lease(false, &mut retained) };
        platform.log(
            &retained,
            c"Skyrim native TAA restore pending after guarded restore refusal.",
        );
    }
}

#[unsafe(no_mangle)]
extern "C" fn rsf_skyrim_main_scale(caller: usize) -> bool {
    caller
        == Platform.main_module() + crate::discovery::rva(crate::discovery::Site::FinalScaleReturn)
}

#[unsafe(no_mangle)]
extern "C" fn rsf_skyrim_resolved_colour(
    basis: &rsf_game_sys::rsf_game_render_pass,
    caller: usize,
    source: u32,
    dest: u32,
) -> bool {
    use crate::discovery::{Site, rva};
    use crate::render_native::{call_upscale, retain};
    use windows::Win32::Graphics::Direct3D11::{
        ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView,
    };
    use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
    let platform = &Platform;
    let base = platform.main_module();
    let host = services();
    if !session::accepting()
        || host.session_id != basis.session_id
        || dest != 0
        || (caller == 0 && (source != dest || basis.render_rect != basis.output_rect))
        || (caller != 0
            && (caller != base + rva(Site::ScaleDrawReturn) || !matches!(source, 41 | 42)))
        || platform
            .read_u32(base + rva(Site::NativeFrame))
            .map(u64::from)
            != Some(basis.native_frame)
        || platform.read_usize(base + rva(Site::ActiveWindow)) != Some(basis.window_key as usize)
    {
        return false;
    }
    let slot = |addr| platform.read_usize(addr).unwrap_or_default() as *mut std::ffi::c_void;
    let Some(ctx) =
        (unsafe { retain::<ID3D11DeviceContext>(slot(base + rva(Site::ImmediateContext))) })
    else {
        return false;
    };
    let Some(chain) = (unsafe { retain::<IDXGISwapChain>(slot(basis.window_key as usize + 0x18)) })
    else {
        return false;
    };
    let dest_slot = target_slot(base, dest as usize);
    let Some(output) = (unsafe { retain::<ID3D11RenderTargetView>(slot(dest_slot + 0x10)) })
        .and_then(|rtv| unsafe { rtv.GetResource() }.ok())
        .and_then(|resource| resource.cast::<ID3D11Texture2D>().ok())
    else {
        return false;
    };
    let readable = unsafe { retain::<ID3D11Texture2D>(slot(dest_slot + 8)) };
    let input = if caller == 0 {
        Some(output.clone())
    } else {
        unsafe {
            retain::<ID3D11ShaderResourceView>(slot(target_slot(base, source as usize) + 0x18))
        }
        .and_then(|srv| unsafe { srv.GetResource() }.ok())
        .and_then(|resource| resource.cast::<ID3D11Texture2D>().ok())
    };
    let Some(input) = input else { return false };
    let mut pass = *basis;
    pass.pass_key = if caller == 0 {
        rva(Site::ProcessCall)
    } else {
        rva(Site::ScaleDrawReturn)
    } as u64;
    pass.flags |= rsf_game_sys::RSF_GAME_RENDER_RESOLVED_COLOUR;
    pass.swapchain = chain.as_raw();
    pass.color_input = input.as_raw();
    pass.color_output = output.as_raw();
    pass.color_output_readable = readable
        .as_ref()
        .map_or(std::ptr::null_mut(), Interface::as_raw);
    let accepted = unsafe { call_upscale(&host, ctx.as_raw(), &pass) };
    static REPORTED: AtomicU64 = AtomicU64::new(0);
    let bit = 1 << (u32::from(accepted) + 2 * u32::from(caller == 0));
    if REPORTED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        let enabled = platform
            .read_usize(base + rva(Site::TaaManager))
            .and_then(|manager| taa::owner(platform, manager))
            .and_then(|taa| {
                let mut value = [0];
                platform
                    .read(taa.checked_add(taa::ENABLED)?, &mut value)
                    .then_some(value[0])
            });
        platform.log_text(&host, &format!(
            "Skyrim final scale native={} source_rt={source} output_rt={dest} taa_enabled={enabled:?} render={}x{} output={}x{} fsr1={accepted}",
            pass.native_frame, pass.camera.render_width, pass.camera.render_height, pass.camera.output_width, pass.camera.output_height));
    }
    accepted
}

fn describe_target(platform: &Platform, base: usize, index: u32) -> String {
    if base != 0
        && matches!(index, 1 | 7)
        && let Some(texture) = platform.read_usize(target_slot(base, index as usize))
        && texture != 0
    {
        // The synchronous postprocess callback owns these researched slots.
        let texture = ptr::with_exposed_provenance_mut::<std::ffi::c_void>(texture);
        let mut desc = Default::default();
        if let Some(native) = unsafe { ID3D11Texture2D::from_raw_borrowed(&texture) } {
            unsafe { native.GetDesc(&mut desc) };
        }
        return format!(
            "target={index} texture={texture:p} size={}x{} format={} samples={} bind=0x{:x}",
            desc.Width, desc.Height, desc.Format.0, desc.SampleDesc.Count, desc.BindFlags,
        );
    }
    format!("target={index} unavailable")
}

fn report_postprocess(
    platform: &Platform,
    call: &HdrCall,
    host: &rsf_game_host_services,
    number: u64,
) {
    let base = platform.main_module();
    let colour = describe_target(platform, base, call.input);
    let motion = describe_target(platform, base, 7);
    let source = render_source();
    platform.log_text(host, &format!(
        "Skyrim native post-process observation={number} source={source} thread={} manager=0x{:x} input={} output={}; {colour}; motion candidate {motion}",
        thread(), call.manager, call.input, call.output,
    ));
    if number < 4 && base != 0 {
        crate::camera::render::describe_inputs(platform, base, host);
    }
}
