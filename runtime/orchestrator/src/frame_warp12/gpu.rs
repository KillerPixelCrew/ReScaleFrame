// SPDX-License-Identifier: MIT
//! The Direct3D 12 objects of the frame warp and the recording of its passes (warp.hlsl).
use crate::d3d11_d3d12::transition_barrier;
use crate::d3d11_output_platform::rsf_d3d11_output_srv_format;
use crate::d3d12_host::{committed_resource, owned_by, texture_desc};
use crate::sys::{RSF_FRAME_WARP_BUSY, RSF_FRAME_WARP_FAILED, rsf_frame_warp12_frame};
use rsf_shader_compiler::{Compiler, Request, blob_bytes, compile};
use std::ffi::CStr;
use std::mem::ManuallyDrop;
use std::ptr::{self, null_mut};
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const SHADER: &[u8] = include_bytes!("warp.hlsl");

const SLOTS: usize = 6;
const GROUP: u32 = 8;
const DESCRIPTORS: u32 = 9;
const CONSTANT_BYTES: u64 = 512;

pub(super) const SAMPLED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
pub(super) const WRITTEN: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const COPIED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const FILLED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

/// The shader's `Frame`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Constants {
    pub(super) to_source: [[f32; 4]; 4],
    pub(super) to_newest: [[f32; 4]; 4],
    pub(super) to_previous: [[f32; 4]; 4],
    pub(super) previous_to_newest: [[f32; 4]; 4],
    pub(super) band: [[f32; 4]; 2],
    pub(super) previous_band: [[f32; 4]; 2],
    pub(super) output: [f32; 2],
    pub(super) render: [f32; 2],
    pub(super) motion_scale: [f32; 2],
    pub(super) depth: [f32; 2],
    pub(super) attached: f32,
    pub(super) parallax: u32,
    pub(super) unused: [u32; 2],
}

const _: () = assert!(size_of::<Constants>() as u64 <= CONSTANT_BYTES);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) output: [u32; 2],
    pub(super) render: [u32; 2],
    pub(super) format: DXGI_FORMAT,
}

/// The engine's textures, borrowed for the call.
pub(super) struct Inputs<'a> {
    picture: &'a ID3D12Resource,
    picture_state: D3D12_RESOURCE_STATES,
    depth: &'a ID3D12Resource,
    motion: Option<&'a ID3D12Resource>,
}

impl<'a> Inputs<'a> {
    /// `None` where one is of another device, too small or not readable, or where the card does
    /// not write the picture's format from a shader.
    pub(super) unsafe fn of(
        frame: &'a rsf_frame_warp12_frame,
        device: &ID3D12Device,
        shape: &Shape,
    ) -> Option<Self> {
        let fits = |texture: &ID3D12Resource, least: [u32; 2]| {
            let desc = unsafe { texture.GetDesc() };
            owned_by(texture, device.as_raw())
                && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && desc.DepthOrArraySize == 1
                && desc.SampleDesc.Count == 1
                && desc.Width >= u64::from(least[0])
                && desc.Height >= least[1]
                && !desc
                    .Flags
                    .contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        };
        let picture = unsafe { ID3D12Resource::from_raw_borrowed(&frame.picture) }?;
        let depth = unsafe { ID3D12Resource::from_raw_borrowed(&frame.depth) }?;
        let motion = unsafe { ID3D12Resource::from_raw_borrowed(&frame.motion) };
        let size = unsafe { picture.GetDesc() };
        ([size.Width, u64::from(size.Height)] == shape.output.map(u64::from)
            && fits(picture, shape.output)
            && fits(depth, shape.render)
            && motion.is_none_or(|motion| fits(motion, shape.render))
            && writable(device, shape.format))
        .then_some(Self {
            picture,
            picture_state: D3D12_RESOURCE_STATES(frame.picture_state as i32),
            depth,
            motion,
        })
    }
}

