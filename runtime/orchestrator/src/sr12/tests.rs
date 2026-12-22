// SPDX-License-Identifier: MIT
// Synthetic D3D12 SR contracts: recording native fakes and reference-counted fake COM objects.
// No D3D12 device, shader compiler or vendor SDK is involved, so these establish admission,
// ownership, ordering, history and handoff policy only.
use super::*;
use crate::com_ref::test::{Fake as ComHeader, release};
use crate::sys::rsf_dlss_setup;
use std::cell::{Cell, RefCell};

// Read only through com_ref's COM calls.
#[repr(C)]
struct Fake {
    com: ComHeader,
    name: String,
    desc: TextureDesc,
    device: Cell<usize>,
}

// The header is the first field of the enclosing fake allocation.
unsafe fn last_release(header: *mut ComHeader) {
    event(format!(
        "release {}",
        unsafe { &*header.cast::<Fake>() }.name
    ));
}

fn fake(name: &str, desc: TextureDesc, device: Handle) -> Handle {
    Box::into_raw(Box::new(Fake {
        com: ComHeader::with_last_release(Some(last_release)),
        name: name.to_owned(),
        desc,
        device: Cell::new(device as usize),
    }))
    .cast()
}

fn object<'a>(handle: Handle) -> &'a Fake {
    unsafe { &*handle.cast::<Fake>() }
}

fn name(handle: Handle) -> String {
    if handle.is_null() {
        "null".into()
    } else {
        object(handle).name.clone()
    }
}

fn texture(width: u64, height: u32, format: u32, srv_format: u32) -> TextureDesc {
    TextureDesc {
        width,
        height,
        dimension: TEXTURE2D,
        array_size: 1,
        samples: 1,
        format,
        srv_format,
    }
}

#[derive(Default)]
struct World {
    events: Vec<String>,
    logs: Vec<String>,
    device: usize,
    created: usize,
    vendor_result: i32,
    plan: (u32, u32),
    capture_enabled: bool,
    capture_wants: bool,
    sharpen_result: i32,
    readback: Vec<u8>,
    // The reactive and transparency masks of the last vendor evaluation, by name, with their
    // states and extents.
    masks: Vec<String>,
    // The pre-exposure and the bias mask of the last DLSS evaluation.
    extras: (f32, String),
    // The guides of the last DLSS evaluation, empty without any.
    guides: Vec<String>,
    reconstruction_preset: u32,
    meters: f32,
    // The motion the last DLSS evaluation read, and its scale.
    motion: (String, [f32; 2]),
    // Dynamic resolution and the largest render extent the last session was made with.
    session_extent: (u32, u32, u32),
}

thread_local! {
    static WORLD: RefCell<World> = RefCell::new(World { sharpen_result: 1, ..World::default() });
}

fn event(text: String) {
    WORLD.with(|world| world.borrow_mut().events.push(text));
}

fn take_events() -> Vec<String> {
    WORLD.with(|world| std::mem::take(&mut world.borrow_mut().events))
}

fn with<T>(f: impl FnOnce(&mut World) -> T) -> T {
    WORLD.with(|world| f(&mut world.borrow_mut()))
}

fn created(prefix: &str, desc: TextureDesc) -> Handle {
    let (device, index) = with(|world| {
        world.created += 1;
        (world.device, world.created)
    });
    fake(&format!("{prefix}{index}"), desc, device as Handle)
}

const DLSS_CONTEXT: usize = 0x5100;
const SESSION: usize = 0x5200;
const CAPTURE: usize = 0x5300;
const SHARPEN: usize = 0x5400;

