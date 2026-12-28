// SPDX-License-Identifier: MIT
//! The decision for every kind of card and engine, and FSR Ray Regeneration's side on Windows'
//! software adapter with a stand-in for AMD's library: it keeps what it was given, and hands the
//! signals back as they came. What AMD's network makes of them is not tested here.
use super::owner::Parts;
use super::*;
use crate::com_ref::retain;
use crate::d3d11_d3d12::transition_barrier;
use crate::d3d12_sr::ffx_abi::*;
use crate::dxgi_format::half_to_f32;
use crate::input_dump::Log;
use fsr_abi::*;
use rsf_game_sys::backend_result::{INVALID_ARGUMENT, NOT_READY, OK, STALE_RESOURCES};
use rsf_game_sys::camera_math::{inverse_4x4, multiply_4x4};
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{IUnknown, Interface};

const GEOMETRY: u32 = RSF_RR_INPUT_NORMALS
    | RSF_RR_INPUT_ROUGHNESS
    | RSF_RR_INPUT_DEPTH
    | RSF_RR_INPUT_MOTION
    | RSF_RR_INPUT_CAMERA;
const DIFFUSE: u32 =
    RSF_RR_INPUT_DIFFUSE | RSF_RR_INPUT_DIFFUSE_DISTANCE | RSF_RR_INPUT_DIFFUSE_ALBEDO;
const SPECULAR: u32 =
    RSF_RR_INPUT_SPECULAR | RSF_RR_INPUT_SPECULAR_DISTANCE | RSF_RR_INPUT_SPECULAR_ALBEDO;
const EVERYTHING: u32 = GEOMETRY | DIFFUSE | SPECULAR | RSF_RR_INPUT_COLOR;

fn card() -> Capability {
    Capability::no(RSF_RR_REASON_CARD, "Another card.")
}

fn nvidia() -> Capabilities {
    [Capability::there("DLSS"), card()]
}

fn amd() -> Capabilities {
    [card(), Capability::there("FSR")]
}

fn ask(choice: u32, sr_backend: u32, offered: u32) -> Ask {
    Ask {
        choice,
        sr_backend,
        offered,
        sdr: false,
    }
}

#[test]
fn automatic_takes_what_the_card_has() {
    for upscaler in [RSF_SR_DLSS, RSF_SR_AUTO] {
        let got = decide(&ask(RSF_RR_AUTO, upscaler, EVERYTHING), &nvidia(), 0);
        assert_eq!((got.provider, got.kind), (RSF_RR_DLSS, RSF_RR_KIND_JOINT));
        assert_eq!((got.sr_backend, got.raw_signals), (RSF_SR_DLSS, RADIANCE));
        assert_eq!(got.reason, RSF_RR_REASON_NONE);
    }
    // A separate one leaves the upscaler alone, whichever it is.
    for upscaler in [RSF_SR_NONE, RSF_SR_FSR3, RSF_SR_XESS, RSF_SR_AUTO] {
        let got = decide(&ask(RSF_RR_AUTO, upscaler, EVERYTHING), &amd(), 0);
        assert_eq!((got.provider, got.kind), (RSF_RR_FSR, RSF_RR_KIND_SEPARATE));
        assert_eq!((got.sr_backend, got.raw_signals), (upscaler, RADIANCE));
    }
}

#[test]
fn a_card_without_a_makers_own_keeps_the_games_denoiser_and_says_why() {
    let none = [card(), card()];
    for upscaler in [RSF_SR_XESS, RSF_SR_FSR3, RSF_SR_AUTO] {
        // The card is the reason, whatever the engine hands in.
        for offered in [EVERYTHING, 0] {
            let got = decide(&ask(RSF_RR_AUTO, upscaler, offered), &none, 0);
            assert_eq!((got.provider, got.kind), (RSF_RR_OFF, RSF_RR_KIND_NONE));
            assert_eq!(got.reason, RSF_RR_REASON_NO_PROVIDER);
            assert_eq!((got.raw_signals, got.sr_backend), (0, upscaler));
            assert!(got.text.contains("NVIDIA RTX") && got.text.contains("RX 9000"));
            assert!(got.text.ends_with("The game's own denoiser runs."));
        }
    }
    // By name it is the same, with that provider's reason.
    let got = decide(&ask(RSF_RR_DLSS, RSF_SR_XESS, EVERYTHING), &none, 0);
    assert_eq!((got.reason, got.raw_signals), (RSF_RR_REASON_CARD, 0));
    assert_eq!(got.sr_backend, RSF_SR_XESS);
}

#[test]
fn automatic_does_not_take_a_chosen_upscaler_away_and_a_name_does() {
    let got = decide(&ask(RSF_RR_AUTO, RSF_SR_FSR4, EVERYTHING), &nvidia(), 0);
    assert_eq!(
        (got.provider, got.reason),
        (RSF_RR_OFF, RSF_RR_REASON_UPSCALER)
    );
    assert_eq!((got.raw_signals, got.sr_backend), (0, RSF_SR_FSR4));
    let got = decide(&ask(RSF_RR_DLSS, RSF_SR_FSR4, EVERYTHING), &nvidia(), 0);
    assert_eq!((got.provider, got.sr_backend), (RSF_RR_DLSS, RSF_SR_DLSS));
}

#[test]
fn what_is_missing_is_named_and_nothing_is_raw() {
    let offered = EVERYTHING & !(RSF_RR_INPUT_NORMALS | RSF_RR_INPUT_SPECULAR_ALBEDO);
    for choice in [RSF_RR_AUTO, RSF_RR_DLSS] {
        let got = decide(&ask(choice, RSF_SR_DLSS, offered), &nvidia(), 0);
        assert_eq!((got.reason, got.raw_signals), (RSF_RR_REASON_INPUTS, 0));
        assert_eq!(got.missing, EVERYTHING & !offered);
        assert!(
            got.text.contains("normals, specular albedo"),
            "{}",
            got.text
        );
    }
    // DLSS reads the composed colour, so separate signals are no condition.
    let colour = EVERYTHING & !(RADIANCE | RSF_RR_INPUT_DIFFUSE_DISTANCE);
    let got = decide(&ask(RSF_RR_AUTO, RSF_SR_DLSS, colour), &nvidia(), 0);
    assert_eq!(got.provider, RSF_RR_DLSS);
    assert_ne!(got.inputs & RSF_RR_INPUT_SPECULAR_DISTANCE, 0);
    // FSR does not read the colour, and needs a signal.
    let got = decide(&ask(RSF_RR_AUTO, RSF_SR_FSR3, colour), &amd(), 0);
    assert_eq!((got.reason, got.missing), (RSF_RR_REASON_INPUTS, RADIANCE));
}

#[test]
fn fsr_takes_reflections_alone_and_nothing_else_is_asked_for() {
    let offered = GEOMETRY | SPECULAR | RSF_RR_INPUT_TRANSPARENCY | RSF_RR_INPUT_COLOR;
    let got = decide(&ask(RSF_RR_AUTO, RSF_SR_XESS, offered), &amd(), 0);
    assert_eq!(
        (got.provider, got.raw_signals),
        (RSF_RR_FSR, RSF_RR_INPUT_SPECULAR)
    );
    assert_eq!(got.inputs, GEOMETRY | SPECULAR | RSF_RR_INPUT_TRANSPARENCY);
    // A second signal without its distance is a refusal, not half a frame.
    let half = offered | RSF_RR_INPUT_DIFFUSE | RSF_RR_INPUT_DIFFUSE_ALBEDO;
    let got = decide(&ask(RSF_RR_AUTO, RSF_SR_XESS, half), &amd(), 0);
    assert_eq!(got.missing, RSF_RR_INPUT_DIFFUSE_DISTANCE);
    assert_eq!(got.raw_signals, 0);
}

