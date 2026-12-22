// SPDX-License-Identifier: MIT
//! The device, its textures and one list at a time.
use std::ffi::{CStr, c_void};
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCOMPILE_OPTIMIZATION_LEVEL3;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
pub const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
pub const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
pub const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
/// Sixty seconds for one list; what takes longer is stuck.
const PATIENCE: u32 = 60_000;
const VIEWS: usize = 14;
const READS: usize = 2;

pub struct Texture {
    pub resource: ID3D12Resource,
    pub format: DXGI_FORMAT,
    pub size: [u32; 2],
    state: D3D12_RESOURCE_STATES,
}

impl Texture {
    pub fn raw(&self) -> *mut c_void {
        self.resource.as_raw()
    }
}

pub struct Gpu {
    pub device: ID3D12Device,
    pub card: String,
    pub driver: String,
    pub vendor: u32,
    pub list: ID3D12GraphicsCommandList,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    fence: ID3D12Fence,
    signalled: u64,
    root: ID3D12RootSignature,
    heap: ID3D12DescriptorHeap,
    heap_at: u32,
    times: ID3D12QueryHeap,
    times_back: ID3D12Resource,
    tick: f64,
}

const HEAP: u32 = 4096;

fn lent(resource: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    ManuallyDrop::new(Some(unsafe { ID3D12Resource::from_raw(resource.as_raw()) }))
}

fn buffer(device: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE) -> Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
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
    committed(device, &desc, heap, TO)
}

fn committed(
    device: &ID3D12Device,
    desc: &D3D12_RESOURCE_DESC,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut resource = None;
    unsafe {
        device.CreateCommittedResource(
            &properties,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &mut resource,
        )
    }?;
    Ok(resource.ok_or("no resource")?)
}

fn root(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let range = |kind, count: usize, at: usize| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count as u32,
        OffsetInDescriptorsFromTableStart: at as u32,
        ..Default::default()
    };
    let ranges = [
        range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, READS, 0),
        range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, VIEWS - READS, READS),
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
            ..Default::default()
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        ..Default::default()
    };
    let mut blob = None;
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }?;
    let blob = blob.ok_or("no root signature")?;
    Ok(unsafe { device.CreateRootSignature(0, rsf_shader_compiler::blob_bytes(&blob)) }?)
}

pub fn half(bits: u16) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15, i32::from((bits >> 10) & 31), bits & 1023);
    let value = match exponent {
        0 => f32::from(fraction) * 2f32.powi(-24),
        31 => {
            return if fraction == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            };
        }
        _ => (1.0 + f32::from(fraction) / 1024.0) * 2f32.powi(exponent - 15),
    };
    if sign == 0 { value } else { -value }
}