pub(super) unsafe extern "C" fn dlss_create(
    _: Handle,
    _: *const rsf_dlss_setup,
    out: *mut Handle,
) -> i32 {
    event("dlss-create".into());
    unsafe { out.write(DLSS_CONTEXT as Handle) };
    OK
}
pub(super) unsafe extern "C" fn dlss_create_shared(
    _: Handle,
    _: *const rsf_dlss_setup,
    _: Handle,
    out: *mut Handle,
) -> i32 {
    event("dlss-create-shared".into());
    unsafe { out.write(DLSS_CONTEXT as Handle) };
    OK
}
pub(super) unsafe extern "C" fn dlss_create_registered(
    _: Handle,
    _: *const rsf_dlss_setup,
    _: Handle,
    out: *mut Handle,
) -> i32 {
    event("dlss-create-registered".into());
    unsafe { out.write(DLSS_CONTEXT as Handle) };
    OK
}
pub(super) unsafe extern "C" fn dlss_plan(
    _: Handle,
    w: u32,
    h: u32,
    q: u32,
    rw: *mut u32,
    rh: *mut u32,
) -> i32 {
    event(format!("dlss-plan {w}x{h} q{q}"));
    let (width, height) = with(|world| world.plan);
    unsafe {
        rw.write(width);
        rh.write(height);
    }
    OK
}
pub(super) unsafe extern "C" fn dlss_set_sdr(_: Handle, sdr: u32) {
    event(format!("dlss-sdr {sdr}"));
}
pub(super) unsafe fn dlss_set_reconstruction_preset(_: Handle, preset: u32) {
    with(|world| world.reconstruction_preset = preset);
}
pub(super) unsafe fn dlss_reconstructed(_: Handle) -> bool {
    with(|world| !world.guides.is_empty())
}
pub(super) unsafe fn dlss_evaluate(
    _: Handle,
    list: Handle,
    frame: *const rsf_sr_frame,
    extras: &Extras,
) -> i32 {
    with(|world| {
        let frame = unsafe { &*frame };
        world.meters = frame.view_space_to_meters;
        world.motion = (
            name(frame.motion.resource),
            [frame.motion_scale_x, frame.motion_scale_y],
        );
        world.extras = (frame.pre_exposure, name(extras.bias));
        world.guides = extras.guides.map_or_else(Vec::new, |guides| {
            [
                guides.diffuse_albedo,
                guides.specular_albedo,
                guides.normals,
                guides.roughness,
                guides.specular_hit_distance,
                guides.specular_motion,
            ]
            .map(name)
            .to_vec()
        });
    });
    unsafe { evaluated(list, frame) }
}
pub(super) unsafe extern "C" fn session_evaluate(
    _: Handle,
    list: Handle,
    frame: *const rsf_sr_frame,
) -> i32 {
    unsafe { evaluated(list, frame) }
}
unsafe fn evaluated(list: Handle, frame: *const rsf_sr_frame) -> i32 {
    let frame = unsafe { &*frame };
    event(format!(
        "evaluate {} reset={} color={} output={} exposure={}",
        name(list),
        frame.reset,
        name(frame.color.resource),
        name(frame.output.resource),
        name(frame.exposure.resource)
    ));
    let masks = [&frame.reactive, &frame.transparency].map(|mask| {
        format!(
            "{} {:#x} {}x{}",
            name(mask.resource),
            mask.state,
            mask.width,
            mask.height
        )
    });
    with(|world| {
        world.masks = masks.to_vec();
        world.vendor_result
    })
}
pub(super) unsafe fn dlss_evaluate_borrowed(
    context: Handle,
    list: Handle,
    frame: *const rsf_sr_frame,
    _: Handle,
    extras: &Extras,
) -> i32 {
    event("borrowed".into());
    unsafe { dlss_evaluate(context, list, frame, extras) }
}
pub(super) unsafe extern "C" fn dlss_present(_: Handle, _: Handle, _: u32, _: u32, _: u32) -> i32 {
    event("dlss-present".into());
    OK
}
pub(super) unsafe extern "C" fn dlss_destroy(_: Handle) {
    event("dlss-destroy".into());
}
pub(super) unsafe extern "C" fn session_create(
    setup: *const rsf_sr_session_setup,
    out: *mut Handle,
) -> i32 {
    let open = unsafe { &(*setup).open };
    event(format!(
        "session-create hdr={} auto={}",
        open.hdr, open.auto_exposure
    ));
    with(|world| {
        world.session_extent = (
            open.dynamic_resolution,
            open.max_render_width,
            open.max_render_height,
        );
    });
    unsafe { out.write(SESSION as Handle) };
    OK
}
pub(super) unsafe extern "C" fn session_select(
    _: Handle,
    backend: u32,
    quality: u32,
    _: u64,
) -> i32 {
    event(format!("session-select {backend} q{quality}"));
    OK
}
pub(super) unsafe extern "C" fn session_get_status(
    _: *const c_void,
    status: *mut rsf_sr_session_status,
) -> i32 {
    let (width, height) = with(|world| world.plan);
    unsafe {
        (*status).render_width = width;
        (*status).render_height = height;
    }
    OK
}
pub(super) unsafe fn warm_up_session(
    _: Handle,
    _: Handle,
    render: (u32, u32),
    output: (u32, u32),
    manual_exposure: bool,
    _: &Log,
) -> i32 {
    event(format!(
        "warm-up {}x{} -> {}x{} manual {manual_exposure}",
        render.0, render.1, output.0, output.1
    ));
    OK
}
pub(super) unsafe extern "C" fn session_destroy(_: Handle) {
    event("session-destroy".into());
}
pub(super) unsafe fn create_pipeline(
    _: Handle,
    _: rsf_backend_log_fn,
    _: Handle,
) -> Option<(Handle, Handle)> {
    Some((
        created("root", TextureDesc::default()),
        created("pipeline", TextureDesc::default()),
    ))
}
pub(super) unsafe fn create_spatial_pipeline(
    _: Handle,
    root: Handle,
    _: rsf_backend_log_fn,
    _: Handle,
) -> Handle {
    event(format!("spatial-pipeline on {}", name(root)));
    created("spatial", TextureDesc::default())
}
pub(super) unsafe extern "C" fn create_heap(_: Handle) -> Handle {
    created("heap", TextureDesc::default())
}
pub(super) unsafe extern "C" fn create_texture(_: Handle, w: u32, h: u32, format: u32) -> Handle {
    event(format!("texture {w}x{h} f{format}"));
    created("texture", texture(u64::from(w), h, format, format))
}
pub(super) unsafe extern "C" fn create_exposure_texture(_: Handle) -> Handle {
    event("unit-exposure".into());
    created("exposure", texture(1, 1, R32_FLOAT, R32_FLOAT))
}
pub(super) unsafe extern "C" fn create_exposure_upload(_: Handle, bytes: u64) -> Handle {
    assert_eq!(bytes, EXPOSURE_UPLOAD_BYTES);
    created("upload", TextureDesc::default())
}
pub(super) unsafe extern "C" fn write_exposure_upload(upload: Handle, value: f32) -> i32 {
    assert!(name(upload).starts_with("upload"));
    assert_eq!(value, 1.0);
    1
}
pub(super) unsafe extern "C" fn create_readback(_: Handle, bytes: u64) -> Handle {
    event(format!("readback {bytes}"));
    created("readback", TextureDesc::default())
}
pub(super) unsafe fn describe_stub(resource: Handle) -> TextureDesc {
    event(format!("describe {}", name(resource)));
    object(resource).desc
}
pub(super) unsafe extern "C" fn owned_by(child: Handle, device: Handle) -> i32 {
    i32::from(object(child).device.get() == device as usize)
}
pub(super) unsafe extern "C" fn write_srv(
    _: Handle,
    heap: Handle,
    index: u32,
    resource: Handle,
    format: u32,
) {
    event(format!(
        "srv {} {index} {} f{format}",
        name(heap),
        name(resource)
    ));
}
pub(super) unsafe extern "C" fn write_uav(
    _: Handle,
    heap: Handle,
    index: u32,
    resource: Handle,
    format: u32,
) {
    event(format!(
        "uav {} {index} {} f{format}",
        name(heap),
        name(resource)
    ));
}
pub(super) unsafe fn dispatch(
    list: Handle,
    heap: Handle,
    _: Handle,
    _: Handle,
    constants: &[u32],
    x: u32,
    y: u32,
) {
    let c = constants;
    if c.get(7) == Some(&2) {
        assert_eq!((x, y), (1, 1));
        event("initialize motion rejection flag".to_owned());
        return;
    }
    event(format!(
        "dispatch {} {} {x}x{y} extent={}x{} scale={},{} inputs_only={} external={}",
        name(list),
        name(heap),
        c[0],
        c[1],
        f32::from_bits(c[2]),
        f32::from_bits(c[3]),
        c[4],
        c[5]
    ));
}
pub(super) unsafe extern "C" fn transition(_: Handle, resource: Handle, before: u32, after: u32) {
    event(format!(
        "transition {} {before:#x}->{after:#x}",
        name(resource)
    ));
}
pub(super) unsafe extern "C" fn copy_region(
    _: Handle,
    target: Handle,
    source: Handle,
    w: u32,
    h: u32,
) {
    event(format!("copy {}<-{} {w}x{h}", name(target), name(source)));
}
pub(super) unsafe extern "C" fn copy_unit_exposure(_: Handle, target: Handle, _: Handle) {
    event(format!("copy-exposure {}", name(target)));
}
pub(super) unsafe extern "C" fn copy_tile(
    _: Handle,
    _: Handle,
    offset: u64,
    source: Handle,
    format: u32,
    x: u32,
    y: u32,
) {
    event(format!("tile {offset} {} {format} {x},{y}", name(source)));
}
pub(super) unsafe extern "C" fn map(_: Handle, bytes: u64) -> *const u8 {
    with(|world| {
        world.readback.resize(bytes as usize, 0);
        world.readback.as_ptr()
    })
}
pub(super) unsafe extern "C" fn unmap(_: Handle) {}
pub(super) unsafe extern "C" fn depth_domains(pass: *const Pass) -> u32 {
    unsafe { (*pass).depth_domains.domain_count }
}
pub(super) extern "C" fn capture_create() -> Handle {
    CAPTURE as Handle
}
pub(super) unsafe extern "C" fn capture_destroy(_: Handle) {
    event("capture-destroy".into());
}
pub(super) unsafe extern "C" fn capture_enabled(_: Handle) -> i32 {
    i32::from(with(|world| world.capture_enabled))
}
pub(super) unsafe extern "C" fn capture_configure(
    _: Handle,
    directory: *const c_char,
    _: u64,
    frames: u32,
) -> i32 {
    i32::from(!directory.is_null() && frames > 0)
}
pub(super) unsafe extern "C" fn capture_flush(_: Handle, slot: u32) -> i32 {
    event(format!("flush {slot:#x}"));
    1
}
pub(super) unsafe extern "C" fn capture_record(
    _: Handle,
    _: Handle,
    source: Handle,
    state: u32,
    record: *const rsf_frame_record,
    role: *const c_char,
    slot: u32,
    ordinal: u32,
    _: u32,
    _: u32,
) -> i32 {
    let role = unsafe { CStr::from_ptr(role) }.to_string_lossy();
    let frame = unsafe { (*record).frame_id };
    if unsafe { (*record).flags } & RSF_FRAME_FLAG_AMBIGUOUS_ID != 0 {
        event(format!("ambiguous readback {frame} {role}"));
    }
    event(format!(
        "record {role} {} {state:#x} frame={frame} slot={slot} ordinal={ordinal}",
        name(source)
    ));
    1
}
pub(super) unsafe extern "C" fn capture_event(
    _: Handle,
    _: *const rsf_frame_record,
    _: *const c_char,
    _: u64,
    _: u32,
    _: i32,
) -> i32 {
    1
}
pub(super) unsafe extern "C" fn capture_wants(_: Handle, _: u64) -> i32 {
    i32::from(with(|world| world.capture_wants))
}
pub(super) unsafe extern "C" fn capture_force_reset(_: Handle, _: u64) -> i32 {
    0
}
pub(super) extern "C" fn sharpen_create() -> Handle {
    SHARPEN as Handle
}
pub(super) unsafe extern "C" fn sharpen_destroy(_: Handle) {
    event("sharpen-destroy".into());
}
pub(super) unsafe extern "C" fn sharpen_run(
    _: Handle,
    _: Handle,
    output: Handle,
    _: Handle,
    _: Handle,
    _: Handle,
    _: *const rsf_sharpening_options,
    _: u32,
    _: u32,
    _: f32,
    _: f32,
    _: u32,
) -> i32 {
    event(format!("sharpen {}", name(output)));
    with(|world| world.sharpen_result)
}
pub(super) unsafe extern "C" fn dump_begin_record(record: *const rsf_frame_record, _: u32) -> i32 {
    let record = unsafe { &*record };
    if record.flags & RSF_FRAME_FLAG_AMBIGUOUS_ID != 0 {
        event(format!("ambiguous begin {}", record.frame_id));
        return 1;
    }
    0
}
pub(super) unsafe extern "C" fn dump_pass_metadata(_: *const Pass) {}
pub(super) unsafe extern "C" fn dump_sr_frame(_: *const rsf_sr_frame, _: u32, _: u32) {}
pub(super) unsafe extern "C" fn dump_result(
    record: *const rsf_frame_record,
    _: *const c_char,
    _: u32,
    _: i32,
) {
    let record = unsafe { &*record };
    if record.flags & RSF_FRAME_FLAG_AMBIGUOUS_ID != 0 {
        event(format!("ambiguous result {}", record.frame_id));
    }
}
pub(super) unsafe fn fg_handoff(_: Handle, _: &rsf_frame_record, _: Handle, _: Handle) {
    event("fg-handoff".into());
}