#[test]
fn off_sdr_and_a_failure_leave_the_games_denoiser() {
    let got = decide(&ask(RSF_RR_OFF, RSF_SR_DLSS, EVERYTHING), &nvidia(), 0);
    assert_eq!((got.reason, got.raw_signals), (RSF_RR_REASON_OFF, 0));
    let sdr = Ask {
        sdr: true,
        ..ask(RSF_RR_AUTO, RSF_SR_DLSS, EVERYTHING)
    };
    assert_eq!(decide(&sdr, &nvidia(), 0).reason, RSF_RR_REASON_SDR);
    for (choice, capabilities, id) in [
        (RSF_RR_AUTO, nvidia(), RSF_RR_DLSS),
        (RSF_RR_FSR, amd(), RSF_RR_FSR),
    ] {
        let got = decide(
            &ask(choice, RSF_SR_DLSS, EVERYTHING),
            &capabilities,
            1 << id,
        );
        assert_eq!((got.reason, got.raw_signals), (RSF_RR_REASON_FAILED, 0));
    }
}

#[test]
fn settings_cross_the_interface_and_wrong_ones_are_refused() {
    let mut settings = Settings {
        choice: RSF_RR_FSR,
        dlss_preset: 5,
        ..Settings::default()
    };
    settings.fsr[1] = Some(0.25);
    let mut options = settings.write();
    assert_eq!(Settings::read(&options), Some(settings));
    options.fsr[5] = f32::NAN;
    assert_eq!(Settings::read(&options), Some(settings));
    for wrong in [
        rsf_rr12_options {
            choice: RSF_RR_CHOICES,
            ..options
        },
        rsf_rr12_options {
            dlss_preset: 1,
            ..options
        },
        rsf_rr12_options {
            fsr: [2.0; 6],
            ..options
        },
    ] {
        assert_eq!(Settings::read(&wrong), None);
    }
}

// ---- FSR Ray Regeneration on the software adapter ----

const WIDTH: usize = 64;
const HEIGHT: usize = 40;
const EXTENT: [u32; 2] = [WIDTH as u32, HEIGHT as u32];
type Texel = [f32; 4];

/// What the stand-in for AMD's library was given.
#[derive(Default)]
struct Amd {
    versions: u64,
    refuse_create: bool,
    refuse_dispatch: bool,
    created: Vec<(u32, [u32; 2], u32, u64)>,
    destroyed: u32,
    configured: Vec<(u64, f32)>,
    frames: Vec<Given>,
}

struct Given {
    chain: Vec<u64>,
    textures: [IUnknown; 3],
    albedos: Vec<IUnknown>,
    noisy: Vec<IUnknown>,
    jitter: [f32; 2],
    delta: [f32; 3],
    view: [f32; 16],
    projection: [f32; 16],
    bounds: [f32; 2],
    size: [u32; 2],
    index: u32,
    flags: u32,
    albedo_given: [bool; 2],
}

// COM pointers of a free-threaded device, read by the test that made them.
unsafe impl Send for Given {}
static AMD: Mutex<Option<Amd>> = Mutex::new(None);
/// One test at a time has AMD's library.
static ONE: Mutex<()> = Mutex::new(());

fn amd_state<T>(with: impl FnOnce(&mut Amd) -> T) -> T {
    let mut held = AMD.lock().unwrap_or_else(|poison| poison.into_inner());
    with(held.as_mut().expect("a stand-in"))
}

unsafe extern "C-unwind" fn query(_: *mut ffxContext, desc: *mut ffxApiHeader) -> u32 {
    match unsafe { (*desc).type_ } as u32 {
        FFX_API_QUERY_DESC_TYPE_GET_VERSIONS => {
            let desc = unsafe { &mut *desc.cast::<ffxQueryDescGetVersions>() };
            assert_eq!(desc.createDescType, RSF_FFX_DENOISER_EFFECT as u64);
            let count = amd_state(|amd| amd.versions);
            unsafe {
                desc.outputCount.write(count);
                for at in 0..count as usize {
                    desc.versionIds.add(at).write(40 + at as u64);
                    desc.versionNames.add(at).write(c"1.2.1".as_ptr());
                }
            }
        }
        kind if kind == RSF_FFX_QUERY_DENOISER_DEFAULT as u32 => {
            let desc = unsafe { &mut *desc.cast::<ffxQueryDescDenoiserGetDefaultKeyValue>() };
            assert_eq!(desc.count, 1);
            unsafe { desc.data.cast::<f32>().write(desc.key as f32 / 100.0) };
        }
        _ => {}
    }
    0
}

unsafe extern "C-unwind" fn configure(context: *mut ffxContext, desc: *const ffxApiHeader) -> u32 {
    if context.is_null() {
        let desc = unsafe { &*desc.cast::<ffxConfigureDescGlobalDebug>() };
        assert_eq!(desc.effectId, RSF_FFX_DENOISER_EFFECT as u64);
        return 0;
    }
    let desc = unsafe { &*desc.cast::<ffxConfigureDescDenoiserKeyValue>() };
    let value = unsafe { desc.data.cast::<f32>().read() };
    amd_state(|amd| amd.configured.push((desc.key, value)));
    0
}

unsafe extern "C-unwind" fn create(
    context: *mut ffxContext,
    desc: *mut ffxApiHeader,
    _: *const ffxAllocationCallbacks,
) -> u32 {
    let desc = unsafe { &*desc.cast::<ffxCreateContextDescDenoiser>() };
    let backend = unsafe { &*desc.header.pNext.cast::<ffxCreateBackendDX12Desc>() };
    let version = unsafe { &*backend.header.pNext.cast::<ffxOverrideVersion>() };
    assert_eq!(desc.header.type_, RSF_FFX_CREATE_DENOISER as u64);
    assert_eq!(backend.header.type_, RSF_FFX_CREATE_BACKEND_DX12 as u64);
    assert!(!backend.device.is_null());
    assert_eq!(desc.version, (1 << 22) | (2 << 12) | 1);
    assert_eq!(desc.checkerboardSignalFlags, 0);
    amd_state(|amd| {
        if amd.refuse_create {
            return 3;
        }
        let size = [desc.maxRenderSize.width, desc.maxRenderSize.height];
        amd.created
            .push((desc.signalFlags, size, desc.flags, version.versionId));
        unsafe { context.write(std::ptr::without_provenance_mut(64)) };
        0
    })
}

unsafe extern "C-unwind" fn destroy(
    context: *mut ffxContext,
    _: *const ffxAllocationCallbacks,
) -> u32 {
    assert!(!unsafe { *context }.is_null());
    amd_state(|amd| amd.destroyed += 1);
    0
}

const READABLE: u32 = FFX_API_RESOURCE_STATE_COMPUTE_READ as u32;
const WRITABLE: u32 = FFX_API_RESOURCE_STATE_UNORDERED_ACCESS as u32;
const SAMPLED: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITTEN: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const COPY_FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const COPY_TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