fn writable(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: format,
        ..Default::default()
    };
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            ptr::from_mut(&mut support).cast(),
            size_of_val(&support) as u32,
        )
    };
    asked.is_ok()
        && support
            .Support1
            .contains(D3D12_FORMAT_SUPPORT1_SHADER_GATHER)
        && support
            .Support2
            .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
}

/// Written and read by one list after another on one queue, so one of each is enough.
#[derive(Clone)]
pub(super) struct Textures {
    shape: Shape,
    splat: ID3D12Resource,
    field: ID3D12Resource,
    pub(super) depth: ID3D12Resource,
    pub(super) motion: ID3D12Resource,
    picture: ID3D12Resource,
}

struct Pipelines {
    root: ID3D12RootSignature,
    clear: ID3D12PipelineState,
    splat: ID3D12PipelineState,
    resolve: ID3D12PipelineState,
    picture: ID3D12PipelineState,
}

struct Slot {
    heap: ID3D12DescriptorHeap,
    constants: ID3D12Resource,
    /// What its list uses, until it has run.
    textures: Option<Textures>,
    /// The fence's value once it has run.
    until: u64,
}

pub(super) struct Owner {
    pub(super) device: ID3D12Device,
    pipelines: Pipelines,
    textures: Option<Textures>,
    slots: Vec<Slot>,
    fence: ID3D12Fence,
    signalled: u64,
    /// The slot of the last recorded list, until it is submitted.
    open: Option<usize>,
}

// Free-threaded D3D12 objects, behind the caller's mutex.
unsafe impl Send for Owner {}

fn adopt(raw: *mut std::ffi::c_void) -> Option<ID3D12Resource> {
    (!raw.is_null()).then(|| unsafe { ID3D12Resource::from_raw(raw) })
}

fn create_root(device: &ID3D12Device) -> Option<ID3D12RootSignature> {
    let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count,
        OffsetInDescriptorsFromTableStart: at,
        ..Default::default()
    };
    let ranges = [
        range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 4, 0),
        range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 5, 4),
    ];
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: ranges.len() as u32,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR::default(),
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        ..Default::default()
    };
    let mut blob = None;
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }
        .ok()?;
    unsafe { device.CreateRootSignature(0, blob_bytes(blob.as_ref()?)) }.ok()
}

impl Pipelines {
    fn create(device: &ID3D12Device) -> Option<Self> {
        let root = create_root(device)?;
        let compiler = Compiler::system("d3dcompiler_47.dll")?;
        let pipeline = |entry: &'static CStr| {
            let request = Request {
                source: SHADER,
                name: c"FrameWarp12",
                entry,
                target: c"cs_5_0",
                flags: D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            };
            let result = unsafe { compile(compiler.entry()?, request, &[], null_mut()) };
            if result.status < 0 {
                return None;
            }
            let code = result.code?;
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(unsafe {
                    ID3D12RootSignature::from_raw(root.as_raw())
                })),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            };
            unsafe { device.CreateComputePipelineState(&desc) }.ok()
        };
        let [clear, splat, resolve, picture] =
            [c"ClearMain", c"SplatMain", c"ResolveMain", c"PictureMain"].map(pipeline);
        Some(Self {
            clear: clear?,
            splat: splat?,
            resolve: resolve?,
            picture: picture?,
            root,
        })
    }
}