// The fakes sr12.rs calls in place of sr12/native.rs.
pub(super) mod native {
    pub(in crate::sr12) use super::{
        capture_configure, capture_create, capture_destroy, capture_enabled, capture_event,
        capture_flush, capture_force_reset, capture_record, capture_wants, copy_region, copy_tile,
        copy_unit_exposure, create_exposure_texture, create_exposure_upload, create_heap,
        create_pipeline, create_readback, create_spatial_pipeline, create_texture, depth_domains,
        describe_stub as describe, dispatch, dlss_create, dlss_create_registered,
        dlss_create_shared, dlss_destroy, dlss_evaluate, dlss_evaluate_borrowed, dlss_plan,
        dlss_present, dlss_reconstructed, dlss_set_reconstruction_preset, dlss_set_sdr,
        dump_begin_record, dump_pass_metadata, dump_result, dump_sr_frame, fg_handoff, map,
        owned_by, session_create, session_destroy, session_evaluate, session_get_status,
        session_select, sharpen_create, sharpen_destroy, sharpen_run, transition, unmap,
        warm_up_session, write_exposure_upload, write_srv, write_uav,
    };
}
unsafe extern "C" fn log(user: *mut c_void, message: *const c_char) {
    let _ = user;
    let text = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned();
    with(|world| world.logs.push(text));
}

struct Scene {
    device: Handle,
    list: Handle,
    color: Handle,
    depth: Handle,
    motion: Handle,
    output: Handle,
    exposure: Handle,
}

impl Scene {
    fn new(render: (u32, u32), output: (u32, u32)) -> Self {
        let device = fake("device", TextureDesc::default(), ptr::null_mut());
        with(|world| {
            *world = World {
                device: device as usize,
                vendor_result: OK,
                plan: render,
                sharpen_result: 1,
                ..World::default()
            }
        });
        let (rw, rh) = (u64::from(render.0), render.1);
        Self {
            device,
            list: fake("list", TextureDesc::default(), device),
            color: fake("color", texture(rw, rh, RGBA16_FLOAT, RGBA16_FLOAT), device),
            depth: fake("depth", texture(rw, rh, D32_FLOAT, R32_FLOAT), device),
            motion: fake("motion", texture(rw, rh, RG16_FLOAT, RG16_FLOAT), device),
            output: fake(
                "engine-output",
                texture(u64::from(output.0), output.1, RGBA16_FLOAT, RGBA16_FLOAT),
                device,
            ),
            exposure: fake("game-exposure", texture(1, 1, R16_FLOAT, R16_FLOAT), device),
        }
    }

    fn setup(&self, backend: u32, abi: u32, output: (u32, u32)) -> Setup {
        let mut setup = Setup {
            struct_size: size_of::<Setup>() as u32,
            abi_version: abi,
            device: self.device,
            backend,
            output_width: output.0,
            output_height: output.1,
            ..Setup::default()
        };
        setup.log = Some(log);
        setup
    }

    fn pass(&self, frame: u64, render: (u32, u32), output: (u32, u32)) -> Pass {
        let mut pass: Pass = unsafe { std::mem::zeroed() };
        pass.struct_size = size_of::<Pass>() as u32;
        pass.session_id = 7;
        pass.native_frame = frame;
        pass.source_frame_id = frame + 100;
        pass.view_key = 1;
        pass.history_key = 11;
        pass.resource_generation = 1;
        pass.color_input = self.color;
        pass.depth = self.depth;
        pass.motion = self.motion;
        pass.color_output = self.output;
        pass.exposure = self.exposure;
        pass.camera_valid = 1;
        pass.camera.struct_size = size_of::<rsf_camera_frame>() as u32;
        pass.camera.abi_version = RSF_GAME_CAMERA_ABI_VERSION;
        (pass.camera.render_width, pass.camera.render_height) = render;
        (pass.camera.output_width, pass.camera.output_height) = output;
        pass.motion_to_uv = [0.5, -0.5];
        pass
    }

    fn release(self) {
        for handle in [
            self.list,
            self.color,
            self.depth,
            self.motion,
            self.output,
            self.exposure,
            self.device,
        ] {
            unsafe { release(handle.cast()) };
        }
    }
}

fn create_with(setup: &Setup) -> (i32, *mut Sr12) {
    let mut owner = ptr::null_mut();
    let result = unsafe { rsf_core_sr12_create(setup, &mut owner) };
    (result, owner)
}

#[test]
fn dlss_preparation_builds_graphics_without_touching_the_sdk_and_transfers_ownership_once() {
    let scene = Scene::new((960, 540), (1920, 1080));
    let mut setup = scene.setup(RSF_SR_DLSS, 2, (1920, 1080));
    let plan = unsafe { DlssPlan::begin(&setup) }.unwrap();
    assert_eq!(plan.extent, (960, 540));
    (setup.render_width, setup.render_height) = plan.extent;
    take_events();
    let mut raw = ptr::null_mut();
    assert_eq!(unsafe { build_dlss_resources(&setup, &mut raw) }, OK);
    let allocations = take_events();
    assert!(!allocations.is_empty());
    assert!(allocations.iter().all(|call| !call.starts_with("dlss-")));
    unsafe {
        plan.attach(raw.cast());
        rsf_core_sr12_destroy(raw.cast());
    }
    assert_eq!(
        take_events()
            .iter()
            .filter(|call| *call == "dlss-destroy")
            .count(),
        1
    );
    let abandoned = unsafe { DlssPlan::begin(&setup) }.unwrap();
    drop(abandoned);
    assert_eq!(
        take_events()
            .iter()
            .filter(|call| *call == "dlss-destroy")
            .count(),
        1
    );
}