fn borrowed(raw: &*mut c_void) -> &ID3D12Resource {
    unsafe { ID3D12Resource::from_raw_borrowed(raw) }.expect("a texture")
}

/// Hands each signal back as it came: by copies in the states the descriptions name, which the
/// debug layer holds against the real ones.
unsafe extern "C-unwind" fn dispatch(_: *mut ffxContext, desc: *const ffxApiHeader) -> u32 {
    let desc = unsafe { &*desc.cast::<ffxDispatchDescDenoiser>() };
    let list = unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&desc.commandList) }.unwrap();
    if amd_state(|amd| amd.refuse_dispatch) {
        return 6;
    }
    let held = |resource: &FfxApiResource, format| {
        assert_eq!(resource.state, READABLE);
        assert_eq!(resource.description.format, format as u32);
        unsafe { retain(resource.resource) }
    };
    let (mut chain, mut noisy) = (vec![desc.header.type_], Vec::new());
    let mut next = desc.header.pNext;
    while let Some(header) = unsafe { next.as_ref() } {
        chain.push(header.type_);
        // Both signals have one layout.
        let signal = &unsafe { &*next.cast::<ffxDispatchDescDenoiserIndirectSpecular>() }.signal;
        assert_eq!(
            (signal.output.state, signal.checkerboardOrigin),
            (WRITABLE, 0)
        );
        noisy.push(held(
            &signal.input,
            FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
        ));
        let (from, to) = (
            borrowed(&signal.input.resource),
            borrowed(&signal.output.resource),
        );
        unsafe {
            list.ResourceBarrier(&[
                transition_barrier(from, SAMPLED, COPY_FROM),
                transition_barrier(to, WRITTEN, COPY_TO),
            ]);
            list.CopyResource(to, from);
            list.ResourceBarrier(&[
                transition_barrier(from, COPY_FROM, SAMPLED),
                transition_barrier(to, COPY_TO, WRITTEN),
            ]);
        }
        next = header.pNext;
    }
    let flat = |matrix: &FfxApiMatrix4x4| -> [f32; 16] {
        std::array::from_fn(|at| {
            let row = &matrix.rows[at / 4];
            [row.x, row.y, row.z, row.w][at % 4]
        })
    };
    let albedos = [&desc.diffuseAlbedo, &desc.specularAlbedo];
    let scale = &desc.motionVectorScale;
    assert_eq!([scale.x, scale.y, scale.z], [1.0; 3]);
    let given = Given {
        chain,
        textures: [
            held(&desc.linearDepth, FFX_API_SURFACE_FORMAT_R32_FLOAT),
            held(
                &desc.motionVectors,
                FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
            ),
            held(&desc.normals, FFX_API_SURFACE_FORMAT_R10G10B10A2_UNORM),
        ],
        albedo_given: albedos.map(|albedo| !albedo.resource.is_null()),
        albedos: albedos
            .into_iter()
            .filter(|albedo| !albedo.resource.is_null())
            .map(|albedo| held(albedo, FFX_API_SURFACE_FORMAT_R10G10B10A2_UNORM))
            .collect(),
        noisy,
        jitter: [desc.jitterOffsets.x, desc.jitterOffsets.y],
        delta: [
            desc.cameraPositionDelta.x,
            desc.cameraPositionDelta.y,
            desc.cameraPositionDelta.z,
        ],
        view: flat(&desc.view),
        projection: flat(&desc.projection),
        bounds: [desc.linearDepthBounds.min, desc.linearDepthBounds.max],
        size: [desc.renderSize.width, desc.renderSize.height],
        index: desc.frameIndex,
        flags: desc.flags,
    };
    amd_state(|amd| amd.frames.push(given));
    0
}

fn library(versions: u64, device: &ID3D12Device, amd: bool) -> (Option<fsr::Library>, Capability) {
    *AMD.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Amd {
        versions,
        ..Default::default()
    });
    let table = fsr::Table {
        create: Some(create),
        destroy: Some(destroy),
        configure: Some(configure),
        query: Some(query),
        dispatch: Some(dispatch),
    };
    let log = Log::new(None, std::ptr::null_mut());
    fsr::Library::ask(table, None, device.as_raw(), amd, false, log)
}

struct Bench {
    _one: MutexGuard<'static, ()>,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

const ROW: usize = 1024;

impl Bench {
    fn new() -> Self {
        let one = ONE.lock().unwrap_or_else(|poison| poison.into_inner());
        let device = crate::warp12_test_device();
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: kind,
            ..Default::default()
        };
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            Self {
                _one: one,
                queue: device.CreateCommandQueue(&desc).unwrap(),
                list: device.CreateCommandList(0, kind, &allocator, None).unwrap(),
                allocator,
                device,
            }
        }
    }

    fn context(&self, with: impl FnOnce(&mut Parts)) -> Shared {
        let (library, capability) = library(1, &self.device, true);
        let mut parts = Parts::bare(self.device.clone(), EXTENT, [card(), capability]);
        parts.library = library;
        with(&mut parts);
        parts.into()
    }

    fn resource(
        &self,
        desc: &D3D12_RESOURCE_DESC,
        heap: D3D12_HEAP_TYPE,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let raw = crate::d3d12_host::committed_resource(&self.device, heap, desc, state);
        assert!(!raw.is_null());
        unsafe { ID3D12Resource::from_raw(raw) }
    }

    fn buffer(&self, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let bytes = (ROW * HEIGHT) as u32;
        let mut desc = crate::d3d12_host::texture_desc(bytes, 1, DXGI_FORMAT_UNKNOWN);
        desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        self.resource(&desc, heap, state)
    }

    fn location(
        resource: &ID3D12Resource,
        rows: Option<DXGI_FORMAT>,
    ) -> D3D12_TEXTURE_COPY_LOCATION {
        let lent = std::mem::ManuallyDrop::new(Some(unsafe {
            ID3D12Resource::from_raw(resource.as_raw())
        }));
        let (kind, place) = match rows {
            Some(format) => (
                D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: EXTENT[0],
                            Height: EXTENT[1],
                            Depth: 1,
                            RowPitch: ROW as u32,
                        },
                    },
                },
            ),
            None => (
                D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            ),
        };
        D3D12_TEXTURE_COPY_LOCATION {
            pResource: lent,
            Type: kind,
            Anonymous: place,
        }
    }

    /// A readable 32-bit float texture of what `at` gives each pixel.
    fn texture(&self, at: impl Fn(usize, usize) -> Texel) -> ID3D12Resource {
        let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let desc = crate::d3d12_host::texture_desc(EXTENT[0], EXTENT[1], format);
        let texture = self.resource(&desc, D3D12_HEAP_TYPE_DEFAULT, COPY_TO);
        let from = self.buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        unsafe {
            let mut mapped = std::ptr::null_mut();
            from.Map(0, None, Some(&mut mapped)).unwrap();
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let to = mapped.cast::<u8>().add(y * ROW + x * 16).cast::<Texel>();
                    to.write(at(x, y));
                }
            }
            from.Unmap(0, None);
            let (to, source) = (
                Self::location(&texture, None),
                Self::location(&from, Some(format)),
            );
            self.list.CopyTextureRegion(&to, 0, 0, 0, &source, None);
            self.list
                .ResourceBarrier(&[transition_barrier(&texture, COPY_TO, SAMPLED)]);
        }
        self.run();
        texture
    }

    fn output(&self) -> ID3D12Resource {
        let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let mut desc = crate::d3d12_host::texture_desc(EXTENT[0], EXTENT[1], format);
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        self.resource(&desc, D3D12_HEAP_TYPE_DEFAULT, WRITTEN)
    }

    fn read(&self, texture: &IUnknown, state: D3D12_RESOURCE_STATES) -> Vec<Texel> {
        let texture: ID3D12Resource = texture.cast().unwrap();
        let format = unsafe { texture.GetDesc() }.Format;
        let to = self.buffer(D3D12_HEAP_TYPE_READBACK, COPY_TO);
        let mut out = Vec::new();
        unsafe {
            self.list
                .ResourceBarrier(&[transition_barrier(&texture, state, COPY_FROM)]);
            let (rows, source) = (
                Self::location(&to, Some(format)),
                Self::location(&texture, None),
            );
            self.list.CopyTextureRegion(&rows, 0, 0, 0, &source, None);
            self.list
                .ResourceBarrier(&[transition_barrier(&texture, COPY_FROM, state)]);
            self.run();
            let mut mapped = std::ptr::null_mut();
            to.Map(0, None, Some(&mut mapped)).unwrap();
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let row = mapped.cast::<u8>().add(y * ROW);
                    out.push(match format {
                        DXGI_FORMAT_R32_FLOAT => [row.add(x * 4).cast::<f32>().read(), 0., 0., 0.],
                        DXGI_FORMAT_R16G16B16A16_FLOAT => {
                            row.add(x * 8).cast::<[u16; 4]>().read().map(half_to_f32)
                        }
                        DXGI_FORMAT_R10G10B10A2_UNORM => {
                            let bits = row.add(x * 4).cast::<u32>().read();
                            let ten = |at: u32| ((bits >> at) & 1023) as f32 / 1023.0;
                            [ten(0), ten(10), ten(20), (bits >> 30) as f32 / 3.0]
                        }
                        _ => panic!("{format:?}"),
                    });
                }
            }
            to.Unmap(0, None);
        }
        out
    }

    /// Runs what is recorded and waits, ten seconds at most. The debug layer's errors count.
    fn run(&self) {
        unsafe {
            self.list.Close().unwrap();
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            self.queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 10_000).0, 0);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            self.device.GetDeviceRemovedReason().unwrap();
            self.allocator.Reset().unwrap();
            self.list.Reset(&self.allocator, None).unwrap();
        }
        let messages = rsf_test_messages(&self.device);
        assert!(messages.is_empty(), "{messages:#?}");
    }
}

