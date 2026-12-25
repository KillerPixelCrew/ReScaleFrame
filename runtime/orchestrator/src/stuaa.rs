// SPDX-License-Identifier: MIT
//! STUAA, the Runtime's own temporal upscaler and antialiasing, on Direct3D 12. It grows out of
//! STAA (Stable Temporal Antialiasing) of VulkanStory, a project of the same author. The method,
//! the measurements behind it and what an integration hands in are in docs/stuaa.md.
//!
//! The last frames are kept each on its own, in render size and as they were drawn. `link.hlsl`
//! writes a frame and where each of its pixels was in the frame before; `gather.hlsl` follows
//! those links back from each output pixel.
use crate::d3d12_host::{borrow, committed_resource, texture_desc};
use crate::input_dump::Log;
use crate::sr_session::{checked, has_capacity};
use crate::sync::lock;
use crate::sys::{
    RSF_SR_STUAA, RSF_STUAA_ABI_VERSION, RSF_STUAA_FRAMES_AUTO, RSF_STUAA_FRAMES_MAX,
    RSF_STUAA_FRAMES_MIN,
};
use crate::sys::{rsf_sr_frame as Frame, rsf_sr_open_desc as Open, rsf_stuaa_options as Options};
use rsf_game_sys::backend_result::{ABI_MISMATCH, INIT_FAILED, INVALID_ARGUMENT, OK};
use rsf_shader_compiler::{Request, blob_bytes, compile_system_checked};
use std::ffi::{CStr, c_void};
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

type Raw = *mut c_void;

const READS: usize = 10;
const WRITES: usize = 4;
const TABLE: usize = READS + WRITES;
/// Descriptor tables and constants in turn: more than a caller has recordings under way.
pub(crate) const TURNS: usize = 16;
pub(crate) const CONSTANT_BYTES: usize = 512;
const MAX_FRAMES: usize = RSF_STUAA_FRAMES_MAX as usize;

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

const INVERTED: u32 = 1;
pub(crate) const HAS_EXPOSURE: u32 = 2;
pub(crate) const HAS_REACTIVE: u32 = 4;
pub(crate) const HAS_TRANSPARENCY: u32 = 8;
pub(crate) const HAS_IGNORE: u32 = 32;
const COMPACT: u32 = 64;
const SHOW_COUNT: u32 = 16;

/// The cbuffer of `common.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Constants {
    render: [u32; 2],
    output: [u32; 2],
    motion_scale: [f32; 2],
    pre_exposure: f32,
    inv_near: f32,
    inv_far: f32,
    flags: u32,
    pub(crate) newest: u32,
    count: u32,
    pub(crate) slices: u32,
    turn: u32,
    unused: [f32; 2],
    frames: [[f32; 4]; MAX_FRAMES],
}

const _: () = assert!(size_of::<Constants>() <= CONSTANT_BYTES);

/// The kept frames, all of one size.
struct Kept {
    colors: ID3D12Resource,
    facts: ID3D12Resource,
    /// What brings each frame to a brightness where 1 is about white.
    gains: ID3D12Resource,
}

pub(crate) struct Stuaa {
    device: ID3D12Device,
    output: [u32; 2],
    timeline: Timeline,
    root: ID3D12RootSignature,
    link: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    stride: usize,
    constants: ID3D12Resource,
    mapped: *mut u8,
    kept: Option<Kept>,
    /// Resources of another size, until no recording can read them any more.
    retired: Vec<(u64, Kept)>,
    log: Log,
}

/// One set for the process: every host has the same controls, in the shared overlay, which saves
/// them under these names (`overlay_saved`).
static OPTIONS: Mutex<Option<Options>> = Mutex::new(None);
pub(crate) const FRAMES: &CStr = c"RSF_STUAA_FRAMES";
pub(crate) const WIDE_COLOR: &CStr = c"RSF_STUAA_WIDE_COLOR";
pub(crate) const DEBUG: &CStr = c"RSF_STUAA_DEBUG";

const DEFAULTS: Options = Options {
    struct_size: size_of::<Options>() as u32,
    abi_version: RSF_STUAA_ABI_VERSION,
    frames: RSF_STUAA_FRAMES_AUTO,
    wide_color: 0,
    debug: 0,
};