fn position(events: &[String], prefix: &str) -> usize {
    events
        .iter()
        .position(|event| event.starts_with(prefix))
        .unwrap_or_else(|| panic!("missing {prefix} in {events:#?}"))
}

const RENDER: (u32, u32) = (960, 540);
const OUTPUT: (u32, u32) = (1920, 1080);

#[test]
fn format_and_extent_rules() {
    assert_eq!(
        depth_view_format(R32_FLOAT_X8X24_TYPELESS),
        R32_FLOAT_X8X24_TYPELESS
    );
    assert_eq!(
        depth_view_format(R24_UNORM_X8_TYPELESS),
        R24_UNORM_X8_TYPELESS
    );
    assert_eq!(depth_view_format(R32_TYPELESS), R32_FLOAT);
    let desc = |format, srv| texture(64, 64, format, srv);
    assert_eq!(
        accepted_format(COLOR, &desc(R11G11B10_FLOAT, R11G11B10_FLOAT)),
        Some(R11G11B10_FLOAT)
    );
    assert_eq!(
        accepted_format(COLOR, &desc(RGBA32_FLOAT, RGBA32_FLOAT)),
        None
    );
    assert_eq!(
        accepted_format(DEPTH, &desc(D24_UNORM_S8_UINT, R24_UNORM_X8_TYPELESS)),
        Some(R24_UNORM_X8_TYPELESS)
    );
    assert_eq!(accepted_format(DEPTH, &desc(R16_FLOAT, R16_FLOAT)), None);
    assert_eq!(accepted_format(MOTION, &desc(RG32_FLOAT, RG32_FLOAT)), None);
    assert_eq!(
        accepted_format(super::OUTPUT, &desc(RGBA16_FLOAT, RGBA16_FLOAT)),
        Some(RGBA16_FLOAT)
    );
    assert!(exposure_accepted(&texture(1, 1, R16_FLOAT, R16_FLOAT)));
    assert!(!exposure_accepted(&texture(2, 1, R32_FLOAT, R32_FLOAT)));
    assert!(!exposure_accepted(&TextureDesc {
        samples: 4,
        ..texture(1, 1, R32_FLOAT, R32_FLOAT)
    }));
    // Each 8x8 tile at a quarter point must lie inside the texture.
    for (width, height) in [(32, 32), (33, 47), (960, 540)] {
        assert!(diagnostic_fits(width, height));
        for tile in 0..4 {
            let (x, y) = tile_origin(tile, width, height);
            assert!(
                x + TILE <= width && y + TILE <= height,
                "{width}x{height} tile {tile}"
            );
        }
    }
    // The C++ owner accepted 16..31, where the far tiles crossed the right and bottom edges.
    assert_eq!(tile_origin(3, 16, 16), (12, 12));
    assert!(!diagnostic_fits(16, 64) && !diagnostic_fits(64, 31));
}

#[test]
fn half_conversion_and_motion_statistics() {
    assert_eq!(half_to_f32(0x3c00), 1.0);
    assert_eq!(half_to_f32(0xc000), -2.0);
    assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
    assert_eq!(half_to_f32(0x8000).to_bits(), 0x8000_0000);
    assert!(half_to_f32(0x7c00).is_infinite());
    assert!(half_to_f32(0x7e00).is_nan());
    let mut bytes = vec![0u8; READBACK_BYTES as usize];
    // (3, 4) at one sample, a NaN at another.
    bytes[0..4].copy_from_slice(&[0x00, 0x42, 0x00, 0x44]);
    bytes[2048 + 256..2048 + 260].copy_from_slice(&[0x00, 0x7e, 0x00, 0x00]);
    let (mean, maximum, invalid) = motion_statistics(&bytes);
    assert_eq!((maximum, invalid), (5.0, 1));
    assert_eq!(mean, 5.0 / 256.0);
}

#[test]
fn a_provider_writes_the_engines_own_output_when_the_setup_says_so() {
    let scene = Scene::new(RENDER, OUTPUT);
    // Another format than the private output's: the copy could not have taken it.
    let packed = fake(
        "packed",
        texture(
            u64::from(OUTPUT.0),
            OUTPUT.1,
            R11G11B10_FLOAT,
            R11G11B10_FLOAT,
        ),
        scene.device,
    );
    for backend in [RSF_SR_NONE, RSF_SR_SPATIAL] {
        let setup = Setup {
            output_unordered: 1,
            ..scene.setup(backend, 2, OUTPUT)
        };
        assert_eq!(create_with(&setup).0, INVALID_ARGUMENT);
    }
    // A structure that ends before the field is an older caller, and keeps the private output.
    let older = Setup {
        struct_size: ABI2_SETUP_SIZE as u32,
        output_unordered: 1,
        ..scene.setup(RSF_SR_DLSS, 2, OUTPUT)
    };
    with(|world| world.plan = RENDER);
    take_events();
    let (result, owner) = create_with(&older);
    assert_eq!(result, OK);
    position(&take_events(), "texture 1920x1080");
    unsafe { rsf_core_sr12_destroy(owner) };

    let setup = Setup {
        output_unordered: 1,
        ..scene.setup(RSF_SR_DLSS, 2, OUTPUT)
    };
    take_events();
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    let made = take_events();
    assert!(
        !made
            .iter()
            .any(|event| event.starts_with("texture 1920x1080")),
        "{made:#?}"
    );
    let mut pass = scene.pass(1, RENDER, OUTPUT);
    pass.color_output = packed;
    let last = RSF_SR12_COMMAND_SLOTS - 1;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, last) },
        OK
    );
    let events = take_events();
    let evaluation = &events[position(&events, "evaluate")];
    assert!(evaluation.contains("output=packed"), "{evaluation}");
    assert!(!events.iter().any(|event| event.starts_with("copy ")));
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, last + 1) },
        INVALID_ARGUMENT
    );
    unsafe {
        rsf_core_sr12_destroy(owner);
        release(packed.cast());
    }
    scene.release();
}

