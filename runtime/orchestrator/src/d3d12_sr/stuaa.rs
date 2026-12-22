// SPDX-License-Identifier: MIT
//! STUAA (`crate::stuaa`) behind the provider table the vendors are behind.
use super::*;
use crate::stuaa::Stuaa;
use crate::sys::{
    RSF_API_D3D12, RSF_BACKEND_ABI_VERSION, rsf_backend_caps as Caps,
    rsf_backend_probe_desc as Probe, rsf_sr_provider as Provider,
};
use rsf_game_sys::backend_result::ABI_MISMATCH;

unsafe extern "C" fn probe(desc: *const Probe, caps: *mut Caps) -> i32 {
    let Some(desc) = (unsafe { crate::sr_session::checked(desc) }) else {
        return INVALID_ARGUMENT;
    };
    if !unsafe { crate::sr_session::has_capacity(caps) } {
        return INVALID_ARGUMENT;
    }
    if desc.abi_version != RSF_BACKEND_ABI_VERSION {
        return ABI_MISMATCH;
    }
    unsafe {
        let size = (&raw const (*caps).struct_size).read();
        // Integer flags and nullable pointers.
        let mut result: Caps = std::mem::zeroed();
        result.struct_size = size;
        result.name = c"STUAA".as_ptr();
        result.available = 1;
        result.sr_apis = RSF_API_D3D12;
        result.supported_lifetimes = 1; // Only Now
        caps.write(result);
    }
    OK
}

unsafe extern "C" fn open(desc: *const Open, out: *mut Raw) -> i32 {
    match unsafe { legacy::validate_open(desc, out) } {
        Ok(desc) => open_session(desc, out, |_| {
            let owner = Box::new(Stuaa::open(desc)?);
            Ok((Backend::Stuaa(owner), Version::new(1, b"STUAA 1")))
        }),
        Err(result) => result,
    }
}

/// The ratios the vendors use, so that a change of upscaler does not change the render size.
pub(super) unsafe fn plan(output: &Extent, quality: u32, width: *mut u32, height: *mut u32) -> i32 {
    let [w, h] = crate::fsr1::plan(*output, quality);
    unsafe {
        width.write(w);
        height.write(h);
    }
    OK
}

pub(crate) fn provider() -> *const Provider {
    static PROVIDER: Provider = Provider {
        struct_size: size_of::<Provider>() as u32,
        probe: Some(probe),
        open: Some(open),
        plan: Some(rsf_core_d3d12_sr_provider_plan),
        evaluate: Some(rsf_core_d3d12_sr_provider_evaluate),
        release_resources: Some(rsf_core_d3d12_sr_provider_release),
        close: Some(rsf_core_d3d12_sr_provider_close),
        get_version: Some(rsf_core_d3d12_sr_provider_version),
    };
    &PROVIDER
}