/// What was saved, or the defaults where it is not valid.
fn saved() -> Options {
    let number = |name: &CStr| {
        name.to_str()
            .ok()
            .and_then(crate::diagnostic_preferences::value)
            .and_then(|value| value.to_str()?.trim().parse().ok())
            .unwrap_or(0)
    };
    let options = Options {
        frames: number(FRAMES),
        wide_color: number(WIDE_COLOR),
        debug: number(DEBUG),
        ..DEFAULTS
    };
    if valid(&options) { options } else { DEFAULTS }
}

pub(crate) fn options() -> Options {
    *lock(&OPTIONS).get_or_insert_with(saved)
}

/// One option by its place in the overlay's rows: frames, wide colour, debug.
pub(crate) fn set_option(index: u32, value: u32) -> i32 {
    let mut options = options();
    match index {
        0 => options.frames = value,
        1 => options.wide_color = value,
        _ => options.debug = value,
    }
    unsafe { rsf_stuaa_set_options(&options) }
}

fn valid(options: &Options) -> bool {
    matches!(
        options.frames,
        RSF_STUAA_FRAMES_AUTO | RSF_STUAA_FRAMES_MIN..=RSF_STUAA_FRAMES_MAX
    ) && options.wide_color <= 1
        && options.debug <= 1
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn rsf_stuaa_set_options(options: *const Options) -> i32 {
    let Some(options) = (unsafe { checked(options) }) else {
        return INVALID_ARGUMENT;
    };
    if options.abi_version != RSF_STUAA_ABI_VERSION {
        return ABI_MISMATCH;
    }
    if !valid(options) {
        return INVALID_ARGUMENT;
    }
    *lock(&OPTIONS) = Some(*options);
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_stuaa_get_options(options: *mut Options) -> i32 {
    if !unsafe { has_capacity(options) } {
        return INVALID_ARGUMENT;
    }
    unsafe { options.write(self::options()) };
    OK
}

/// How many frames are kept for this ratio: the jitter pattern an integration is told
/// (`vendor_sampling`) has as many places, so a picture that stands still has them all.
fn kept_frames(options: &Options, render: [u32; 2], output: [u32; 2]) -> u32 {
    if options.frames != RSF_STUAA_FRAMES_AUTO {
        return options.frames;
    }
    rsf_game_sys::sampling::vendor_sampling(RSF_SR_STUAA, render[0], output[0]).phases
}

/// What the kept frames need of memory.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub(crate) size: [u32; 2],
    pub(crate) slices: u32,
    /// 64 bits a colour instead of 32.
    pub(crate) wide: bool,
}

/// Which frames are kept, for every graphics API: how many, where the newest is, and what the
/// shaders are told of them.
pub(crate) struct Timeline {
    output: [u32; 2],
    inverted: bool,
    debug: bool,
    room: Option<Room>,
    /// Jitter and size of the kept frames, the newest first.
    frames: Vec<[f32; 4]>,
    newest: usize,
    turn: u64,
}

impl Timeline {
    pub(crate) fn new(output: [u32; 2], inverted: bool) -> Self {
        Self {
            output,
            inverted,
            debug: false,
            room: None,
            frames: Vec::with_capacity(MAX_FRAMES),
            newest: 0,
            turn: 0,
        }
    }

    /// Counts recorded frames.
    pub(crate) fn turn(&self) -> u64 {
        self.turn
    }

    pub(crate) fn wide(&self) -> bool {
        self.room.is_some_and(|room| room.wide)
    }

    /// The room to make before a frame of `render`, where what there is does not fit it or the
    /// options. The frames then start anew; a smaller frame than the room keeps them.
    pub(crate) fn admit(&mut self, render: [u32; 2]) -> Option<Room> {
        let options = options();
        self.debug = options.debug != 0;
        let slices = kept_frames(&options, render, self.output);
        let wide = options.wide_color != 0;
        let mut size = render;
        if let Some(room) = self.room {
            let fits = (0..2).all(|axis| room.size[axis] >= render[axis]);
            if fits && (room.slices, room.wide) == (slices, wide) {
                return None;
            }
            size = [0, 1].map(|axis| room.size[axis].max(render[axis]));
        }
        let room = Room { size, slices, wide };
        self.room = Some(room);
        self.frames.clear();
        self.room
    }

    /// The room could not be made.
    pub(crate) fn forget(&mut self) {
        self.room = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn next(
        &mut self,
        reset: bool,
        jitter: [f32; 2],
        render: [u32; 2],
        motion_scale: [f32; 2],
        pre_exposure: f32,
        [near, far]: [f32; 2],
        flags: u32,
    ) -> Constants {
        let slices = self.room.map_or(MAX_FRAMES, |room| room.slices as usize);
        if reset {
            self.frames.clear();
        }
        self.newest = (self.newest + 1) % slices;
        self.frames.truncate(slices - 1);
        self.frames.insert(
            0,
            [jitter[0], jitter[1], render[0] as f32, render[1] as f32],
        );
        let mut frames = [[0.0; 4]; MAX_FRAMES];
        frames[..self.frames.len()].copy_from_slice(&self.frames);
        let own = [
            (self.inverted, INVERTED),
            (self.debug, SHOW_COUNT),
            (!self.wide(), COMPACT),
        ];
        let turn = self.turn as u32;
        self.turn += 1;
        Constants {
            render,
            output: self.output,
            motion_scale,
            pre_exposure,
            inv_near: 1.0 / near,
            inv_far: if far > near { 1.0 / far } else { 0.0 },
            flags: own.into_iter().fold(flags, |flags, (set, flag)| {
                flags | if set { flag } else { 0 }
            }),
            newest: self.newest as u32,
            count: self.frames.len() as u32,
            slices: slices as u32,
            turn,
            unused: [0.0; 2],
            frames,
        }
    }
}

fn adopt<T: Interface>(raw: Raw) -> Result<T, i32> {
    if raw.is_null() {
        return Err(INIT_FAILED);
    }
    Ok(unsafe { T::from_raw(raw) })
}

fn texture(
    device: &ID3D12Device,
    [width, height]: [u32; 2],
    slices: u16,
    format: DXGI_FORMAT,
) -> Result<ID3D12Resource, i32> {
    let desc = D3D12_RESOURCE_DESC {
        DepthOrArraySize: slices,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..texture_desc(width, height, format)
    };
    adopt(committed_resource(
        device,
        D3D12_HEAP_TYPE_DEFAULT,
        &desc,
        READ,
    ))
}

fn root_signature(device: &ID3D12Device) -> Option<ID3D12RootSignature> {
    let ranges = [
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: READS as u32,
            ..Default::default()
        },
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: WRITES as u32,
            OffsetInDescriptorsFromTableStart: READS as u32,
            ..Default::default()
        },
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
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }
        .ok()?;
    unsafe { device.CreateRootSignature(0, blob_bytes(blob.as_ref()?)) }.ok()
}

fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    source: &str,
    name: &CStr,
    log: &Log,
) -> Result<ID3D12PipelineState, i32> {
    let text = [include_str!("stuaa/common.hlsl"), source].concat();
    let code = compile_system_checked(Request {
        source: text.as_bytes(),
        name,
        entry: c"main",
        target: c"cs_5_0",
        flags: D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
    })
    .map_err(|error| {
        log.say(&error);
        INIT_FAILED
    })?;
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
    unsafe { device.CreateComputePipelineState(&desc) }.map_err(|error| {
        log.say(&format!("STUAA pipeline refused: {error}"));
        INIT_FAILED
    })
}

impl Stuaa {
    pub(crate) fn open(desc: &Open) -> Result<Self, i32> {
        let device: ID3D12Device = unsafe { borrow::<ID3D12Device>(&desc.device) }.clone();
        let log = Log::new(desc.log, desc.log_user);
        let root = root_signature(&device).ok_or(INIT_FAILED)?;
        let made = |source, name| pipeline(&device, &root, source, name, &log);
        let link = made(include_str!("stuaa/link.hlsl"), c"STUAA link")?;
        let gather = made(include_str!("stuaa/gather.hlsl"), c"STUAA gather")?;
        let heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: (TABLE * TURNS) as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .map_err(|_| INIT_FAILED)?;
        let stride = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        } as usize;
        let bytes = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..texture_desc((TURNS * CONSTANT_BYTES) as u32, 1, DXGI_FORMAT_UNKNOWN)
        };
        let constants: ID3D12Resource = adopt(committed_resource(
            &device,
            D3D12_HEAP_TYPE_UPLOAD,
            &bytes,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        ))?;
        let mut mapped = std::ptr::null_mut();
        unsafe { constants.Map(0, None, Some(&mut mapped)) }.map_err(|_| INIT_FAILED)?;
        let output = [desc.output_width, desc.output_height];
        Ok(Self {
            device,
            output,
            timeline: Timeline::new(output, desc.inverted_depth != 0),
            root,
            link,
            gather,
            heap,
            stride,
            constants,
            mapped: mapped.cast(),
            kept: None,
            retired: Vec::new(),
            log,
        })
    }

    fn make_room(&mut self, room: Room) -> Result<(), i32> {
        let slices = room.slices as u16;
        let colors = if room.wide {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_R11G11B10_FLOAT
        };
        let device = &self.device;
        let kept = Kept {
            colors: texture(device, room.size, slices, colors)?,
            facts: texture(device, room.size, slices, DXGI_FORMAT_R16G16B16A16_UINT)?,
            gains: texture(device, [MAX_FRAMES as u32, 2], 1, DXGI_FORMAT_R32_FLOAT)?,
        };
        let described = [&kept.colors, &kept.facts].map(|t| unsafe { t.GetDesc() });
        let bytes = unsafe { device.GetResourceAllocationInfo(0, &described) }.SizeInBytes;
        self.log.say(&format!(
            "STUAA keeps {slices} frames of {}x{} in {} MiB",
            room.size[0],
            room.size[1],
            bytes >> 20
        ));
        if let Some(old) = self.kept.replace(kept) {
            self.retired
                .push((self.timeline.turn() + TURNS as u64, old));
        }
        Ok(())
    }

    fn cpu(&self, turn: usize, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let mut cpu = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        cpu.ptr += (turn * TABLE + index) * self.stride;
        cpu
    }

    fn describe(&self, turn: usize, frame: &Frame, kept: &Kept, constants: &Constants) {
        let device = &self.device;
        let single = |index: usize, texture: Option<&ID3D12Resource>, format: DXGI_FORMAT| {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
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
            unsafe { device.CreateShaderResourceView(texture, Some(&view), self.cpu(turn, index)) };
        };
        let format_of = |texture: &ID3D12Resource| {
            let format = unsafe { texture.GetDesc() }.Format.0 as u32;
            let read = crate::d3d11_output_platform::rsf_d3d11_output_srv_format(format);
            DXGI_FORMAT(read as i32)
        };
        let inputs = [
            (&frame.color, DXGI_FORMAT_R16G16B16A16_FLOAT),
            (&frame.depth, DXGI_FORMAT_R32_FLOAT),
            (&frame.motion, DXGI_FORMAT_R16G16_FLOAT),
            (&frame.exposure, DXGI_FORMAT_R32_FLOAT),
            (&frame.reactive, DXGI_FORMAT_R8_UNORM),
            (&frame.transparency, DXGI_FORMAT_R8_UNORM),
            (&frame.ignore_history, DXGI_FORMAT_R8_UNORM),
        ];
        for (index, (input, absent)) in inputs.into_iter().enumerate() {
            let texture = unsafe { ID3D12Resource::from_raw_borrowed(&input.resource) };
            single(index, texture, texture.map_or(absent, format_of));
        }
        let array = |index: usize, texture: &ID3D12Resource| {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format_of(texture),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MipLevels: 1,
                        ArraySize: constants.slices,
                        ..Default::default()
                    },
                },
            };
            unsafe { device.CreateShaderResourceView(texture, Some(&view), self.cpu(turn, index)) };
        };
        array(7, &kept.colors);
        array(8, &kept.facts);
        single(9, Some(&kept.gains), DXGI_FORMAT_R32_FLOAT);
        let written = |index: usize, texture: Option<&ID3D12Resource>, slice: Option<u32>| {
            let mut view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: texture.map_or(DXGI_FORMAT_R16G16B16A16_FLOAT, format_of),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            if let Some(slice) = slice {
                view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2DARRAY;
                view.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_UAV {
                    FirstArraySlice: slice,
                    ArraySize: 1,
                    ..Default::default()
                };
            }
            let cpu = self.cpu(turn, READS + index);
            unsafe {
                device.CreateUnorderedAccessView(texture, None::<&ID3D12Resource>, Some(&view), cpu)
            };
        };
        written(0, Some(&kept.colors), Some(constants.newest));
        written(1, Some(&kept.facts), Some(constants.newest));
        let output = unsafe { ID3D12Resource::from_raw_borrowed(&frame.output.resource) };
        written(2, output, None);
        written(3, Some(&kept.gains), None);
    }

    /// Records one frame. The inputs are readable by compute shaders, the output is writable
    /// (`rsf_sr_frame`), and both stay so.
    pub(crate) fn evaluate(&mut self, commands: Raw, frame: &Frame) -> Result<(), i32> {
        let record = unsafe { &*frame.record };
        let camera = &record.camera;
        let render = [record.render_width, record.render_height];
        if [record.output_width, record.output_height] != self.output || render.contains(&1) {
            return Err(INVALID_ARGUMENT);
        }
        let turn = self.timeline.turn();
        self.retired.retain(|(until, _)| *until > turn);
        if let Some(room) = self.timeline.admit(render)
            && let Err(error) = self.make_room(room)
        {
            self.timeline.forget();
            return Err(error);
        }
        let given = [
            (&frame.exposure, HAS_EXPOSURE),
            (&frame.reactive, HAS_REACTIVE),
            (&frame.transparency, HAS_TRANSPARENCY),
            (&frame.ignore_history, HAS_IGNORE),
        ];
        let flags = given.into_iter().fold(0, |flags, (input, flag)| {
            flags | if input.resource.is_null() { 0 } else { flag }
        });
        let constants = self.timeline.next(
            frame.reset != 0,
            [frame.jitter_x, frame.jitter_y],
            render,
            [frame.motion_scale_x, frame.motion_scale_y],
            frame.pre_exposure,
            [camera.near_plane, camera.far_plane],
            flags,
        );
        let turn = (turn % TURNS as u64) as usize;
        let kept = self.kept.as_ref().ok_or(INIT_FAILED)?;
        self.describe(turn, frame, kept, &constants);
        let list: &ID3D12GraphicsCommandList = unsafe { borrow(&commands) };
        let slice = constants.newest;
        let own = [
            (&kept.colors, slice),
            (&kept.facts, slice),
            (&kept.gains, 0),
        ];
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw const constants).cast::<u8>(),
                self.mapped.add(turn * CONSTANT_BYTES),
                size_of::<Constants>(),
            );
            list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            list.SetComputeRootSignature(&self.root);
            let mut gpu = self.heap.GetGPUDescriptorHandleForHeapStart();
            gpu.ptr += (turn * TABLE * self.stride) as u64;
            list.SetComputeRootDescriptorTable(0, gpu);
            list.SetComputeRootConstantBufferView(
                1,
                self.constants.GetGPUVirtualAddress() + (turn * CONSTANT_BYTES) as u64,
            );
            list.ResourceBarrier(&own.map(|(texture, slice)| barrier(texture, slice, READ, WRITE)));
            list.SetPipelineState(&self.link);
            list.Dispatch(render[0].div_ceil(8), render[1].div_ceil(8), 1);
            list.ResourceBarrier(&own.map(|(texture, slice)| barrier(texture, slice, WRITE, READ)));
            list.SetPipelineState(&self.gather);
            list.Dispatch(self.output[0].div_ceil(8), self.output[1].div_ceil(8), 1);
        }
        Ok(())
    }
}

fn barrier(
    texture: &ID3D12Resource,
    slice: u32,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(unsafe {
                    ID3D12Resource::from_raw(texture.as_raw())
                })),
                Subresource: slice,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    }
}
