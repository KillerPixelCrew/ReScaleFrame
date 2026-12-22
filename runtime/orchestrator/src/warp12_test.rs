// SPDX-License-Identifier: MIT
//! Direct3D 12 on Windows' software adapter for the unit tests that run passes.
use std::sync::Once;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};

/// A device with the debug layer, where Windows has it. The layer is switched on once: doing it
/// again removes the devices other tests are using.
pub(crate) fn device() -> ID3D12Device {
    static LAYER: Once = Once::new();
    LAYER.call_once(|| {
        let mut debug: Option<ID3D12Debug> = None;
        if unsafe { D3D12GetDebugInterface(&mut debug) }.is_ok() {
            unsafe { debug.unwrap().EnableDebugLayer() };
        }
    });
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
        let adapter: IDXGIAdapter1 = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
        device.unwrap()
    }
}
