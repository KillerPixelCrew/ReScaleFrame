// SPDX-License-Identifier: MIT
//! The textures a separate provider works on and the two passes around it (passes.hlsl).
use crate::d3d11_d3d12::transition_barrier;
use crate::d3d11_output_platform::srv_format;
use crate::d3d12_host::{committed_resource, texture_desc};
use crate::sys::{
    RSF_RR_INPUT_DIFFUSE, RSF_RR_INPUT_SPECULAR, RSF_SR12_COMMAND_SLOTS, rsf_rr12_frame,
};
use rsf_shader_compiler::{Compiler, Request, blob_bytes, compile};
use std::ffi::{CStr, c_void};
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const SHADER: &[u8] = include_bytes!("passes.hlsl");
const GROUP: u32 = 8;
const READS: usize = 12;
const WRITES: usize = 9;
const VIEWS: usize = READS + WRITES;
const CONSTANT_BYTES: u64 = 256;

const SAMPLED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITTEN: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

/// The shader's `Frame`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Constants {
    pub(super) clip_to_previous: [f32; 16],
    pub(super) extent: [u32; 2],
    pub(super) motion_to_uv: [f32; 2],
    pub(super) jitter: [f32; 2],
    pub(super) jitter_change: [f32; 2],
    pub(super) projection: [f32; 4],
    pub(super) metres: f32,
    pub(super) depth_bound: f32,
    pub(super) radiance_in: f32,
    pub(super) radiance_out: f32,
    pub(super) flags: u32,
    pub(super) unused: [u32; 3],
}
const _: () = assert!(size_of::<Constants>() as u64 <= CONSTANT_BYTES);

pub(super) const HAS_DIFFUSE: u32 = 1;
pub(super) const HAS_SPECULAR: u32 = 2;
pub(super) const DIFFUSE_HAS_ALBEDO: u32 = 4;
pub(super) const SPECULAR_HAS_ALBEDO: u32 = 8;
pub(super) const DIFFUSE_DISTANCE_IN_ALPHA: u32 = 16;
pub(super) const SPECULAR_DISTANCE_IN_ALPHA: u32 = 32;
pub(super) const ROUGHNESS_IN_NORMALS: u32 = 64;
pub(super) const TRANSPARENCY: u32 = 128;
pub(super) const MOTION_WHOLE: u32 = 256;
pub(super) const MOTION_JITTERED: u32 = 512;
pub(super) const MOTION_DEPTH: u32 = 1024;
pub(super) const HISTORY: u32 = 2048;

struct Texture {
    resource: ID3D12Resource,
    format: DXGI_FORMAT,
}

impl Texture {
    fn create(
        device: &ID3D12Device,
        extent: [u32; 2],
        format: DXGI_FORMAT,
        state: D3D12_RESOURCE_STATES,
    ) -> Option<Self> {
        let mut desc = texture_desc(extent[0], extent[1], format);
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let raw = committed_resource(device, D3D12_HEAP_TYPE_DEFAULT, &desc, state);
        (!raw.is_null()).then(|| Self {
            resource: unsafe { ID3D12Resource::from_raw(raw) },
            format,
        })
    }

    fn raw(&self) -> *mut c_void {
        self.resource.as_raw()
    }
}

/// A radiance signal: its albedo, with its noise and without.
struct Signal {
    albedo: Texture,
    noisy: Texture,
    clean: Texture,
}

struct Slot {
    heap: ID3D12DescriptorHeap,
    constants: ID3D12Resource,
}

/// Made for one extent and one set of signals. What was recorded with it has run before it goes.
pub(super) struct Passes {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    prepare: ID3D12PipelineState,
    finish: ID3D12PipelineState,
    /// This frame's and the last one's; `current` says which is which.
    depth: [Texture; 2],
    current: usize,
    motion: Texture,
    normals: Texture,
    signals: [Option<Signal>; 2],
    slots: Vec<Slot>,
}