fn rsf_test_messages(device: &ID3D12Device) -> Vec<String> {
    let Ok(layer) = device.cast::<ID3D12InfoQueue>() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for index in 0..unsafe { layer.GetNumStoredMessages() } {
        let mut bytes = 0;
        unsafe { layer.GetMessage(index, None, &mut bytes) }.unwrap();
        let mut room = vec![0_u64; bytes.div_ceil(8)];
        let message = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
        unsafe { layer.GetMessage(index, Some(message), &mut bytes) }.unwrap();
        let message = unsafe { &*message };
        if message.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
            let text = unsafe { std::ffi::CStr::from_ptr(message.pDescription.cast()) };
            out.push(text.to_string_lossy().into_owned());
        }
    }
    out
}

type Matrix = [f64; 16];

/// A camera that looks down its negative Z, with reversed depth and no far plane.
#[derive(Clone, Copy)]
struct Eye {
    place: [f64; 3],
    turn: f64,
    jitter: [f32; 2],
}

const NEAR: f64 = 0.1;

fn projection() -> Matrix {
    let y = 1.0 / 30f64.to_radians().tan();
    let x = y * HEIGHT as f64 / WIDTH as f64;
    [
        x, 0., 0., 0., 0., y, 0., 0., 0., 0., 0., -1., 0., 0., NEAR, 0.,
    ]
}

impl Eye {
    fn to_world(self) -> Matrix {
        let (sin, cos) = self.turn.sin_cos();
        let [x, y, z] = self.place;
        [
            cos, 0., -sin, 0., 0., 1., 0., 0., sin, 0., cos, 0., x, y, z, 1.,
        ]
    }

    fn to_clip(self) -> Matrix {
        multiply_4x4(&inverse_4x4(&self.to_world()).unwrap(), &projection())
    }

    /// `metres` is the engine's unit: its numbers are lengths divided by it.
    fn camera(self, before: Eye, metres: f64) -> rsf_camera_frame {
        let unit = |mut matrix: Matrix| {
            for value in &mut matrix[12..15] {
                *value /= metres;
            }
            matrix
        };
        let to_clip = |eye: Eye| {
            let view = inverse_4x4(&unit(eye.to_world())).unwrap();
            multiply_4x4(&view, &unit(projection()))
        };
        let narrow = |matrix: Matrix| matrix.map(|value| value as f32);
        let to_previous = multiply_4x4(&inverse_4x4(&to_clip(self)).unwrap(), &to_clip(before));
        rsf_camera_frame {
            struct_size: size_of::<rsf_camera_frame>() as u32,
            abi_version: RSF_GAME_CAMERA_ABI_VERSION,
            view_to_clip: narrow(unit(projection())),
            clip_to_view: narrow(inverse_4x4(&unit(projection())).unwrap()),
            view_to_world: narrow(unit(self.to_world())),
            world_to_view: narrow(inverse_4x4(&unit(self.to_world())).unwrap()),
            clip_to_previous_clip: narrow(to_previous),
            jitter_pixels: self.jitter,
            previous_jitter_pixels: before.jitter,
            render_width: EXTENT[0],
            render_height: EXTENT[1],
            output_width: EXTENT[0],
            output_height: EXTENT[1],
            near_plane: (NEAR / metres) as f32,
            depth_inverted: 1,
            ..Default::default()
        }
    }
}

fn apply(matrix: &Matrix, point: [f64; 3]) -> [f64; 4] {
    std::array::from_fn(|column| {
        (0..3)
            .map(|row| point[row] * matrix[row * 4 + column])
            .sum::<f64>()
            + matrix[12 + column]
    })
}

/// The view-space point a pixel shows at a depth along the view's axis.
fn seen(eye: Eye, x: usize, y: usize, depth: f64) -> [f64; 3] {
    let p = projection();
    let at = |pixel: usize, jitter: f32, size: usize| {
        (pixel as f64 + 0.5 - f64::from(jitter)) / size as f64 * 2.0 - 1.0
    };
    [
        at(x, eye.jitter[0], WIDTH) * depth / p[0],
        -at(y, eye.jitter[1], HEIGHT) * depth / p[5],
        -depth,
    ]
}

fn moving(x: usize, y: usize) -> bool {
    (20..36).contains(&x) && (10..26).contains(&y)
}

fn sky(y: usize) -> bool {
    y < 4
}

/// The depth of the still wall, and of the block that comes nearer by 0.12 a frame.
fn depth_at(x: usize, y: usize, frame: usize) -> f64 {
    if moving(x, y) {
        4.0 - 0.12 * frame as f64
    } else {
        6.0 + 0.05 * x as f64 + 0.03 * y as f64
    }
}