impl Gpu {
    pub fn open(software: bool, layer: bool) -> Result<Self> {
        unsafe {
            if layer {
                let mut debug: Option<ID3D12Debug> = None;
                D3D12GetDebugInterface(&mut debug)?;
                debug.ok_or("no debug layer")?.EnableDebugLayer();
            }
            let factory: IDXGIFactory6 = CreateDXGIFactory1()?;
            let adapter: IDXGIAdapter1 = if software {
                factory.EnumWarpAdapter()?
            } else {
                factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)?
            };
            let desc = adapter.GetDesc1()?;
            let length = desc.Description.iter().position(|&unit| unit == 0);
            let card = String::from_utf16_lossy(&desc.Description[..length.unwrap_or(128)]);
            let version = adapter
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .unwrap_or(0);
            let part = |at: u32| (version >> at) & 0xffff;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
            let device = device.ok_or("no device")?;
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: kind,
                    ..Default::default()
                })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let mut times = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: 8,
                    NodeMask: 0,
                },
                &mut times,
            )?;
            Ok(Self {
                card,
                driver: format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0)),
                vendor: desc.VendorId,
                list: device.CreateCommandList(0, kind, &allocator, None)?,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                signalled: 0,
                root: root(&device)?,
                heap: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: HEAP,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                heap_at: 0,
                times: times.ok_or("no query heap")?,
                times_back: buffer(&device, 64, D3D12_HEAP_TYPE_READBACK)?,
                tick: 1000.0 / queue.GetTimestampFrequency()? as f64,
                queue,
                allocator,
                device,
            })
        }
    }

    pub fn texture(&self, size: [u32; 2], format: DXGI_FORMAT) -> Result<Texture> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        Ok(Texture {
            resource: committed(&self.device, &desc, D3D12_HEAP_TYPE_DEFAULT, WRITE)?,
            format,
            size,
            state: WRITE,
        })
    }

    pub fn pipeline(&self, source: &[u8], entry: &CStr) -> Result<ID3D12PipelineState> {
        let code = rsf_shader_compiler::compile_system_checked(rsf_shader_compiler::Request {
            source,
            name: c"scene",
            entry,
            target: c"cs_5_0",
            flags: D3DCOMPILE_OPTIMIZATION_LEVEL3,
        })
        .map_err(|error| format!("{entry:?}: {error:?}"))?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(unsafe {
                ID3D12RootSignature::from_raw(self.root.as_raw())
            })),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        Ok(unsafe { self.device.CreateComputePipelineState(&desc) }?)
    }

    pub fn constants(&self, bytes: &[u8]) -> Result<ID3D12Resource> {
        let desc_bytes = (bytes.len() as u64).next_multiple_of(256);
        let resource = {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: desc_bytes,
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
            let state = D3D12_RESOURCE_STATE_GENERIC_READ;
            committed(&self.device, &desc, D3D12_HEAP_TYPE_UPLOAD, state)?
        };
        unsafe {
            let mut to = null_mut();
            resource.Map(0, None, Some(&mut to))?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
            resource.Unmap(0, None);
        }
        Ok(resource)
    }

    pub fn state(&self, texture: &mut Texture, state: D3D12_RESOURCE_STATES) {
        let barrier = if texture.state == state {
            if state != WRITE {
                return;
            }
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                        pResource: lent(&texture.resource),
                    }),
                },
                ..Default::default()
            }
        } else {
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: lent(&texture.resource),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: texture.state,
                        StateAfter: state,
                    }),
                },
                ..Default::default()
            }
        };
        unsafe { self.list.ResourceBarrier(&[barrier]) };
        texture.state = state;
    }

    /// Records one pass. The textures are in the states their registers need.
    pub fn dispatch(
        &mut self,
        pipeline: &ID3D12PipelineState,
        constants: &ID3D12Resource,
        reads: [Option<&Texture>; READS],
        writes: [Option<&Texture>; VIEWS - READS],
        size: [u32; 2],
    ) {
        if self.heap_at + VIEWS as u32 > HEAP {
            self.heap_at = 0;
        }
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        unsafe {
            let step = self.device.GetDescriptorHandleIncrementSize(kind);
            let mut cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            let mut gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            cpu.ptr += (self.heap_at * step) as usize;
            gpu.ptr += u64::from(self.heap_at * step);
            self.heap_at += VIEWS as u32;
            for read in reads {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: read.map_or(DXGI_FORMAT_R8_UNORM, |it| it.format),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                self.device
                    .CreateShaderResourceView(read.map(|it| &it.resource), Some(&desc), cpu);
                cpu.ptr += step as usize;
            }
            for write in writes {
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: write.map_or(DXGI_FORMAT_R8_UNORM, |it| it.format),
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                self.device.CreateUnorderedAccessView(
                    write.map(|it| &it.resource),
                    None::<&ID3D12Resource>,
                    Some(&desc),
                    cpu,
                );
                cpu.ptr += step as usize;
            }
            self.list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            self.list.SetComputeRootSignature(&self.root);
            self.list.SetComputeRootDescriptorTable(0, gpu);
            self.list
                .SetComputeRootConstantBufferView(1, constants.GetGPUVirtualAddress());
            self.list.SetPipelineState(pipeline);
            self.list
                .Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
    }

    pub fn stamp(&self, index: u32) {
        let kind = D3D12_QUERY_TYPE_TIMESTAMP;
        unsafe { self.list.EndQuery(&self.times, kind, index) };
    }

    /// Milliseconds from stamp 0 to 1 and from 2 to 3 of the list that ran last.
    pub fn times(&self) -> Result<[f64; 2]> {
        let mut at = null_mut();
        unsafe {
            self.times_back.Map(0, None, Some(&mut at))?;
            let t = at.cast::<[u64; 4]>().read();
            self.times_back.Unmap(0, None);
            Ok([t[1].saturating_sub(t[0]), t[3].saturating_sub(t[2])]
                .map(|ticks| ticks as f64 * self.tick))
        }
    }

    pub fn resolve_times(&self) {
        let kind = D3D12_QUERY_TYPE_TIMESTAMP;
        unsafe {
            self.list
                .ResolveQueryData(&self.times, kind, 0, 4, &self.times_back, 0)
        };
    }

    /// Runs the list and waits for it.
    pub fn run(&mut self) -> Result<()> {
        unsafe {
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.signalled += 1;
            self.queue.Signal(&self.fence, self.signalled)?;
            let event = CreateEventW(None, false, false, None)?;
            self.fence.SetEventOnCompletion(self.signalled, event)?;
            let waited = WaitForSingleObject(event, PATIENCE);
            CloseHandle(event)?;
            self.device.GetDeviceRemovedReason()?;
            if waited != WAIT_OBJECT_0 {
                return Err("the card did not finish a list within a minute".into());
            }
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
        }
        Ok(())
    }

    /// The texels of a texture with four channels. Runs the list.
    pub fn read(&mut self, texture: &mut Texture) -> Result<Vec<[f32; 4]>> {
        let state = texture.state;
        let wide = texture.format == DXGI_FORMAT_R32G32B32A32_FLOAT;
        let texel = if wide { 16 } else { 8 };
        let [width, height] = texture.size;
        let row = (width * texel).next_multiple_of(256);
        let back = buffer(
            &self.device,
            u64::from(row) * u64::from(height),
            D3D12_HEAP_TYPE_READBACK,
        )?;
        self.state(texture, FROM);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: lent(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: texture.format,
                        Width: width,
                        Height: height,
                        Depth: 1,
                        RowPitch: row,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: lent(&texture.resource),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        unsafe { self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        self.state(texture, state);
        self.run()?;
        let mut out = Vec::with_capacity((width * height) as usize);
        let halves: Vec<f32> = (0..=u16::MAX).map(half).collect();
        unsafe {
            let mut at = null_mut();
            back.Map(0, None, Some(&mut at))?;
            for y in 0..height {
                let line = at.cast::<u8>().add((y * row) as usize);
                for x in 0..width {
                    let from = line.add((x * texel) as usize);
                    out.push(if wide {
                        from.cast::<[f32; 4]>().read()
                    } else {
                        from.cast::<[u16; 4]>()
                            .read()
                            .map(|bits| halves[bits as usize])
                    });
                }
            }
            back.Unmap(0, None);
        }
        Ok(out)
    }

    /// What the debug layer found wrong since the last time.
    pub fn complaints(&self) -> Vec<String> {
        let Ok(layer) = self.device.cast::<ID3D12InfoQueue>() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for index in 0..unsafe { layer.GetNumStoredMessages() } {
            let mut bytes = 0;
            if unsafe { layer.GetMessage(index, None, &mut bytes) }.is_err() {
                continue;
            }
            let mut room = vec![0_u64; bytes.div_ceil(8)];
            let message = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if unsafe { layer.GetMessage(index, Some(message), &mut bytes) }.is_err() {
                continue;
            }
            let message = unsafe { &*message };
            if message.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                let text = unsafe { CStr::from_ptr(message.pDescription.cast()) };
                out.push(text.to_string_lossy().into_owned());
            }
        }
        unsafe { layer.ClearStoredMessages() };
        out
    }
}