// Free-threaded D3D12 objects, behind the context's lock.
unsafe impl Send for Passes {}

fn root_signature(device: &ID3D12Device) -> Option<ID3D12RootSignature> {
    let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count as u32,
        OffsetInDescriptorsFromTableStart: at as u32,
        ..Default::default()
    };
    let ranges = [
        range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, READS, 0),
        range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, WRITES, READS),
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
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        ..Default::default()
    };
    let mut blob = None;
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }
        .ok()?;
    unsafe { device.CreateRootSignature(0, blob_bytes(blob.as_ref()?)) }.ok()
}

fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    compiler: &Compiler,
    entry: &'static CStr,
) -> Option<ID3D12PipelineState> {
    let request = Request {
        source: SHADER,
        name: c"RayReconstruction12",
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
        // Borrowed for the call.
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
}

impl Slot {
    fn create(device: &ID3D12Device) -> Option<Self> {
        let heap = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            // One table for each of the two passes.
            NumDescriptors: 2 * VIEWS as u32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let mut buffer = texture_desc(CONSTANT_BYTES as u32, 1, DXGI_FORMAT_UNKNOWN);
        buffer.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        buffer.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        let constants = committed_resource(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            &buffer,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        if constants.is_null() {
            return None;
        }
        Some(Self {
            constants: unsafe { ID3D12Resource::from_raw(constants) },
            heap: unsafe { device.CreateDescriptorHeap(&heap) }.ok()?,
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
}

/// The textures of the two passes, in register order. `None` reads zero and drops what is written.
type Reads<'a> = [Option<(&'a ID3D12Resource, DXGI_FORMAT)>; READS];
type Writes<'a> = [Option<(&'a ID3D12Resource, DXGI_FORMAT)>; WRITES];

/// An engine's texture, lent with the frame, and how a shader sees it.
fn lent(texture: &*mut c_void) -> Option<(&ID3D12Resource, DXGI_FORMAT)> {
    let texture = unsafe { ID3D12Resource::from_raw_borrowed(texture) }?;
    Some((texture, srv_format(unsafe { texture.GetDesc() }.Format)))
}

fn own(texture: &Texture) -> (&ID3D12Resource, DXGI_FORMAT) {
    (&texture.resource, texture.format)
}

impl Passes {
    pub(super) fn create(device: &ID3D12Device, extent: [u32; 2], signals: u32) -> Option<Self> {
        let root = root_signature(device)?;
        let compiler = Compiler::system("d3dcompiler_47.dll")?;
        let make = |format| Texture::create(device, extent, format, WRITTEN);
        // Formats of AMD's sample: denoiserconfig.json and gbufferrendermodule.json.
        let signal = |bit: u32| -> Option<Option<Signal>> {
            if signals & bit == 0 {
                return Some(None);
            }
            Some(Some(Signal {
                albedo: make(DXGI_FORMAT_R10G10B10A2_UNORM)?,
                noisy: make(DXGI_FORMAT_R16G16B16A16_FLOAT)?,
                clean: make(DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            }))
        };
        Some(Self {
            prepare: pipeline(device, &root, &compiler, c"PrepareMain")?,
            finish: pipeline(device, &root, &compiler, c"FinishMain")?,
            depth: [
                Texture::create(device, extent, DXGI_FORMAT_R32_FLOAT, SAMPLED)?,
                Texture::create(device, extent, DXGI_FORMAT_R32_FLOAT, SAMPLED)?,
            ],
            current: 0,
            motion: make(DXGI_FORMAT_R16G16B16A16_FLOAT)?,
            normals: make(DXGI_FORMAT_R10G10B10A2_UNORM)?,
            signals: [
                signal(RSF_RR_INPUT_DIFFUSE)?,
                signal(RSF_RR_INPUT_SPECULAR)?,
            ],
            slots: (0..RSF_SR12_COMMAND_SLOTS)
                .map(|_| Slot::create(device))
                .collect::<Option<_>>()?,
            root,
            device: device.clone(),
        })
    }

    pub(super) fn linear_depth(&self) -> *mut c_void {
        self.depth[self.current].raw()
    }

    pub(super) fn motion(&self) -> *mut c_void {
        self.motion.raw()
    }

    pub(super) fn normals(&self) -> *mut c_void {
        self.normals.raw()
    }

    /// Diffuse, then specular; null without that signal.
    pub(super) fn albedos(&self) -> [*mut c_void; 2] {
        self.signals
            .each_ref()
            .map(|signal| signal.as_ref().map_or(null_mut(), |it| it.albedo.raw()))
    }

    /// With noise and without, of diffuse, then specular.
    pub(super) fn radiance(&self) -> [[*mut c_void; 2]; 2] {
        self.signals.each_ref().map(|signal| {
            signal
                .as_ref()
                .map_or([null_mut(); 2], |it| [it.noisy.raw(), it.clean.raw()])
        })
    }

    fn write_views(&self, slot: &Slot, table: usize, reads: &Reads<'_>, writes: &Writes<'_>) {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let step = unsafe { self.device.GetDescriptorHandleIncrementSize(kind) } as usize;
        let mut at = unsafe { slot.heap.GetCPUDescriptorHandleForHeapStart() };
        at.ptr += table * VIEWS * step;
        for read in reads {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: read.map_or(DXGI_FORMAT_R16G16B16A16_FLOAT, |(_, format)| format),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            let texture = read.map(|(texture, _)| texture);
            unsafe {
                self.device
                    .CreateShaderResourceView(texture, Some(&desc), at)
            };
            at.ptr += step;
        }
        for write in writes {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: write.map_or(DXGI_FORMAT_R16G16B16A16_FLOAT, |(_, format)| format),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let texture = write.map(|(texture, _)| texture);
            unsafe {
                self.device.CreateUnorderedAccessView(
                    texture,
                    None::<&ID3D12Resource>,
                    Some(&desc),
                    at,
                );
            }
            at.ptr += step;
        }
    }

    fn run(
        &self,
        list: &ID3D12GraphicsCommandList,
        slot: &Slot,
        table: usize,
        pipeline: &ID3D12PipelineState,
        extent: [u32; 2],
    ) {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        unsafe {
            let step = self.device.GetDescriptorHandleIncrementSize(kind) as u64;
            let mut views = slot.heap.GetGPUDescriptorHandleForHeapStart();
            views.ptr += (table * VIEWS) as u64 * step;
            list.SetDescriptorHeaps(&[Some(slot.heap.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetComputeRootDescriptorTable(0, views);
            list.SetComputeRootConstantBufferView(1, slot.constants.GetGPUVirtualAddress());
            list.SetPipelineState(pipeline);
            list.Dispatch(extent[0].div_ceil(GROUP), extent[1].div_ceil(GROUP), 1);
        }
    }

    /// What the provider reads, in the order it is written.
    fn inputs(&self) -> Vec<&ID3D12Resource> {
        [&self.motion, &self.normals]
            .into_iter()
            .chain(
                self.signals
                    .iter()
                    .flatten()
                    .flat_map(|signal| [&signal.albedo, &signal.noisy]),
            )
            .map(|texture| &texture.resource)
            .collect()
    }

    fn turn(list: &ID3D12GraphicsCommandList, textures: &[&ID3D12Resource], back: bool) {
        let (from, to) = if back {
            (SAMPLED, WRITTEN)
        } else {
            (WRITTEN, SAMPLED)
        };
        let barriers: Vec<_> = textures
            .iter()
            .map(|texture| transition_barrier(texture, from, to))
            .collect();
        unsafe { list.ResourceBarrier(&barriers) };
    }

    /// Writes the provider's inputs and leaves them in NON_PIXEL_SHADER_RESOURCE, its outputs in
    /// UNORDERED_ACCESS.
    pub(super) fn prepare(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        slot: usize,
        frame: &rsf_rr12_frame,
        constants: &Constants,
    ) -> Option<()> {
        let slot = &self.slots[slot];
        slot.write_constants(constants)?;
        self.current ^= 1;
        let (depth, before) = (&self.depth[self.current], &self.depth[self.current ^ 1]);
        let [diffuse, specular] = self.signals.each_ref().map(Option::as_ref);
        let reads = [
            lent(&frame.depth),
            lent(&frame.motion),
            lent(&frame.normals),
            lent(&frame.roughness),
            diffuse.and_then(|_| lent(&frame.diffuse_albedo)),
            specular.and_then(|_| lent(&frame.specular_albedo)),
            diffuse.and_then(|_| lent(&frame.diffuse)),
            specular.and_then(|_| lent(&frame.specular)),
            diffuse.and_then(|_| lent(&frame.diffuse_distance)),
            specular.and_then(|_| lent(&frame.specular_distance)),
            lent(&frame.transparency),
            Some(own(before)),
        ];
        let writes = [
            Some(own(depth)),
            Some(own(&self.motion)),
            Some(own(&self.normals)),
            diffuse.map(|it| own(&it.albedo)),
            specular.map(|it| own(&it.albedo)),
            diffuse.map(|it| own(&it.noisy)),
            specular.map(|it| own(&it.noisy)),
            diffuse.map(|it| own(&it.clean)),
            specular.map(|it| own(&it.clean)),
        ];
        self.write_views(slot, 0, &reads, &writes);
        Self::turn(list, &[&depth.resource], true);
        self.run(list, slot, 0, &self.prepare, constants.extent);
        let mut inputs = self.inputs();
        inputs.push(&depth.resource);
        Self::turn(list, &inputs, false);
        // The outputs were cleared; the provider's first dispatch writes them again.
        let cleared: Vec<_> = self
            .cleaned()
            .iter()
            .map(|texture| written(texture))
            .collect();
        unsafe { list.ResourceBarrier(&cleared) };
        Some(())
    }

    fn cleaned(&self) -> Vec<&ID3D12Resource> {
        self.signals
            .iter()
            .flatten()
            .map(|signal| &signal.clean.resource)
            .collect()
    }

    /// Writes the engine's outputs from the provider's, and gives every texture back its state.
    pub(super) fn finish(
        &self,
        list: &ID3D12GraphicsCommandList,
        slot: usize,
        frame: &rsf_rr12_frame,
        extent: [u32; 2],
    ) {
        let slot = &self.slots[slot];
        let [diffuse, specular] = self.signals.each_ref().map(Option::as_ref);
        let mut reads: Reads<'_> = [None; READS];
        reads[0] = diffuse.map(|it| own(&it.clean));
        reads[1] = specular.map(|it| own(&it.clean));
        reads[4] = diffuse.and_then(|_| lent(&frame.diffuse_albedo));
        reads[5] = specular.and_then(|_| lent(&frame.specular_albedo));
        let mut writes: Writes<'_> = [None; WRITES];
        writes[0] = diffuse.and_then(|_| lent(&frame.diffuse_output));
        writes[1] = specular.and_then(|_| lent(&frame.specular_output));
        self.write_views(slot, 1, &reads, &writes);
        let cleaned = self.cleaned();
        Self::turn(list, &cleaned, false);
        self.run(list, slot, 1, &self.finish, extent);
        self.give_back(list, true);
    }

    /// The states the next frame expects. `cleaned`: the outputs are readable.
    pub(super) fn give_back(&self, list: &ID3D12GraphicsCommandList, cleaned: bool) {
        let mut textures = self.inputs();
        if cleaned {
            textures.extend(self.cleaned());
        }
        Self::turn(list, &textures, true);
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