/// Current minus previous UV of what a pixel shows, and its change of depth (previous minus
/// current, view space). `None`: sky, which only turns.
fn moved(now: Eye, before: Eye, x: usize, y: usize, frame: usize) -> ([f64; 2], f64) {
    let step = if moving(x, y) { -0.12 } else { 0.0 };
    moved_by(step, now, before, [x, y], frame)
}

fn moved_by(step: f64, now: Eye, before: Eye, [x, y]: [usize; 2], frame: usize) -> ([f64; 2], f64) {
    let depth = if sky(y) { 1.0e9 } else { depth_at(x, y, frame) };
    let mut world = apply(&now.to_world(), seen(now, x, y, depth));
    // It moves along the axis of the camera of this frame.
    let back = apply(&now.to_world(), [0.0, 0.0, step]);
    for axis in 0..3 {
        world[axis] += back[axis] - now.place[axis];
    }
    let world = [world[0], world[1], world[2]];
    let uv = |eye: Eye| {
        let clip = apply(&eye.to_clip(), world);
        [clip[0] / clip[3] * 0.5 + 0.5, 0.5 - clip[1] / clip[3] * 0.5]
    };
    let current = seen(now, x, y, depth);
    let p = projection();
    let here = [
        current[0] * p[0] / depth * 0.5 + 0.5,
        0.5 - current[1] * p[5] / depth * 0.5,
    ];
    let was = uv(before);
    let previous = apply(&inverse_4x4(&before.to_world()).unwrap(), world);
    ([here[0] - was[0], here[1] - was[1]], previous[2] + depth)
}

const EYES: [Eye; 2] = [
    Eye {
        place: [1200.0, 3.0, -800.0],
        turn: 0.5,
        jitter: [0.25, -0.375],
    },
    Eye {
        place: [1200.02, 3.01, -800.03],
        turn: 0.504,
        jitter: [-0.4, 0.125],
    },
];

fn normal(x: usize, y: usize) -> [f64; 3] {
    // Every direction there is, and those on the axes.
    match (x, y) {
        (0, 5) => [0.0, 0.0, -1.0],
        (1, 5) => [0.0, 0.0, 1.0],
        (2, 5) => [-1.0, 0.0, 0.0],
        _ => {
            let (a, b) = (x as f64 * 0.61, y as f64 / HEIGHT as f64 * 2.0 - 1.0);
            let r = (1.0 - b * b).max(0.0).sqrt();
            [r * a.cos(), b, r * a.sin()]
        }
    }
}

fn albedo(x: usize, y: usize) -> [f32; 3] {
    [
        x as f32 / 63.0,
        y as f32 / 39.0,
        if x == 7 { 0.0 } else { 0.5 },
    ]
}

fn radiance(x: usize, y: usize) -> [f32; 3] {
    [0.1 + x as f32 * 0.5, 3.0, y as f32 * y as f32]
}

/// The textures of a frame, in the engine's unit.
struct Frame {
    textures: Vec<ID3D12Resource>,
    outputs: [ID3D12Resource; 2],
}