impl Textures {
    fn create(device: &ID3D12Device, shape: Shape) -> Option<Self> {
        let make = |size: [u32; 2], format| {
            let mut desc = texture_desc(size[0], size[1], format);
            desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            adopt(committed_resource(
                device,
                D3D12_HEAP_TYPE_DEFAULT,
                &desc,
                WRITTEN,
            ))
        };
        Some(Self {
            shape,
            splat: make(shape.render, DXGI_FORMAT_R32_UINT)?,
            field: make(shape.render, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            depth: make(shape.render, DXGI_FORMAT_R32_FLOAT)?,
            motion: make(shape.render, DXGI_FORMAT_R16G16_FLOAT)?,
            picture: make(shape.output, shape.format)?,
        })
    }
}

impl Slot {
    fn create(device: &ID3D12Device) -> Option<Self> {
        let heap = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: DESCRIPTORS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: CONSTANT_BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        Some(Self {
            heap: unsafe { device.CreateDescriptorHeap(&heap) }.ok()?,
            constants: adopt(committed_resource(
                device,
                D3D12_HEAP_TYPE_UPLOAD,
                &buffer,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            ))?,
            textures: None,
            until: 0,
        })
    }

    fn write_constants(&self, constants: &Constants) -> Option<()> {
        let mut to = null_mut();
        let unread = D3D12_RANGE { Begin: 0, End: 0 };
        unsafe {
            self.constants.Map(0, Some(&unread), Some(&mut to)).ok()?;
            to.cast::<Constants>().write(*constants);
            self.constants.Unmap(0, None);
        }
        Some(())
    }

    fn write_views(&self, device: &ID3D12Device, inputs: &Inputs, textures: &Textures) {
        let mut at = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        let step = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        } as usize;
        let picture = textures.shape.format;
        let wide = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let format_of = |texture: &ID3D12Resource| {
            let format = unsafe { texture.GetDesc() }.Format;
            DXGI_FORMAT(rsf_d3d11_output_srv_format(format.0 as u32) as i32)
        };
        let motion = inputs.motion.map_or(DXGI_FORMAT_R16G16_FLOAT, format_of);
        for (texture, format) in [
            (Some(inputs.picture), picture),
            (Some(inputs.depth), format_of(inputs.depth)),
            (inputs.motion, motion),
            (Some(&textures.field), wide),
        ] {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            unsafe { device.CreateShaderResourceView(texture, Some(&desc), at) };
            at.ptr += step;
        }
        for (texture, format) in [
            (&textures.splat, DXGI_FORMAT_R32_UINT),
            (&textures.field, wide),
            (&textures.depth, DXGI_FORMAT_R32_FLOAT),
            (&textures.motion, DXGI_FORMAT_R16G16_FLOAT),
            (&textures.picture, picture),
        ] {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            unsafe {
                device.CreateUnorderedAccessView(texture, None::<&ID3D12Resource>, Some(&desc), at);
            }
            at.ptr += step;
        }
    }
}

/// What was written to `resource` is there for the next dispatch.
fn written(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // Borrowed for the call; ManuallyDrop keeps the reference count as it is.
                pResource: ManuallyDrop::new(Some(unsafe {
                    ID3D12Resource::from_raw(resource.as_raw())
                })),
            }),
        },
        ..Default::default()
    }
}

impl Owner {
    pub(super) fn create(device: ID3D12Device) -> Option<Self> {
        Some(Self {
            pipelines: Pipelines::create(&device)?,
            fence: unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?,
            textures: None,
            slots: Vec::new(),
            signalled: 0,
            open: None,
            device,
        })
    }

    /// A slot whose list has run.
    fn slot(&mut self) -> Result<usize, u32> {
        let done = unsafe { self.fence.GetCompletedValue() };
        if let Some(index) = self.slots.iter().position(|slot| slot.until <= done) {
            self.slots[index].textures = None;
            return Ok(index);
        }
        if self.slots.len() == SLOTS {
            return Err(RSF_FRAME_WARP_BUSY);
        }
        self.slots
            .push(Slot::create(&self.device).ok_or(RSF_FRAME_WARP_FAILED)?);
        Ok(self.slots.len() - 1)
    }

