// SPDX-License-Identifier: MIT
//! A small D3D12 harness: one queue, one list at a time, compute passes over textures.
use rsf_shader_compiler::{Request, blob_bytes, compile_system_checked};
use std::ffi::CString;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

pub type Result<T> = std::result::Result<T, String>;

fn text(error: windows::core::Error) -> String {
    format!("{error} (0x{:08x})", error.code().0 as u32)
}

pub const READS: u32 = 16;
pub const WRITES: u32 = 8;
const TABLE: u32 = READS + WRITES;
const TABLES: u32 = 2048;
const UPLOAD: u64 = 1 << 20;
const QUERIES: u32 = 256;
/// A GPU that has not finished a frame by then hangs.
const TIMEOUT_MS: u32 = 20_000;

pub struct Texture {
    pub raw: ID3D12Resource,
    pub format: DXGI_FORMAT,
    pub size: [u32; 2],
    pub mips: u16,
    state: std::cell::Cell<D3D12_RESOURCE_STATES>,
}

pub struct Kernel(ID3D12PipelineState);

pub struct Gpu {
    pub device: ID3D12Device,
    pub adapter: IDXGIAdapter3,
    pub name: String,
    pub driver: String,
    pub list: ID3D12GraphicsCommandList,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    fence: ID3D12Fence,
    event: HANDLE,
    value: u64,
    root: ID3D12RootSignature,
    heap: ID3D12DescriptorHeap,
    stride: usize,
    table: u32,
    upload: ID3D12Resource,
    mapped: *mut u8,
    used: u64,
    queries: ID3D12QueryHeap,
    query_results: ID3D12Resource,
    query: u32,
    frequency: f64,
}

fn heap_of(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    }
}

pub fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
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
        Flags: flags,
        ..Default::default()
    }
}