impl Frame {
    fn new(bench: &Bench, now: Eye, before: Eye, frame: usize, metres: f64, exposure: f32) -> Self {
        let flat = |v: [f32; 3], w: f32| [v[0], v[1], v[2], w];
        let textures = vec![
            bench.texture(|x, y| {
                // Reversed without a far plane: near over depth, in either unit.
                let depth = if sky(y) {
                    f64::INFINITY
                } else {
                    depth_at(x, y, frame)
                };
                [(NEAR / depth) as f32, 0.0, 0.0, 0.0]
            }),
            bench.texture(|x, y| {
                let (uv, change) = moved(now, before, x, y, frame);
                [uv[0] as f32, uv[1] as f32, (change / metres) as f32, 0.0]
            }),
            bench.texture(|x, y| flat(normal(x, y).map(|v| v as f32), x as f32 / 63.0)),
            bench.texture(|x, y| flat(albedo(x, y), 0.0)),
            bench.texture(|x, y| flat(albedo(y, x.min(39)), 0.0)),
            bench.texture(|x, y| {
                let lit = radiance(x, y).map(|v| v * exposure);
                flat(
                    lit,
                    if x == 3 {
                        f32::INFINITY
                    } else {
                        (x as f64 / metres) as f32
                    },
                )
            }),
            bench.texture(|x, y| {
                let lit = if (x, y) == (9, 9) {
                    [f32::NAN; 3]
                } else {
                    radiance(y, x)
                };
                flat(lit.map(|v| v * exposure), 0.0)
            }),
            bench.texture(|x, y| {
                [
                    if y == 7 {
                        -1.0
                    } else {
                        (y as f64 / metres) as f32
                    },
                    x as f32,
                    0.,
                    0.,
                ]
            }),
            bench.texture(|x, _| [if x > 50 { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]),
        ];
        Self {
            textures,
            outputs: [bench.output(), bench.output()],
        }
    }

    fn lent(&self, camera: &rsf_camera_frame, frame: u64) -> rsf_rr12_frame {
        let raw = |at: usize| self.textures[at].as_raw();
        rsf_rr12_frame {
            struct_size: size_of::<rsf_rr12_frame>() as u32,
            frame,
            camera,
            depth: raw(0),
            motion: raw(1),
            motion_to_uv: [1.0; 2],
            motion_camera_included: 1,
            normals: raw(2),
            diffuse_albedo: raw(3),
            specular_albedo: raw(4),
            diffuse: raw(5),
            specular: raw(6),
            specular_distance: raw(7),
            transparency: raw(8),
            diffuse_output: self.outputs[0].as_raw(),
            specular_output: self.outputs[1].as_raw(),
            flags: RSF_RR12_DIFFUSE_DISTANCE_IN_ALPHA,
            ..Default::default()
        }
    }
}

fn request(frame: u64, inputs: u32) -> rsf_rr12_request {
    rsf_rr12_request {
        struct_size: size_of::<rsf_rr12_request>() as u32,
        sr_backend: RSF_SR_FSR3,
        frame,
        inputs,
        render_width: EXTENT[0],
        render_height: EXTENT[1],
    }
}

const FULL: u32 = GEOMETRY | DIFFUSE | SPECULAR | RSF_RR_INPUT_TRANSPARENCY;

fn near(got: f32, want: f64, within: f64, what: &str) {
    assert!(
        (f64::from(got) - want).abs() <= within,
        "{what}: {got} for {want}"
    );
}

/// AMD's own decoding, from its manual.
fn decoded(uv: [f32; 2]) -> [f64; 3] {
    let [u, v] = uv.map(|value| f64::from(value) * 2.0 - 1.0);
    let mut n = [u, v, 1.0 - u.abs() - v.abs()];
    let t = (-n[2]).clamp(0.0, 1.0);
    n[0] -= n[0].signum() * t;
    n[1] -= n[1].signum() * t;
    let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
    n.map(|v| v / length)
}

fn two_frames(bench: &Bench, context: &Shared, metres: f64, inputs: u32, flags: u32) -> Vec<Frame> {
    let mut frames = Vec::new();
    for (index, (now, before)) in [(EYES[0], EYES[0]), (EYES[1], EYES[0])]
        .into_iter()
        .enumerate()
    {
        let exposure = [1.0, 4.0][index];
        let frame = Frame::new(bench, now, before, index, metres, exposure);
        let camera = now.camera(before, metres);
        let mut lent = frame.lent(&camera, 10 + index as u64);
        lent.flags |= flags;
        lent.view_space_to_meters = metres as f32;
        lent.pre_exposure = exposure;
        let decision = context.begin(&request(lent.frame, inputs)).unwrap();
        assert_eq!(decision.provider, RSF_RR_FSR);
        assert_eq!(
            (decision.denoise, decision.history_reset),
            (1, u32::from(index == 0))
        );
        assert_eq!(
            context.denoise(bench.list.as_raw(), &lent, index as u32),
            OK
        );
        bench.run();
        frames.push(frame);
    }
    frames
}

#[test]
fn amd_gets_depth_motion_and_surfaces_in_its_own_terms() {
    // Metres, and an engine that counts in centimetres.
    for (metres, told) in [(1.0, false), (0.01, false), (1.0, true)] {
        let bench = Bench::new();
        let context = bench.context(|_| {});
        let extra = if told { RSF_RR_INPUT_MOTION_DEPTH } else { 0 };
        let _frames = two_frames(&bench, &context, metres, FULL | extra, 0);
        let given = amd_state(|amd| std::mem::take(&mut amd.frames));
        assert_eq!(given.len(), 2);
        let last = &given[1];
        let [depth, motion, normals] = &last.textures;
        let depth = bench.read(depth, SAMPLED);
        let motion = bench.read(motion, WRITTEN);
        let normals = bench.read(normals, WRITTEN);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = y * WIDTH + x;
                let what = format!("{x},{y} in units of {metres}");
                let (uv, change) = moved(EYES[1], EYES[0], x, y, 1);
                if sky(y) {
                    // Behind the bound, so AMD passes it through.
                    assert!(depth[at][0] < -last.bounds[1], "{what}");
                    assert_eq!(motion[at][2], 0.0);
                } else {
                    let wanted = -depth_at(x, y, 1);
                    near(depth[at][0], wanted, 2e-4, &what);
                    // The change of a block that moves itself is read from the last depth, or told.
                    // The test's block faces the camera and keeps its place on the screen in either
                    // frame, so its last depth is off by the camera's turn, and its rim was wall.
                    // The camera alone would give a tenth of the change; that is what is left where
                    // a block that comes straight at the camera does not move on the screen.
                    let read = moving(x, y) && !told;
                    let rim = !(22..34).contains(&x) || !(12..24).contains(&y);
                    let still = moved_by(0.0, EYES[1], EYES[0], [x, y], 1).0;
                    let own = ((uv[0] - still[0]) * WIDTH as f64)
                        .hypot((uv[1] - still[1]) * HEIGHT as f64);
                    if !(read && (rim || own < 0.1)) {
                        let what = format!("change of depth at {what}");
                        near(motion[at][2], change, if read { 0.02 } else { 2e-3 }, &what);
                    }
                }
                // Previous minus current; a hundredth of a pixel.
                near(motion[at][0], -uv[0], 0.01 / WIDTH as f64, &what);
                near(motion[at][1], -uv[1], 0.01 / HEIGHT as f64, &what);
                let (got, want) = (decoded([normals[at][0], normals[at][1]]), normal(x, y));
                let along: f64 = got.iter().zip(want).map(|(a, b)| a * b).sum();
                assert!(along > 0.9999, "{what}: {got:?} for {want:?}");
                near(normals[at][2], x as f64 / 63.0, 1e-3, &what);
                assert_eq!(normals[at][3] > 0.0, x > 50, "{what}");
            }
        }
        // Where the camera was, from the transform alone: the matrices are 32-bit floats of a
        // place 1400 metres from the origin.
        for (axis, want) in [-0.02, -0.01, 0.03].into_iter().enumerate() {
            near(last.delta[axis], want, 1e-3, "camera");
        }
        assert_eq!(given[0].delta, [0.0; 3]);
        // Lengths in metres, and every point where it was in clip space.
        let wide = |matrix: &[f32; 16]| matrix.map(f64::from);
        let clip = multiply_4x4(&wide(&last.view), &wide(&last.projection));
        let point = apply(&EYES[1].to_world(), seen(EYES[1], 30, 20, 5.0));
        let clip = apply(&clip, [point[0], point[1], point[2]]);
        near((clip[3]) as f32, 5.0, 2e-3, "w");
        near((clip[2]) as f32, NEAR, 1e-4, "z");
        assert_eq!(last.jitter, EYES[1].jitter);
        assert_eq!((last.size, last.bounds[0]), (EXTENT, 0.0));
        assert_eq!([given[0].index, given[1].index], [1, 2]);
        let reset = FFX_DENOISER_DISPATCH_RESET as u32;
        assert_eq!([given[0].flags, given[1].flags], [reset, 0]);
    }
}

#[test]
fn signals_reach_amd_without_albedo_and_come_back_as_they_were_given() {
    let has = RSF_RR12_DIFFUSE_HAS_ALBEDO | RSF_RR12_SPECULAR_HAS_ALBEDO;
    for flags in [0, has] {
        let bench = Bench::new();
        let context = bench.context(|_| {});
        let frames = two_frames(&bench, &context, 0.5, FULL, flags);
        let given = amd_state(|amd| std::mem::take(&mut amd.frames));
        let last = &given[1];
        let (create, both) = (amd_state(|amd| amd.created.clone()), 16 | 32);
        assert_eq!(create, [(both, EXTENT, 0, 40)]);
        assert_eq!(
            last.chain,
            [
                RSF_FFX_DISPATCH_DENOISER as u64,
                RSF_FFX_DISPATCH_DENOISER_INDIRECT_DIFFUSE as u64,
                RSF_FFX_DISPATCH_DENOISER_INDIRECT_SPECULAR as u64,
            ]
        );
        let albedos: Vec<_> = last
            .albedos
            .iter()
            .map(|it| bench.read(it, WRITTEN))
            .collect();
        let noisy: Vec<_> = last
            .noisy
            .iter()
            .map(|it| bench.read(it, WRITTEN))
            .collect();
        let back: Vec<_> = frames[1]
            .outputs
            .iter()
            .map(|it| bench.read(&it.cast().unwrap(), WRITTEN))
            .collect();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let at = y * WIDTH + x;
                for signal in 0..2 {
                    let what = format!("signal {signal} at {x},{y}, flags {flags}");
                    let (surface, lit, distance) = if signal == 0 {
                        (
                            albedo(x, y),
                            radiance(x, y),
                            if x == 3 { 65504.0 } else { x as f32 },
                        )
                    } else {
                        let lit = if (x, y) == (9, 9) {
                            [0.0; 3]
                        } else {
                            radiance(y, x)
                        };
                        let miss = y == 7;
                        (
                            albedo(y, x.min(39)),
                            lit,
                            if miss { 65504.0 } else { y as f32 },
                        )
                    };
                    for c in 0..3 {
                        let root = f64::from(surface[c].min(1.0)).sqrt();
                        near(albedos[signal][at][c], root, 1.1e-3, &what);
                        // In the exposure of the history's first frame, which was one.
                        let bare = if flags == 0 {
                            lit[c]
                        } else {
                            lit[c] / surface[c].max(0.01)
                        };
                        let bare = f64::from(bare.min(65504.0));
                        near(noisy[signal][at][c], bare, bare * 2e-3, &what);
                        // In the exposure of this frame, which is four.
                        let lost = flags != 0 && lit[c] / surface[c].max(0.01) > 65504.0;
                        if !lost {
                            let want = f64::from(lit[c] * 4.0);
                            near(back[signal][at][c], want, want * 3e-3, &what);
                        }
                    }
                    near(noisy[signal][at][3], f64::from(distance), 0.02, &what);
                    assert_eq!(back[signal][at][3], 1.0);
                }
            }
        }
    }
}