#[test]
fn further_inputs_reach_dlss_and_leave_the_engines_textures_without_barriers() {
    let scene = Scene::new(RENDER, OUTPUT);
    with(|world| world.plan = RENDER);
    let setup = Setup {
        output_unordered: 1,
        ..scene.setup(RSF_SR_DLSS, 2, OUTPUT)
    };
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    let mask = |width, device| fake("bias", texture(width, RENDER.1, R8_UNORM, R8_UNORM), device);
    let (bias, small) = (
        mask(u64::from(RENDER.0), scene.device),
        mask(8, scene.device),
    );
    let pass = scene.pass(1, RENDER, OUTPUT);
    let mut inputs = Inputs {
        struct_size: size_of::<Inputs>() as u32,
        flags: RSF_SR12_INPUT_ENHANCED_LAYOUTS,
        pre_exposure: 4.0,
        bias_current_color: bias,
        rr_guides: ptr::null(),
        view_space_to_meters: 0.01,
        ..Default::default()
    };
    let run = |pass: &Pass, inputs: &Inputs| unsafe {
        rsf_core_sr12_evaluate_inputs(owner, scene.list, pass, 0, inputs)
    };
    take_events();
    assert_eq!(run(&pass, &inputs), OK);
    assert_eq!(with(|world| world.extras.clone()), (4.0, "bias".to_owned()));
    assert_eq!(with(|world| world.meters), 0.01);
    let events = take_events();
    for engine in ["color", "depth", "motion", "output", "bias"] {
        assert!(
            !events
                .iter()
                .any(|event| event.starts_with(&format!("transition {engine} "))),
            "{engine}: {events:#?}"
        );
    }
    // What no colour can be divided by counts as absent.
    for (frame, value) in [(2, 0.0), (3, f32::NAN), (4, -1.0)] {
        inputs.pre_exposure = value;
        assert_eq!(run(&scene.pass(frame, RENDER, OUTPUT), &inputs), OK);
        assert_eq!(with(|world| world.extras.0), 1.0);
    }
    assert!(with(|world| world.motion.0.starts_with("texture")));
    assert_eq!(with(|world| world.motion.1), [1.0, 1.0]);
    inputs.flags |= RSF_SR12_INPUT_MOTION_AS_IS;
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(run(&pass, &inputs), INVALID_ARGUMENT);
    pass.motion_camera_included = 1;
    assert_eq!(run(&pass, &inputs), OK);
    // motion_to_uv of the scene is (0.5, -0.5).
    assert_eq!(
        with(|world| world.motion.clone()),
        (
            "motion".to_owned(),
            [-0.5 * RENDER.0 as f32, 0.5 * RENDER.1 as f32]
        )
    );
    inputs.flags &= !RSF_SR12_INPUT_MOTION_AS_IS;
    inputs.bias_current_color = small;
    assert_eq!(
        run(&scene.pass(5, RENDER, OUTPUT), &inputs),
        INVALID_ARGUMENT
    );
    // A caller from before ray reconstruction's own fields ends its structure in front of them.
    inputs.bias_current_color = bias;
    inputs.struct_size = INPUTS_SIZE as u32;
    let stray = rsf_rr12_frame::default();
    inputs.rr_frame = &stray;
    pass.native_frame = 6;
    assert_eq!(run(&pass, &inputs), OK);
    // With them, one alone is a mistake.
    inputs.struct_size = size_of::<Inputs>() as u32;
    pass.native_frame = 7;
    assert_eq!(run(&pass, &inputs), INVALID_ARGUMENT);
    inputs.rr_frame = ptr::null();
    inputs.struct_size = 4;
    assert_eq!(
        run(&scene.pass(5, RENDER, OUTPUT), &inputs),
        INVALID_ARGUMENT
    );
    unsafe {
        rsf_core_sr12_destroy(owner);
        release(bias.cast());
        release(small.cast());
    }
    scene.release();
}

#[test]
fn guides_reach_dlss_whole_or_not_at_all() {
    let scene = Scene::new(RENDER, OUTPUT);
    with(|world| world.plan = RENDER);
    let setup = Setup {
        dlss_rr_preset: 5,
        ..scene.setup(RSF_SR_DLSS, 2, OUTPUT)
    };
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    assert_eq!(with(|world| world.reconstruction_preset), 5);
    let guide = |label: &str, width| {
        fake(
            label,
            texture(width, RENDER.1, RGBA16_FLOAT, RGBA16_FLOAT),
            scene.device,
        )
    };
    let wide = u64::from(RENDER.0);
    let textures = [
        guide("albedo", wide),
        guide("specular", wide),
        guide("normals", wide),
        guide("small", 8),
    ];
    let mut guides = Guides {
        struct_size: size_of::<Guides>() as u32,
        diffuse_albedo: textures[0],
        specular_albedo: textures[1],
        normals: textures[2],
        ..Guides::default()
    };
    let run = |frame: u64, guides: &Guides| {
        let inputs = Inputs {
            struct_size: size_of::<Inputs>() as u32,
            rr_guides: guides,
            ..Inputs::default()
        };
        let pass = scene.pass(frame, RENDER, OUTPUT);
        let result = unsafe { rsf_core_sr12_evaluate_inputs(owner, scene.list, &pass, 0, &inputs) };
        assert_eq!(result, OK);
        assert_eq!(
            rsf_core_sr12_ray_reconstructed(owner) != 0,
            with(|world| !world.guides.is_empty())
        );
        with(|world| world.guides.clone())
    };
    assert_eq!(
        run(1, &guides),
        ["albedo", "specular", "normals", "null", "null", "null"]
    );
    // One that does not cover the picture leaves the frame to super resolution.
    guides.specular_hit_distance = textures[3];
    assert!(run(2, &guides).is_empty());
    guides.specular_hit_distance = ptr::null_mut();
    guides.normals = ptr::null_mut();
    assert!(run(3, &guides).is_empty());
    unsafe {
        rsf_core_sr12_destroy(owner);
        for texture in textures {
            release(texture.cast());
        }
    }
    scene.release();
}

#[test]
fn an_engines_own_extent_is_the_largest_its_provider_is_made_for() {
    let scene = Scene::new(RENDER, OUTPUT);
    with(|world| world.plan = RENDER);
    let mut setup = scene.setup(RSF_SR_FSR3, 2, OUTPUT);
    for (engine, expected) in [(0, (1, 0, 0)), (1, (0, RENDER.0, RENDER.1))] {
        setup.engine_input_extents = engine;
        (setup.render_width, setup.render_height) = RENDER;
        let (result, owner) = create_with(&setup);
        assert_eq!(result, OK);
        assert_eq!(with(|world| world.session_extent), expected);
        unsafe { rsf_core_sr12_destroy(owner) };
    }
    scene.release();
}

#[test]
fn create_refuses_before_any_platform_call() {
    let scene = Scene::new(RENDER, OUTPUT);
    let mut owner = ptr::dangling_mut::<Sr12>();
    assert_eq!(
        unsafe { rsf_core_sr12_create(ptr::null(), &mut owner) },
        INVALID_ARGUMENT
    );
    assert!(owner.is_null());
    assert_eq!(
        unsafe { rsf_core_sr12_create(ptr::null(), ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    let valid = scene.setup(RSF_SR_NONE, 2, OUTPUT);
    let cases = [
        (
            Setup {
                struct_size: offset_of!(Setup, engine_input_extents) as u32 - 4,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                abi_version: 3,
                ..valid
            },
            ABI_MISMATCH,
        ),
        (
            Setup {
                struct_size: ABI2_SETUP_SIZE as u32 - 8,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                backend: RSF_SR_AUTO,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                quality: MAX_QUALITY + 1,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                output_width: 0,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                device: ptr::null_mut(),
                ..valid
            },
            INVALID_ARGUMENT,
        ),
        (
            Setup {
                engine_input_extents: 1,
                render_width: OUTPUT.0 + 1,
                render_height: OUTPUT.1,
                ..valid
            },
            INVALID_ARGUMENT,
        ),
    ];
    for (setup, expected) in cases {
        let (result, owner) = create_with(&setup);
        assert_eq!((result, owner.is_null()), (expected, true));
    }
    assert!(take_events().is_empty());
    scene.release();
}

#[test]
fn accepted_frame_normalizes_hands_off_and_reinserts_in_order() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (result, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    assert_eq!(result, OK);
    let created = take_events();
    assert!(created.contains(&"dlss-plan 1920x1080 q0".to_owned()));
    assert!(created.contains(&"texture 1920x1080 f10".to_owned()));
    let mut width = 0;
    let mut height = 0;
    assert_eq!(
        unsafe { rsf_core_sr12_plan(owner, &mut width, &mut height) },
        OK
    );
    assert_eq!((width, height), RENDER);

    let pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 1) },
        OK
    );
    let events = take_events();
    let dispatched = position(&events, "dispatch");
    assert_eq!(
        events[dispatched],
        "dispatch list heap4 120x68 extent=960x540 scale=-480,270 inputs_only=0 external=0"
    );
    assert!(position(&events, "flush 0x1") < dispatched);
    assert!(events.contains(&"srv heap4 1 depth f41".to_owned()));
    let evaluated = position(&events, "evaluate list reset=1");
    let handoff = position(&events, "fg-handoff");
    let sharpened = position(&events, "sharpen");
    let copied = position(&events, "copy engine-output<-");
    assert!(
        dispatched < evaluated && evaluated < handoff && handoff < sharpened && sharpened < copied
    );
    // Normalized inputs return to UAV before the private output is copied out.
    let returned = events
        .iter()
        .rposition(|event| event.ends_with("0x40->0x8"))
        .unwrap();
    assert!(sharpened < returned && returned < copied);

    // A consecutive frame continues history; a changed history key resets it.
    let next = scene.pass(6, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &next, 2) },
        OK
    );
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.starts_with("evaluate list reset=0"))
    );
    assert!(!events.iter().any(|event| event.starts_with("describe")));
    let mut moved = scene.pass(7, RENDER, OUTPUT);
    moved.history_key = 12;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &moved, 0) },
        OK
    );
    assert!(
        take_events()
            .iter()
            .any(|event| event.starts_with("evaluate list reset=1"))
    );

    unsafe { rsf_core_sr12_destroy(owner) };
    let events = take_events();
    assert!(position(&events, "flush 0xffffffff") < position(&events, "dlss-destroy"));
    assert!(position(&events, "dlss-destroy") < position(&events, "release texture"));
    scene.release();
}