impl Gpu {
    pub fn new(debug: bool, software: bool) -> Result<Self> {
        unsafe {
            if debug {
                let mut layer: Option<ID3D12Debug> = None;
                D3D12GetDebugInterface(&mut layer).map_err(text)?;
                layer.ok_or("no D3D12 debug layer")?.EnableDebugLayer();
            }
            let factory: IDXGIFactory6 = CreateDXGIFactory1().map_err(text)?;
            let adapter: IDXGIAdapter3 = if software {
                factory.EnumWarpAdapter()
            } else {
                factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
            }
            .map_err(text)?;
            let desc = adapter.GetDesc1().map_err(text)?;
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned();
            let version = adapter
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .map_err(text)? as u64;
            let driver = [48, 32, 16, 0]
                .map(|shift| ((version >> shift) & 0xffff).to_string())
                .join(".");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(text)?;
            let device = device.ok_or("no device")?;
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .map_err(text)?;
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .map_err(text)?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .map_err(text)?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(text)?;
            let event = CreateEventW(None, false, false, PCWSTR::null()).map_err(text)?;
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: TABLE * TABLES,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(text)?;
            let stride = device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            let upload = resource(
                &device,
                D3D12_HEAP_TYPE_UPLOAD,
                &buffer_desc(UPLOAD, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_GENERIC_READ,
            )?;
            let mut mapped = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut mapped)).map_err(text)?;
            let mut queries: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: QUERIES,
                        NodeMask: 0,
                    },
                    &mut queries,
                )
                .map_err(text)?;
            let query_results = resource(
                &device,
                D3D12_HEAP_TYPE_READBACK,
                &buffer_desc(u64::from(QUERIES) * 8, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;
            let frequency = queue.GetTimestampFrequency().map_err(text)? as f64;
            Ok(Self {
                root: root_signature(&device)?,
                adapter,
                name,
                driver,
                list,
                queue,
                allocator,
                fence,
                event,
                value: 0,
                heap,
                stride,
                table: 0,
                upload,
                mapped: mapped.cast(),
                used: 0,
                queries: queries.ok_or("no query heap")?,
                query_results,
                query: 0,
                frequency,
                device,
            })
        }
    }

    /// Video memory this process holds, in bytes.
    pub fn memory(&self) -> u64 {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let asked = unsafe {
            self.adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
        };
        asked.map_or(0, |()| info.CurrentUsage)
    }

    pub fn texture(&self, size: [u32; 2], format: DXGI_FORMAT, mips: u16) -> Result<Texture> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: mips,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: if mips == 1 {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let state = D3D12_RESOURCE_STATE_COMMON;
        Ok(Texture {
            raw: resource(&self.device, D3D12_HEAP_TYPE_DEFAULT, &desc, state)?,
            format,
            size,
            mips,
            state: std::cell::Cell::new(state),
        })
    }

    /// `source` is compiled at its `main`, with `defines` in front.
    pub fn kernel(&self, source: &str, name: &str, defines: &[(&str, String)]) -> Result<Kernel> {
        let mut whole = String::new();
        for (key, value) in defines {
            whole.push_str(&format!("#define {key} {value}\n"));
        }
        whole.push_str("#line 1\n");
        whole.push_str(source);
        let code = bytecode(&whole, name)?;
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
        unsafe { self.device.CreateComputePipelineState(&desc) }
            .map(Kernel)
            .map_err(text)
    }

    pub fn state(&self, texture: &Texture, after: D3D12_RESOURCE_STATES) {
        let before = texture.state.replace(after);
        let barrier = if before == after {
            if after != D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
                return;
            }
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                        pResource: borrowed(&texture.raw),
                    }),
                },
                ..Default::default()
            }
        } else {
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: borrowed(&texture.raw),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: before,
                        StateAfter: after,
                    }),
                },
                ..Default::default()
            }
        };
        unsafe { self.list.ResourceBarrier(&[barrier]) };
    }

    pub fn read(&self, texture: &Texture) {
        self.state(texture, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    }

    pub fn write(&self, texture: &Texture) {
        self.state(texture, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    }

    /// Runs `kernel` over `area` in groups of 8x8. `counters` is bound behind the written
    /// textures as a raw buffer.
    pub fn run<C: Copy>(
        &mut self,
        kernel: &Kernel,
        constants: &C,
        reads: &[Option<&Texture>],
        writes: &[&Texture],
        counters: Option<&ID3D12Resource>,
        area: [u32; 2],
    ) {
        assert!(reads.len() <= READS as usize && writes.len() < WRITES as usize);
        for texture in reads.iter().flatten() {
            self.read(texture);
        }
        for texture in writes {
            self.write(texture);
        }
        let bytes = size_of::<C>();
        assert!(self.used + bytes as u64 + 256 <= UPLOAD && self.table < TABLES);
        let first = (self.table * TABLE) as usize * self.stride;
        self.table += 1;
        unsafe {
            std::ptr::copy_nonoverlapping(
                std::ptr::from_ref(constants).cast::<u8>(),
                self.mapped.add(self.used as usize),
                bytes,
            );
            let mut cpu = self.heap.GetCPUDescriptorHandleForHeapStart();
            cpu.ptr += first;
            for index in 0..READS as usize {
                let texture = reads.get(index).copied().flatten();
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: texture.map_or(DXGI_FORMAT_R8_UNORM, |t| t.format),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: texture.map_or(1, |t| u32::from(t.mips)),
                            ..Default::default()
                        },
                    },
                };
                self.device
                    .CreateShaderResourceView(texture.map(|t| &t.raw), Some(&view), cpu);
                cpu.ptr += self.stride;
            }
            for index in 0..WRITES as usize {
                let texture = writes.get(index);
                let mut view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: texture.map_or(DXGI_FORMAT_R8_UNORM, |t| t.format),
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                let mut target = texture.map(|t| &t.raw);
                if index == WRITES as usize - 1
                    && let Some(buffer) = counters
                {
                    view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_UAV {
                                NumElements: (buffer.GetDesc().Width / 4) as u32,
                                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                                ..Default::default()
                            },
                        },
                    };
                    target = Some(buffer);
                }
                self.device.CreateUnorderedAccessView(
                    target,
                    None::<&ID3D12Resource>,
                    Some(&view),
                    cpu,
                );
                cpu.ptr += self.stride;
            }
            let mut gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            gpu.ptr += first as u64;
            self.list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            self.list.SetComputeRootSignature(&self.root);
            self.list.SetComputeRootDescriptorTable(0, gpu);
            self.list.SetComputeRootConstantBufferView(
                1,
                self.upload.GetGPUVirtualAddress() + self.used,
            );
            self.list.SetPipelineState(&kernel.0);
            self.list
                .Dispatch(area[0].div_ceil(8), area[1].div_ceil(8), 1);
        }
        self.used += (bytes as u64).next_multiple_of(256);
    }

    /// Writes a timestamp and returns its number within this submission.
    pub fn stamp(&mut self) -> usize {
        let index = self.query;
        assert!(index < QUERIES);
        self.query += 1;
        unsafe {
            self.list
                .EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, index)
        };
        index as usize
    }

    /// Submits the list, waits for it and opens the next. The stamps come back in milliseconds.
    pub fn submit(&mut self) -> Result<Vec<f64>> {
        unsafe {
            if self.query != 0 {
                self.list.ResolveQueryData(
                    &self.queries,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    0,
                    self.query,
                    &self.query_results,
                    0,
                );
            }
            self.list.Close().map_err(text)?;
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast().map_err(text)?)]);
            self.value += 1;
            self.queue.Signal(&self.fence, self.value).map_err(text)?;
            self.fence
                .SetEventOnCompletion(self.value, self.event)
                .map_err(text)?;
            if WaitForSingleObject(self.event, TIMEOUT_MS).0 != 0 {
                return Err("the GPU did not finish in time".into());
            }
            self.device
                .GetDeviceRemovedReason()
                .map_err(|e| format!("device removed: {}", text(e)))?;
            self.allocator.Reset().map_err(text)?;
            self.list.Reset(&self.allocator, None).map_err(text)?;
            let mut stamps = Vec::new();
            if self.query != 0 {
                let ticks = map_copy::<u64>(&self.query_results, self.query as usize)?;
                stamps = ticks
                    .iter()
                    .map(|&t| t as f64 * 1000.0 / self.frequency)
                    .collect();
            }
            self.table = 0;
            self.used = 0;
            self.query = 0;
            Ok(stamps)
        }
    }

    pub fn buffer(&self, bytes: u64, readback: bool) -> Result<ID3D12Resource> {
        let (kind, flags, state) = if readback {
            (
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )
        } else {
            (
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            )
        };
        resource(&self.device, kind, &buffer_desc(bytes, flags), state)
    }

    pub fn move_buffer(
        &self,
        buffer: &ID3D12Resource,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
    ) {
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: borrowed(buffer),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
            ..Default::default()
        };
        unsafe { self.list.ResourceBarrier(&[barrier]) };
    }

    fn footprint(&self, texture: &Texture, mip: u32) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        let desc = unsafe { texture.raw.GetDesc() };
        let mut place = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        unsafe {
            self.device
                .GetCopyableFootprints(&desc, mip, 1, 0, Some(&mut place), None, None, None)
        };
        place
    }

    /// Fills one mip from `rows` of tightly packed texels. Submits.
    pub fn fill(&mut self, texture: &Texture, mip: u32, bytes: &[u8]) -> Result<()> {
        let place = self.footprint(texture, mip);
        let (pitch, rows) = (
            place.Footprint.RowPitch as usize,
            place.Footprint.Height as usize,
        );
        let tight = bytes.len() / rows;
        let upload = resource(
            &self.device,
            D3D12_HEAP_TYPE_UPLOAD,
            &buffer_desc((pitch * rows) as u64, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        self.state(texture, D3D12_RESOURCE_STATE_COPY_DEST);
        unsafe {
            let mut mapped = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut mapped)).map_err(text)?;
            for (row, line) in bytes.chunks_exact(tight).enumerate() {
                std::ptr::copy_nonoverlapping(
                    line.as_ptr(),
                    mapped.cast::<u8>().add(row * pitch),
                    tight,
                );
            }
            upload.Unmap(0, None);
            self.list.CopyTextureRegion(
                &place_of(&texture.raw, None, mip),
                0,
                0,
                0,
                &place_of(&upload, Some(place), 0),
                None,
            );
        }
        self.submit().map(drop)
    }

    /// The texture's rows, tightly packed. Submits.
    pub fn download(&mut self, texture: &Texture, texel: usize) -> Result<Vec<u8>> {
        let place = self.footprint(texture, 0);
        let (pitch, rows) = (
            place.Footprint.RowPitch as usize,
            place.Footprint.Height as usize,
        );
        let back = self.buffer((pitch * rows) as u64, true)?;
        self.state(texture, D3D12_RESOURCE_STATE_COPY_SOURCE);
        unsafe {
            self.list.CopyTextureRegion(
                &place_of(&back, Some(place), 0),
                0,
                0,
                0,
                &place_of(&texture.raw, None, 0),
                None,
            )
        };
        self.submit()?;
        let bytes = map_copy::<u8>(&back, pitch * rows)?;
        let tight = texture.size[0] as usize * texel;
        Ok(bytes
            .chunks_exact(pitch)
            .flat_map(|row| &row[..tight])
            .copied()
            .collect())
    }

    pub fn messages(&self) -> Vec<String> {
        let Ok(queue) = self.device.cast::<ID3D12InfoQueue>() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        unsafe {
            for index in 0..queue.GetNumStoredMessages() {
                let mut size = 0;
                let _ = queue.GetMessage(index, None, &mut size);
                let mut bytes = vec![0u64; size.div_ceil(8)];
                let message = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(index, Some(message), &mut size).is_ok()
                    && (*message).Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0
                {
                    let said = std::slice::from_raw_parts(
                        (*message).pDescription,
                        (*message).DescriptionByteLength.saturating_sub(1),
                    );
                    found.push(String::from_utf8_lossy(said).into_owned());
                }
            }
            queue.ClearStoredMessages();
        }
        found.sort();
        found.dedup();
        found
    }
}

