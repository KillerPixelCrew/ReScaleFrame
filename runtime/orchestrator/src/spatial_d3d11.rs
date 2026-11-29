// SPDX-License-Identifier: MIT
//! FSR1 for the D3D11 SR pipeline: the EASU kernel the D3D12 SR path runs (`sr12/easu.hlsl`),
//! compiled for cs_5_0 from the same source and dispatched from the scene colour into the
//! pipeline's private output at the output extent. Sharpening and reinsertion follow it as they
//! follow every backend.
use crate::d3d11_output::SavedBindings;
use crate::graphics_d3d11::{
    GROUP_EDGE, Handle, compute_shader, constant_buffer, describe_source, dispatch_compute,
    prepare_compute, rsf_d3d11_state_restore, rsf_d3d11_state_save, shader_code, source_view,
    target_view,
};
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11ComputeShader, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView,
    ID3D11Texture2D,
};
use windows::core::Interface;

const SOURCE: &[u8] = concat!(
    "#define RSF_EASU_RESOLVED_COLOUR 1\n",
    include_str!("sr12/easu.hlsl")
)
.as_bytes();

fn code() -> Result<Vec<u8>, String> {
    shader_code(
        SOURCE,
        c"sr12/easu.hlsl",
        c"main",
        c"cs_5_0",
        D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
    )
}

// Built and run only through the pipeline's device leaves, which unit tests replace.
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct Spatial {
    shader: ID3D11ComputeShader,
    constants: ID3D11Buffer,
    readable: Option<ID3D11Texture2D>,
}

#[cfg_attr(test, allow(dead_code))]
impl Spatial {
    pub(crate) fn new(device: &ID3D11Device) -> Option<Self> {
        let code = code().ok()?;
        Some(Self {
            shader: compute_shader(device, &code)?,
            // Two extents and the resolved-colour alpha flag, rounded to two CB registers.
            constants: constant_buffer(device, 32, false)?,
            readable: None,
        })
    }

    /// EASU from `source` (render extent, an unjittered frame) into `target` (output extent).
    /// The caller's bindings are restored.
    ///
    /// # Safety
    /// `context` is the immediate context of the device both textures belong to.
    pub(crate) unsafe fn run(
        &mut self,
        context: Handle,
        source: Handle,
        target: Handle,
        [input, output]: [[u32; 2]; 2],
        resolved_colour: bool,
    ) -> bool {
        let Some(immediate) = (unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }) else {
            return false;
        };
        let Ok(device) = (unsafe { immediate.GetDevice() }) else {
            return false;
        };
        let Some(info) = (unsafe { describe_source(device.as_raw(), source) }) else {
            return false;
        };
        let Some(texture) = (unsafe { ID3D11Texture2D::from_raw_borrowed(&target) }) else {
            return false;
        };
        let Some(write) = target_view(&device, texture, 0) else {
            return false;
        };
        let Some(_saved) =
            (unsafe { SavedBindings::new(context, rsf_d3d11_state_save, rsf_d3d11_state_restore) })
        else {
            return false;
        };
        prepare_compute(immediate);
        let Some(input_texture) = (unsafe { ID3D11Texture2D::from_raw_borrowed(&source) }) else {
            return false;
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { input_texture.GetDesc(&mut desc) };
        let source = if desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0 {
            // Native-sized AA may resolve directly into a render-target-only framebuffer.
            // Copy its first mip before binding it as an EASU input.
            if self.readable.as_ref().is_none_or(|texture| {
                let mut previous = D3D11_TEXTURE2D_DESC::default();
                unsafe { texture.GetDesc(&mut previous) };
                (previous.Width, previous.Height, previous.Format)
                    != (desc.Width, desc.Height, desc.Format)
            }) {
                desc.MipLevels = 1;
                desc.ArraySize = 1;
                desc.Usage = D3D11_USAGE_DEFAULT;
                desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                desc.CPUAccessFlags = 0;
                desc.MiscFlags = 0;
                let mut replacement = None;
                if unsafe { device.CreateTexture2D(&desc, None, Some(&mut replacement)) }.is_err() {
                    return false;
                }
                self.readable = replacement;
            }
            let Some(readable) = self.readable.as_ref() else {
                return false;
            };
            unsafe {
                immediate.CopySubresourceRegion(readable, 0, 0, 0, 0, input_texture, 0, None)
            };
            readable.as_raw()
        } else {
            source
        };
        let view = unsafe { source_view(device.as_raw(), source, info.view_format) };
        if view.is_null() {
            return false;
        }
        let view = unsafe { ID3D11ShaderResourceView::from_raw(view) };
        let words = [
            input[0],
            input[1],
            output[0],
            output[1],
            u32::from(resolved_colour),
            0,
            0,
            0,
        ];
        unsafe {
            immediate.UpdateSubresource(&self.constants, 0, None, words.as_ptr().cast(), 0, 0)
        };
        let target: [Handle; 1] = [write.as_raw()];
        dispatch_compute(
            immediate,
            &self.shader,
            &[view.as_raw()],
            &target,
            None,
            output.map(|extent| extent.div_ceil(GROUP_EDGE)),
            true,
            Some(self.constants.as_raw()),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shared_easu_kernel_compiles_for_d3d11() {
        let code = super::code().expect("cs_5_0 bytecode from sr12/easu.hlsl");
        assert_eq!(&code[..4], b"DXBC");
    }
}