#[test]
fn spatial_upscaling_runs_easu_in_place_of_a_vendor() {
    let scene = Scene::new(RENDER, OUTPUT);
    // Without engine extents FSR1 plans its own: quality is 1.5x.
    let planned = Setup {
        quality: 1,
        ..scene.setup(RSF_SR_SPATIAL, 1, OUTPUT)
    };
    let (result, owner) = create_with(&planned);
    assert_eq!(result, OK);
    let (mut width, mut height) = (0, 0);
    assert_eq!(
        unsafe { rsf_core_sr12_plan(owner, &mut width, &mut height) },
        OK
    );
    assert_eq!((width, height), (1280, 720));
    unsafe { rsf_core_sr12_destroy(owner) };
    take_events();

    let setup = Setup {
        engine_input_extents: 1,
        render_width: RENDER.0,
        render_height: RENDER.1,
        ..scene.setup(RSF_SR_SPATIAL, 2, OUTPUT)
    };
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    let created = take_events();
    position(&created, "spatial-pipeline on root");
    assert!(
        !created
            .iter()
            .any(|event| event.starts_with("unit-exposure"))
    );
    // An integration that still jitters under FSR1: the pass takes no offset from it and the
    // log says so once.
    with(|world| world.logs.clear());
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.camera.jitter_pixels = [0.25, -0.5];
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 1) },
        OK
    );
    let events = take_events();
    let dispatches: Vec<usize> = (0..events.len())
        .filter(|&index| events[index].starts_with("dispatch"))
        .collect();
    assert_eq!(dispatches.len(), 2, "{events:#?}");
    let (normalized, spatial) = (dispatches[0], dispatches[1]);
    // The output extent in 8x8 groups and the render extent; the last two of the six constants
    // (printed in the normalization pass's names) are zero, never the jitter.
    let dispatched = &events[spatial];
    assert!(
        dispatched.contains(" 240x135 extent=960x540 ")
            && dispatched.ends_with("inputs_only=0 external=0"),
        "{dispatched}"
    );
    let jittered = |logs: &[String]| {
        logs.iter()
            .filter(|line| line.starts_with("FSR1 input is jittered (0.250,-0.500 px)"))
            .count()
    };
    assert_eq!(with(|world| jittered(&world.logs)), 1);
    let heap = events[spatial].split(' ').nth(2).unwrap().to_owned();
    assert!(events.contains(&format!("srv {heap} 1 null f10")));
    assert!(events.contains(&format!("uav {heap} 5 null f10")));
    assert!(
        !events
            .iter()
            .any(|event| event.starts_with("dlss") || event.starts_with("session"))
    );
    let sharpened = position(&events, "sharpen");
    let copied = position(&events, "copy engine-output<-");
    assert!(normalized < spatial && spatial < sharpened && sharpened < copied);
    let mut next = scene.pass(6, RENDER, OUTPUT);
    next.camera.jitter_pixels = [-0.25, 0.5];
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &next, 2) },
        OK
    );
    take_events();
    assert_eq!(
        with(|world| world
            .logs
            .iter()
            .filter(|line| line.starts_with("FSR1 input is jittered"))
            .count()),
        1,
        "said once per context"
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

// The kernel production compiles at context creation (d3d12_host/sr.rs), with the same compiler,
// entry, target and flags. No device is involved.
#[test]
fn the_spatial_kernel_compiles() {
    use rsf_shader_compiler::{Compiler, Request, compile};
    use windows::Win32::Graphics::Direct3D::Fxc::{
        D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3,
    };
    let module = Compiler::system("d3dcompiler_47.dll").expect("System32 compiler");
    let request = Request {
        source: include_bytes!("easu.hlsl"),
        name: c"RSF spatial upscaling (FSR1 EASU)",
        entry: c"main",
        target: c"cs_5_0",
        flags: D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
    };
    let result = unsafe { compile(module.entry().unwrap(), request, &[], ptr::null_mut()) };
    let errors = String::from_utf8_lossy(result.errors.as_deref().unwrap_or_default());
    assert!(
        result.status >= 0 && result.code.is_some(),
        "{:#x}: {errors}",
        result.status
    );
}

#[test]
fn refused_vendor_evaluation_keeps_engine_output_and_fg_inputs() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    take_events();
    with(|world| world.vendor_result = FEATURE_FAILED);
    let pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        FEATURE_FAILED
    );
    let events = take_events();
    assert!(!events.iter().any(|event| event == "fg-handoff"
        || event.starts_with("copy ")
        || event.starts_with("sharpen")));
    // The refused frame breaks history even for the next consecutive frame.
    with(|world| world.vendor_result = OK);
    let next = scene.pass(6, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &next, 1) },
        OK
    );
    assert!(
        take_events()
            .iter()
            .any(|event| event.starts_with("evaluate list reset=1"))
    );
    // A capture for that frame is refused on another recording, accepted on its own.
    let other = fake("other-list", TextureDesc::default(), scene.device);
    let mut scene_pass = scene.pass(6, RENDER, OUTPUT);
    scene_pass.color_input = scene.output;
    scene_pass.pass_key = 9;
    assert_eq!(
        unsafe { rsf_core_sr12_capture_scene(owner, other, &scene_pass, 1) },
        STALE_RESOURCES
    );
    assert_eq!(
        unsafe { rsf_core_sr12_capture_scene(owner, scene.list, &scene_pass, 1) },
        NOT_READY
    );
    with(|world| world.capture_wants = true);
    assert_eq!(
        unsafe { rsf_core_sr12_capture_scene(owner, scene.list, &scene_pass, 1) },
        OK
    );
    assert!(take_events().iter().any(
        |event| event == "record fg-scene-output engine-output 0x4 frame=106 slot=1 ordinal=9"
    ));
    unsafe { rsf_core_sr12_destroy(owner) };
    unsafe { release(other.cast()) };
    scene.release();
}

#[test]
fn inputs_are_validated_against_extents_formats_and_generation() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.motion = scene.depth;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        INVALID_ARGUMENT
    );
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.camera.render_width = RENDER.0 - 1;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        INVALID_ARGUMENT
    );
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.motion_to_uv[1] = f32::NAN;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        INVALID_ARGUMENT
    );
    let foreign = fake("foreign-list", TextureDesc::default(), ptr::null_mut());
    let pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, foreign, &pass, 0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, RSF_SR12_COMMAND_SLOTS) },
        INVALID_ARGUMENT
    );
    take_events();
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    assert!(
        !take_events()
            .iter()
            .any(|event| event.starts_with("describe"))
    );
    let mut regenerated = scene.pass(6, RENDER, OUTPUT);
    regenerated.resource_generation = 2;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &regenerated, 1) },
        OK
    );
    let events = take_events();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.starts_with("describe"))
            .count(),
        4
    );
    assert!(
        events
            .iter()
            .any(|event| event.starts_with("evaluate list reset=1"))
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    unsafe { release(foreign.cast()) };
    scene.release();
}