/// Compiles `source`, or takes what an earlier run of the bench compiled from the same text: the
/// scene alone takes the compiler many seconds.
fn bytecode(source: &str, name: &str) -> Result<Vec<u8>> {
    let hash = source.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    let directory = std::env::temp_dir().join("rsf-upscaling-bench");
    let kept = directory.join(format!("{hash:016x}-{}.dxbc", source.len()));
    if let Ok(code) = std::fs::read(&kept)
        && code.starts_with(b"DXBC")
    {
        return Ok(code);
    }
    let name = CString::new(name).map_err(|e| e.to_string())?;
    let code = compile_system_checked(Request {
        source: source.as_bytes(),
        name: &name,
        entry: c"main",
        target: c"cs_5_0",
        flags: D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
    })?;
    // Only time is lost where it cannot be kept.
    let _ = std::fs::create_dir_all(&directory).and_then(|()| std::fs::write(&kept, &code));
    Ok(code)
}

fn borrowed(resource: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    ManuallyDrop::new(Some(unsafe { ID3D12Resource::from_raw(resource.as_raw()) }))
}

fn place_of(
    resource: &ID3D12Resource,
    place: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    mip: u32,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrowed(resource),
        Type: if place.is_some() {
            D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT
        } else {
            D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX
        },
        Anonymous: match place {
            Some(place) => D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: place,
            },
            None => D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: mip,
            },
        },
    }
}