#[test]
fn reflections_alone_make_a_context_for_them_alone() {
    let bench = Bench::new();
    let context = bench.context(|_| {});
    two_frames(&bench, &context, 1.0, GEOMETRY | SPECULAR, 0);
    let given = amd_state(|amd| std::mem::take(&mut amd.frames));
    assert_eq!(
        amd_state(|amd| amd.created[0].0),
        FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR as u32
    );
    assert_eq!(
        given[1].chain[1..],
        [RSF_FFX_DISPATCH_DENOISER_INDIRECT_SPECULAR as u64]
    );
    assert_eq!(given[1].albedo_given, [false, true]);
    assert_eq!(given[1].noisy.len(), 1);
}

#[test]
fn a_gap_a_cut_and_another_size_start_the_history_again() {
    let bench = Bench::new();
    let context = bench.context(|parts| parts.max = [128, 80]);
    let camera = EYES[0].camera(EYES[0], 1.0);
    let frame = Frame::new(&bench, EYES[0], EYES[0], 0, 1.0, 1.0);
    let run = |number: u64, flags: u32, exposure: f32| {
        let mut lent = frame.lent(&camera, number);
        lent.flags |= flags;
        lent.pre_exposure = exposure;
        context.begin(&request(number, FULL)).unwrap();
        assert_eq!(context.denoise(bench.list.as_raw(), &lent, 0), OK);
        bench.run();
        amd_state(|amd| amd.frames.last().unwrap().flags) & FFX_DENOISER_DISPATCH_RESET as u32
    };
    assert_eq!(run(1, 0, 1.0), 1);
    assert_eq!(run(2, 0, 1.0), 0);
    assert_eq!(run(3, RSF_RR12_RESET, 1.0), 1);
    assert_eq!(run(4, 0, 2.0), 0);
    assert_eq!(run(6, 0, 1.0), 1, "a frame was left out");
    assert_eq!(run(7, 0, 100.0), 1, "the exposure left the history's range");
    // Another size within the context's.
    let mut smaller = camera;
    (smaller.render_width, smaller.render_height) = (48, 30);
    let mut lent = frame.lent(&smaller, 8);
    let mut asked = request(8, FULL);
    (asked.render_width, asked.render_height) = (48, 30);
    context.begin(&asked).unwrap();
    assert_eq!(context.denoise(bench.list.as_raw(), &lent, 0), OK);
    bench.run();
    let (size, flags) = amd_state(|amd| {
        let last = amd.frames.last().unwrap();
        (last.size, last.flags)
    });
    assert_eq!((size, flags), ([48, 30], 1));
    assert_eq!(amd_state(|amd| amd.created.len()), 1);
    // Larger than the context was made for.
    (asked.frame, asked.render_width) = (9, 129);
    assert_eq!(context.begin(&asked).err(), Some(STALE_RESOURCES));
    // A frame nobody decided, and one that was done.
    lent.frame = 9;
    assert_eq!(context.denoise(bench.list.as_raw(), &lent, 0), NOT_READY);
    lent.frame = 8;
    assert_eq!(context.denoise(bench.list.as_raw(), &lent, 0), NOT_READY);
}

#[test]
fn a_promise_that_is_not_kept_ends_the_provider_until_it_is_chosen_again() {
    let bench = Bench::new();
    let context = bench.context(|_| {});
    let camera = EYES[0].camera(EYES[0], 1.0);
    let frame = Frame::new(&bench, EYES[0], EYES[0], 0, 1.0, 1.0);
    let attempt = |number: u64, change: &dyn Fn(&mut rsf_rr12_frame)| {
        let mut lent = frame.lent(&camera, number);
        change(&mut lent);
        let decision = context.begin(&request(number, FULL)).unwrap();
        assert_eq!(decision.provider, RSF_RR_FSR);
        let result = context.denoise(bench.list.as_raw(), &lent, 0);
        bench.run();
        let after = context.begin(&request(number + 1, FULL)).unwrap();
        context.common.set_settings(Settings::default());
        (result, after)
    };
    let flat = rsf_camera_frame {
        view_to_clip: [1.0; 16],
        ..camera
    };
    let changes: [&dyn Fn(&mut rsf_rr12_frame); 4] = [
        &|lent| lent.normals = std::ptr::null_mut(),
        &|lent| lent.specular_output = lent.specular,
        &|lent| lent.diffuse_output = std::ptr::null_mut(),
        &|lent| lent.camera = &flat,
    ];
    for (at, change) in changes.iter().enumerate() {
        let (result, after) = attempt(at as u64 * 10 + 1, change);
        assert_eq!(result, INVALID_ARGUMENT, "{at}");
        assert_eq!((after.provider, after.raw_signals), (RSF_RR_OFF, 0));
        assert_eq!(
            (after.reason, after.history_reset),
            (RSF_RR_REASON_FAILED, 1)
        );
    }
    // AMD's library refuses the frame: the same, and the list stays sound.
    amd_state(|amd| amd.refuse_dispatch = true);
    let (result, after) = attempt(91, &|_| {});
    assert_eq!(result, rsf_game_sys::backend_result::FEATURE_FAILED);
    assert_eq!(after.reason, RSF_RR_REASON_FAILED);
    amd_state(|amd| amd.refuse_dispatch = false);
    assert_eq!(attempt(101, &|_| {}).0, OK);
}

#[test]
fn a_context_amd_does_not_make_never_asks_for_raw_rays() {
    let bench = Bench::new();
    let context = bench.context(|_| {});
    amd_state(|amd| amd.refuse_create = true);
    let decision = context.begin(&request(1, FULL)).unwrap();
    assert_eq!((decision.provider, decision.raw_signals), (RSF_RR_OFF, 0));
    assert_eq!(
        (decision.reason, decision.denoise),
        (RSF_RR_REASON_FAILED, 0)
    );
}

#[test]
fn a_provider_switched_off_goes_once_its_lists_have_run() {
    let bench = Bench::new();
    let context = bench.context(|_| {});
    two_frames(&bench, &context, 1.0, FULL, 0);
    let off = Settings {
        choice: RSF_RR_OFF,
        ..Settings::default()
    };
    context.common.set_settings(off);
    // The frame that was decided stays decided.
    assert_eq!(
        context.begin(&request(11, FULL)).unwrap().provider,
        RSF_RR_FSR
    );
    let decision = context.begin(&request(12, FULL)).unwrap();
    assert_eq!((decision.provider, decision.history_reset), (RSF_RR_OFF, 1));
    assert_eq!(context.begin(&request(13, FULL)).unwrap().history_reset, 0);
    let lent = |frame| rsf_rr12_frame {
        frame,
        ..Default::default()
    };
    // Slots 0 and 1 used it.
    let upscale = |frame, slot| context.upscale(&lent(frame), frame, slot, false);
    assert!(upscale(13, 0).unwrap().is_none());
    assert_eq!((context.retired(), amd_state(|amd| amd.destroyed)), (1, 0));
    assert!(upscale(13, 1).unwrap().is_none());
    assert_eq!((context.retired(), amd_state(|amd| amd.destroyed)), (0, 1));
    assert_eq!(upscale(14, 1).err(), Some(NOT_READY));
}