#[test]
fn sdr_session_initializes_unit_exposure_once() {
    let scene = Scene::new(RENDER, OUTPUT);
    let mut setup = scene.setup(RSF_SR_XESS, 1, OUTPUT);
    setup.input_sdr = 1;
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    let events = take_events();
    assert!(events.contains(&"session-create hdr=0 auto=0".to_owned()));
    assert!(events.contains(&"unit-exposure".to_owned()));
    for (frame, slot) in [(5, 0), (6, 1)] {
        let pass = scene.pass(frame, RENDER, OUTPUT);
        assert_eq!(
            unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, slot) },
            OK
        );
    }
    let events = take_events();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.starts_with("copy-exposure"))
            .count(),
        1
    );
    assert!(
        events
            .iter()
            .all(|event| !event.starts_with("evaluate") || event.contains("exposure=exposure"))
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    assert!(take_events().contains(&"session-destroy".to_owned()));
    scene.release();
}

#[test]
fn a_session_warms_up_at_its_own_extents_and_other_vendors_build_nothing() {
    let scene = Scene::new(RENDER, OUTPUT);
    let mut setup = scene.setup(RSF_SR_XESS, 1, OUTPUT);
    setup.input_sdr = 1;
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    take_events();
    assert_eq!(unsafe { rsf_core_sr12_warm_up(owner) }, OK);
    let width = |extent: (u32, u32)| format!("{}x{}", extent.0, extent.1);
    let owned = unsafe { &*owner };
    assert_eq!(
        take_events(),
        [format!(
            "warm-up {} -> {} manual true",
            width((owned.width, owned.height)),
            width(OUTPUT)
        )],
        "an SDR session has no auto exposure"
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    take_events();
    let (result, spatial) = create_with(&scene.setup(RSF_SR_SPATIAL, 1, OUTPUT));
    assert_eq!(result, OK);
    take_events();
    assert_eq!(unsafe { rsf_core_sr12_warm_up(spatial) }, OK);
    assert!(take_events().is_empty());
    unsafe { rsf_core_sr12_destroy(spatial) };
    assert_eq!(
        unsafe { rsf_core_sr12_warm_up(ptr::null_mut()) },
        INVALID_ARGUMENT
    );
    scene.release();
}

#[test]
fn inferred_frame_id_carries_the_same_dump_provenance() {
    let scene = Scene::new(RENDER, OUTPUT);
    // Without a vendor the owner takes its input extent from the setup, defaulting to the output.
    let mut setup = scene.setup(RSF_SR_NONE, 1, OUTPUT);
    (setup.render_width, setup.render_height) = RENDER;
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    take_events();
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.source_frame_id = 0;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    let events = take_events();
    let frame = pass.native_frame;
    for receipt in [
        format!("ambiguous begin {frame}"),
        format!("ambiguous readback {frame} sr-source-jittered"),
        format!("ambiguous result {frame}"),
    ] {
        assert!(events.contains(&receipt), "missing {receipt}");
    }
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn external_exposure_is_validated_and_normalized() {
    let scene = Scene::new(RENDER, OUTPUT);
    let mut setup = scene.setup(RSF_SR_DLSS, 2, OUTPUT);
    setup.external_exposure = 1;
    let (result, owner) = create_with(&setup);
    assert_eq!(result, OK);
    take_events();
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.exposure = ptr::null_mut();
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        INVALID_ARGUMENT
    );
    let pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    let events = take_events();
    assert!(events.contains(&"srv heap3 3 game-exposure f54".to_owned()));
    assert!(
        events
            .iter()
            .any(|event| event.starts_with("uav heap3 7 texture"))
    );
    assert!(events.iter().any(|event| event.ends_with("external=1")));
    assert!(
        !events
            .iter()
            .any(|event| event.starts_with("copy-exposure"))
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn reactive_and_transparency_masks_reach_the_provider() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (result, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    assert_eq!(result, OK);
    let (width, height) = (u64::from(RENDER.0), RENDER.1);
    let mask = |name: &str, width: u64, format: u32, device: Handle| {
        fake(name, texture(width, height, format, format), device)
    };
    let reactive = mask("reactive", width, R8_UNORM, scene.device);
    let transparency = mask("transparency", width + 64, R16_FLOAT, scene.device);
    let mut pass = scene.pass(5, RENDER, OUTPUT);
    pass.reactive_mask = reactive;
    pass.transparency_mask = transparency;
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    // Both reach the provider as leased, read in NON_PIXEL_SHADER_RESOURCE at the render extent.
    assert_eq!(
        with(|world| world.masks.clone()),
        ["reactive 0x40 960x540", "transparency 0x40 960x540"]
    );

    // Without masks the provider receives none.
    let plain = scene.pass(6, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &plain, 1) },
        OK
    );
    assert_eq!(
        with(|world| world.masks.clone()),
        ["null 0x0 0x0", "null 0x0 0x0"]
    );

    // A mask with colour channels, too small, or from another device refuses the pass.
    let other = fake("other-device", TextureDesc::default(), ptr::null_mut());
    let refused = [
        mask("colour", width, RGBA16_FLOAT, scene.device),
        mask("small", width - 1, R8_UNORM, scene.device),
        mask("foreign", width, R32_FLOAT, other),
    ];
    for bad in refused {
        let mut pass = scene.pass(7, RENDER, OUTPUT);
        pass.transparency_mask = bad;
        take_events();
        assert_eq!(
            unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 2) },
            INVALID_ARGUMENT,
            "{}",
            name(bad)
        );
        assert!(
            !take_events()
                .iter()
                .any(|event| event.starts_with("evaluate"))
        );
    }
    unsafe { rsf_core_sr12_destroy(owner) };
    for handle in [reactive, transparency, other].into_iter().chain(refused) {
        unsafe { release(handle.cast()) };
    }
    scene.release();
}