pub fn map_copy<T: Copy>(buffer: &ID3D12Resource, count: usize) -> Result<Vec<T>> {
    unsafe {
        let mut mapped = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut mapped)).map_err(text)?;
        let copy = std::slice::from_raw_parts(mapped.cast::<T>(), count).to_vec();
        buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(copy)
    }
}

fn resource(
    device: &ID3D12Device,
    kind: D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource> {
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device
            .CreateCommittedResource(
                &heap_of(kind),
                D3D12_HEAP_FLAG_NONE,
                desc,
                state,
                None,
                &mut made,
            )
            .map_err(text)?;
    }
    made.ok_or_else(|| "no resource".into())
}

fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let ranges = [
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: READS,
            ..Default::default()
        },
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: WRITES,
            OffsetInDescriptorsFromTableStart: READS,
            ..Default::default()
        },
    ];
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 2,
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
    let sampler = |filter, address, register| D3D12_STATIC_SAMPLER_DESC {
        Filter: filter,
        AddressU: address,
        AddressV: address,
        AddressW: address,
        MaxAnisotropy: 16,
        MaxLOD: f32::MAX,
        ShaderRegister: register,
        ..Default::default()
    };
    let samplers = [
        sampler(
            D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            0,
        ),
        sampler(D3D12_FILTER_ANISOTROPIC, D3D12_TEXTURE_ADDRESS_MODE_WRAP, 1),
        sampler(
            D3D12_FILTER_MIN_MAG_MIP_POINT,
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            2,
        ),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: 2,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        ..Default::default()
    };
    let mut blob = None;
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
            .map_err(text)?;
        device
            .CreateRootSignature(0, blob_bytes(blob.as_ref().ok_or("no root signature")?))
            .map_err(text)
    }
}