    /// Records the warp. With `generate` the new view's depth and motion are written too and left
    /// readable; the caller gives them back.
    pub(super) fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        inputs: &Inputs,
        shape: Shape,
        constants: &Constants,
        generate: bool,
    ) -> Result<Textures, u32> {
        let index = self.slot()?;
        if self
            .textures
            .as_ref()
            .is_none_or(|made| made.shape != shape)
        {
            // Lists on their way hold the old ones in their slots.
            self.textures = None;
            self.textures =
                Some(Textures::create(&self.device, shape).ok_or(RSF_FRAME_WARP_FAILED)?);
        }
        let textures = self.textures.clone().ok_or(RSF_FRAME_WARP_FAILED)?;
        let slot = &mut self.slots[index];
        slot.write_constants(constants)
            .ok_or(RSF_FRAME_WARP_FAILED)?;
        slot.write_views(&self.device, inputs, &textures);
        slot.textures = Some(textures.clone());
        // Out of use until it is submitted: nobody else knows when the list has run.
        slot.until = u64::MAX;
        self.open = Some(index);
        self.passes(
            list,
            &self.slots[index],
            inputs,
            &textures,
            constants.parallax != 0,
            generate,
        );
        Ok(textures)
    }

    fn passes(
        &self,
        list: &ID3D12GraphicsCommandList,
        slot: &Slot,
        inputs: &Inputs,
        textures: &Textures,
        parallax: bool,
        generate: bool,
    ) {
        let run = |pipeline: &ID3D12PipelineState, size: [u32; 2]| unsafe {
            list.SetPipelineState(pipeline);
            list.Dispatch(size[0].div_ceil(GROUP), size[1].div_ceil(GROUP), 1);
        };
        let barriers = |barriers: &[D3D12_RESOURCE_BARRIER]| unsafe {
            list.ResourceBarrier(barriers);
        };
        let Shape { output, render, .. } = textures.shape;
        if inputs.picture_state != SAMPLED {
            barriers(&[transition_barrier(
                inputs.picture,
                inputs.picture_state,
                SAMPLED,
            )]);
        }
        unsafe {
            list.SetDescriptorHeaps(&[Some(slot.heap.clone())]);
            list.SetComputeRootSignature(&self.pipelines.root);
            list.SetComputeRootDescriptorTable(0, slot.heap.GetGPUDescriptorHandleForHeapStart());
            list.SetComputeRootConstantBufferView(1, slot.constants.GetGPUVirtualAddress());
        }
        if parallax {
            run(&self.pipelines.clear, render);
            barriers(&[written(&textures.splat)]);
            run(&self.pipelines.splat, render);
            barriers(&[written(&textures.splat)]);
        }
        if parallax || generate {
            run(&self.pipelines.resolve, render);
        }
        if parallax {
            barriers(&[transition_barrier(&textures.field, WRITTEN, SAMPLED)]);
        }
        run(&self.pipelines.picture, output);
        barriers(&[
            transition_barrier(&textures.picture, WRITTEN, COPIED),
            transition_barrier(inputs.picture, SAMPLED, FILLED),
        ]);
        unsafe { list.CopyResource(inputs.picture, &textures.picture) };
        barriers(&[transition_barrier(&textures.picture, COPIED, WRITTEN)]);
        if inputs.picture_state != FILLED {
            barriers(&[transition_barrier(
                inputs.picture,
                FILLED,
                inputs.picture_state,
            )]);
        }
        if parallax {
            barriers(&[transition_barrier(&textures.field, SAMPLED, WRITTEN)]);
        }
        if generate {
            barriers(&[
                transition_barrier(&textures.depth, WRITTEN, SAMPLED),
                transition_barrier(&textures.motion, WRITTEN, SAMPLED),
            ]);
        }
    }

    pub(super) fn submitted(&mut self, queue: &ID3D12CommandQueue) {
        let Some(index) = self.open.take() else {
            return;
        };
        let value = self.signalled + 1;
        if unsafe { queue.Signal(&self.fence, value) }.is_ok() {
            self.signalled = value;
            self.slots[index].until = value;
        }
    }
}