#[test]
fn inputs_only_owner_hands_off_without_vendor_or_reinsertion() {
    let scene = Scene::new((16, 16), (16, 16));
    let (result, owner) = create_with(&scene.setup(RSF_SR_NONE, 1, (16, 16)));
    assert_eq!(result, OK);
    let events = take_events();
    // Colour is not normalized without a vendor or capture.
    assert!(events.contains(&"texture 1x1 f10".to_owned()));
    assert!(!events.contains(&"texture 16x16 f10".to_owned()));
    let pass = scene.pass(5, (16, 16), (16, 16));
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.ends_with("inputs_only=1 external=0"))
    );
    assert!(events.contains(&"fg-handoff".to_owned()));
    assert!(!events.iter().any(|event| event.starts_with("evaluate")
        || event.starts_with("copy ")
        || event.starts_with("sharpen")));
    // The motion diagnostic needs 32 pixels per axis for its quarter-point tiles.
    assert!(
        !events
            .iter()
            .any(|event| event.starts_with("tile") || event.starts_with("readback"))
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn motion_diagnostic_reads_back_after_slot_reuse() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    take_events();
    let pass = scene.pass(5, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
        OK
    );
    let events = take_events();
    // The last quarter-point tile of the normalized motion, the engine's motion in its own
    // format, and the normalized depth.
    let tiles: Vec<_> = events
        .iter()
        .filter(|event| event.starts_with("tile ") && event.ends_with(" 720,405"))
        .collect();
    assert_eq!(tiles.len(), 3, "{events:?}");
    assert!(tiles[0].starts_with("tile 6144 ") && tiles[0].ends_with(" 34 720,405"));
    assert_eq!(tiles[1], "tile 14336 motion 34 720,405");
    assert!(tiles[2].starts_with("tile 22528 ") && tiles[2].ends_with(" 41 720,405"));
    let next = scene.pass(6, RENDER, OUTPUT);
    assert_eq!(
        unsafe { rsf_core_sr12_evaluate(owner, scene.list, &next, 0) },
        OK
    );
    let logs = with(|world| std::mem::take(&mut world.logs));
    let tile = |x, y| {
        format!(" tile={x},{y} found=0.000,0.000 raw=0.000000,0.000000 depth=0.000000 expected=n/a")
    };
    assert_eq!(
        logs,
        [format!(
            "Normalized motion samples: mean=0.000000 max=0.000000 render pixels invalid=0 frame=105 camera_motion_included=0 motion_to_uv=0.5,-0.5 motion_jittered=0 jitter=0.000,0.000{}{}{}{} verdict=no-camera",
            tile(240, 135),
            tile(720, 135),
            tile(240, 405),
            tile(720, 405)
        )]
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn motion_checks_continue_at_the_interval_after_the_first_frames() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    let mut sampled = Vec::new();
    for frame in 1..=(DIAGNOSTIC_INTERVAL + 2) {
        take_events();
        let pass = scene.pass(frame, RENDER, OUTPUT);
        assert_eq!(
            unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, (frame % 3) as u32) },
            OK
        );
        if take_events()
            .iter()
            .any(|event| event.starts_with("tile 0 "))
        {
            sampled.push(frame);
        }
    }
    let expected: Vec<u64> = (1..=u64::from(DIAGNOSTIC_FRAMES))
        .chain([DIAGNOSTIC_INTERVAL])
        .collect();
    assert_eq!(sampled, expected);
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn whole_frame_motion_rejection_is_reported_once_after_retirement() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    for frame in 1..=4 {
        let pass = scene.pass(frame, RENDER, OUTPUT);
        assert_eq!(
            unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, 0) },
            OK
        );
        with(|world| {
            world.readback.resize(READBACK_BYTES as usize, 0);
            world.readback[REJECTION_SECTION as usize] = 1;
        });
    }
    assert_eq!(
        with(|world| world
            .logs
            .iter()
            .filter(|line| line.starts_with("D3D12 motion rejected before SR/FG"))
            .count()),
        1
    );
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}

#[test]
fn a_moving_camera_without_vectors_reads_as_missing() {
    // Unity's column-major clip-to-previous with a clip-space shift of (0.1, -0.05): every
    // static texel moves 0.05 * width right and 0.025 * height down toward its previous position.
    let mut clip_to_previous = [0.0f32; 16];
    for index in [0, 5, 10, 15] {
        clip_to_previous[index] = 1.0;
    }
    (clip_to_previous[12], clip_to_previous[13]) = (0.1, -0.05);
    let expected = camera_motion(&clip_to_previous, (100.5, 50.5), 0.3, RENDER).unwrap();
    assert!((expected[0] - 48.0).abs() < 1e-3 && (expected[1] - 13.5).abs() < 1e-3);
    let sample = MotionSample {
        raw_missing: false,
        raw_bottom_up: false,
        frame: 9,
        extent: RENDER,
        clip_to_previous,
        jitter: [0.25, -0.25],
        motion_to_uv: [1.0, 1.0],
        camera_motion_included: 1,
        motion_jittered: 0,
    };
    let mut bytes = vec![0u8; READBACK_BYTES as usize];
    // Depth 0.5 at every tile centre; the normalized and engine motion stay zero.
    for tile in 0..4u64 {
        let at = (DEPTH_SECTION + tile * TILE_BYTES) as usize + 4 * 256 + 16;
        bytes[at..at + 4].copy_from_slice(&0.5f32.to_le_bytes());
    }
    let line = motion_check_line(&bytes, &sample);
    assert!(line.ends_with(" verdict=missing"), "{line}");
    assert!(line.contains(" expected=48.000,13.500"), "{line}");

    let still = MotionSample {
        clip_to_previous: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        ..sample
    };
    assert!(motion_check_line(&bytes, &still).ends_with(" verdict=camera-still"));
}

#[test]
fn verdicts_follow_the_static_tiles() {
    let tile = |found: [f32; 2], expected: Option<[f32; 2]>| TileCheck {
        origin: (0, 0),
        found,
        raw: [0.0; 2],
        depth: 0.5,
        expected,
    };
    let moving = Some([8.0, -6.0]);
    // A character covers one tile; the other three carry the camera's motion.
    let matched = [
        tile([8.2, -6.1], moving),
        tile([7.6, -5.8], moving),
        tile([0.0, 0.0], moving),
        tile([8.0, -6.0], moving),
    ];
    assert_eq!(motion_verdict(&matched), "match");
    // A flipped vertical convention matches no tile.
    let flipped = [tile([8.0, 6.0], moving); 4];
    assert_eq!(motion_verdict(&flipped), "mismatch");
    assert_eq!(motion_verdict(&[tile([0.01, 0.0], moving); 4]), "missing");
    assert_eq!(
        motion_verdict(&[tile([0.0; 2], Some([0.2, 0.1])); 4]),
        "camera-still"
    );
    assert_eq!(motion_verdict(&[tile([0.0; 2], None); 4]), "no-camera");
}

#[test]
fn sharpening_refusal_is_reported_once_and_options_are_checked() {
    let scene = Scene::new(RENDER, OUTPUT);
    let (_, owner) = create_with(&scene.setup(RSF_SR_DLSS, 1, OUTPUT));
    with(|world| world.sharpen_result = 0);
    for (frame, slot) in [(5, 0), (6, 1)] {
        let pass = scene.pass(frame, RENDER, OUTPUT);
        assert_eq!(
            unsafe { rsf_core_sr12_evaluate(owner, scene.list, &pass, slot) },
            OK
        );
    }
    let logs = with(|world| std::mem::take(&mut world.logs));
    let reported = logs
        .iter()
        .filter(|line| line.starts_with("D3D12 sharpening unavailable"))
        .count();
    assert_eq!(reported, 1);
    let mut options = sharpening_policy::defaults();
    options.struct_size = size_of::<rsf_sharpening_options>() as u32 - 4;
    options.abi_version = RSF_SHARPENING_ABI_VERSION;
    assert_eq!(
        unsafe { rsf_core_sr12_set_sharpening(owner, &options) },
        INVALID_ARGUMENT
    );
    options.struct_size += 4;
    options.abi_version = 2;
    assert_eq!(
        unsafe { rsf_core_sr12_set_sharpening(owner, &options) },
        ABI_MISMATCH
    );
    options.abi_version = RSF_SHARPENING_ABI_VERSION;
    options.mode = 9;
    assert_eq!(
        unsafe { rsf_core_sr12_set_sharpening(owner, &options) },
        INVALID_ARGUMENT
    );
    options.mode = 1;
    assert_eq!(unsafe { rsf_core_sr12_set_sharpening(owner, &options) }, OK);
    assert_eq!(
        unsafe { rsf_core_sr12_capture_flush(owner, RSF_SR12_COMMAND_SLOTS) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { rsf_core_sr12_capture(owner, ptr::null(), 1, 1) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { rsf_core_sr12_present(owner, ptr::null_mut(), 0, 0, 0) },
        INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { rsf_core_sr12_present(owner, scene.list, 0, 0, 0) },
        OK
    );
    assert!(take_events().contains(&"dlss-present".to_owned()));
    unsafe { rsf_core_sr12_destroy(owner) };
    scene.release();
}