#[test]
fn values_are_handed_over_once_and_go_back_to_amds() {
    let bench = Bench::new();
    let context = bench.context(|_| {});
    let mut settings = Settings::default();
    settings.fsr[1] = Some(0.75);
    context.common.set_settings(settings);
    two_frames(&bench, &context, 1.0, FULL, 0);
    let bias = FFX_API_CONFIGURE_DENOISER_KEY_STABILITY_BIAS as u64;
    assert_eq!(
        amd_state(|amd| std::mem::take(&mut amd.configured)),
        [(bias, 0.75)]
    );
    assert_eq!(context.common.shown().fsr_defaults.unwrap()[1], 0.02);
    context.common.set_settings(Settings::default());
    let camera = EYES[0].camera(EYES[0], 1.0);
    let frame = Frame::new(&bench, EYES[0], EYES[0], 0, 1.0, 1.0);
    context.begin(&request(12, FULL)).unwrap();
    assert_eq!(
        context.denoise(bench.list.as_raw(), &frame.lent(&camera, 12), 2),
        OK
    );
    bench.run();
    assert_eq!(
        amd_state(|amd| std::mem::take(&mut amd.configured)),
        [(bias, 0.02)]
    );
}

#[test]
fn settings_are_kept_and_a_wrong_line_in_the_file_is_not_taken() {
    let bench = Bench::new();
    let ini = crate::temporary_ini::TemporaryIni::new("rays", "settings");
    let start = || {
        let parts = Parts::bare(bench.device.clone(), EXTENT, [card(), card()]);
        Shared::from(parts.stored(ini.wide(), "Rendering"))
    };
    assert_eq!(start().common.settings(), Settings::default());
    let mut settings = Settings {
        choice: RSF_RR_FSR,
        dlss_preset: 6,
        fsr_jitter_as_in_sample: true,
        ..Settings::default()
    };
    settings.fsr[2] = Some(65504.0);
    settings.fsr[5] = Some(0.025);
    // By the overlay, as a player does it, then by the interface.
    let context = start();
    let panel = Panel::of(vec![context.common.clone()]);
    panel.apply(&rsf_overlay_intent {
        rr_changed: 1,
        rr_choice: RSF_RR_FSR,
        ..Default::default()
    });
    assert_eq!(start().common.settings().choice, RSF_RR_FSR);
    context.common.set_settings(settings);
    assert_eq!(start().common.settings(), settings);
    let text = ini.contents().unwrap().unwrap();
    assert!(text.contains("RayReconstruction=3"), "{text}");
    let other = text.replace("RayReconstruction=3", "RayReconstruction=9");
    std::fs::write(ini.path(), other.replace("=25", "=99999")).unwrap();
    let read = start().common.settings();
    assert_eq!((read.choice, read.fsr[5]), (RSF_RR_AUTO, None));
    assert_eq!((read.dlss_preset, read.fsr[2]), (6, Some(65504.0)));
}

#[test]
fn the_overlay_offers_what_the_card_can_run_and_says_why_not() {
    let bench = Bench::new();
    let mut parts = Parts::bare(bench.device.clone(), EXTENT, nvidia());
    parts.settings.dlss_preset = 5;
    let context = Shared::from(parts);
    let mut stats = rsf_overlay_stats::default();
    Panel::of(Vec::new()).attach(&mut stats);
    assert_eq!(
        stats.rr_choices, 0,
        "no engine with traced rays, no section"
    );
    let asked = rsf_rr12_request {
        sr_backend: RSF_SR_DLSS,
        ..request(1, EVERYTHING)
    };
    context.begin(&asked).unwrap();
    let panel = Panel::of(vec![context.common.clone()]);
    panel.attach(&mut stats);
    assert_eq!((stats.rr_choices, stats.rr_offered), (0b1111, 0b0111));
    assert_eq!(
        (stats.rr_requested, stats.rr_effective),
        (RSF_RR_AUTO, RSF_RR_DLSS)
    );
    assert_eq!((stats.rr_dlss_preset, stats.rr_option_count), (5, 0));
    let said = |text| unsafe { std::ffi::CStr::from_ptr(text) }.to_str().unwrap();
    assert_eq!(said(stats.rr_reasons[RSF_RR_FSR as usize]), "Another card.");
    assert_eq!(said(stats.rr_status), "DLSS Ray Reconstruction runs.");
}

#[test]
fn the_joint_provider_gets_its_guides_or_the_frame_is_refused() {
    let bench = Bench::new();
    let context = bench.context(|parts| {
        parts.capabilities = nvidia();
        parts.settings.dlss_preset = 6;
    });
    let camera = EYES[0].camera(EYES[0], 1.0);
    let frame = Frame::new(&bench, EYES[0], EYES[0], 0, 1.0, 1.0);
    let begin = |number| {
        let asked = rsf_rr12_request {
            sr_backend: RSF_SR_AUTO,
            ..request(number, EVERYTHING)
        };
        context.begin(&asked).unwrap()
    };
    let decision = begin(1);
    assert_eq!((decision.kind, decision.denoise), (RSF_RR_KIND_JOINT, 0));
    let lent = frame.lent(&camera, 1);
    let (guides, preset) = context.upscale(&lent, 1, 0, true).unwrap().unwrap();
    assert_eq!(
        (guides.normals, guides.roughness),
        (lent.normals, std::ptr::null_mut())
    );
    assert_eq!(
        (guides.specular_hit_distance, preset),
        (lent.specular_distance, 6)
    );
    // Asked to denoise, it says no: that is not how this one works.
    assert_eq!(context.denoise(bench.list.as_raw(), &lent, 0), NOT_READY);
    assert_eq!(
        context.upscale(&lent, 1, 0, false).err(),
        Some(INVALID_ARGUMENT)
    );
    context.upscaled(true);
    assert_eq!(begin(2).provider, RSF_RR_DLSS);
    context.upscaled(false);
    let decision = begin(3);
    assert_eq!(
        (decision.reason, decision.raw_signals),
        (RSF_RR_REASON_FAILED, 0)
    );
}

#[test]
fn amds_answer_decides_and_another_makers_card_is_named_as_the_reason() {
    let bench = Bench::new();
    let (there, capability) = library(1, &bench.device, true);
    assert!(there.is_some() && capability.text.contains("1.2.1"));
    drop(there);
    let (none, capability) = library(0, &bench.device, true);
    assert!(none.is_none());
    assert_eq!(capability.reason, RSF_RR_REASON_REFUSED);
    let (none, capability) = library(0, &bench.device, false);
    assert!(none.is_none());
    assert_eq!(capability.reason, RSF_RR_REASON_CARD);
    let log = Log::new(None, std::ptr::null_mut());
    let device = bench.device.as_raw();
    let open = |amd| fsr::Library::open(c"C:\\nowhere".as_ptr(), device, amd, false, log).1;
    assert_eq!(open(true).reason, RSF_RR_REASON_RUNTIME_MISSING);
    assert_eq!(open(false).reason, RSF_RR_REASON_CARD);
}
