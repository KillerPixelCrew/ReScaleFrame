// SPDX-License-Identifier: MIT
//! Ray reconstruction on Vulkan against a stand-in for the driver's NGX and for the two Vulkan
//! commands it reads: it keeps what it was given, by name, through the parameter block's real table.
//! What NVIDIA's network makes of the images is not tested here.
use super::ngx_vk::{Discovery, Entries, Ngx, Place, Queries, Requirement, Resource, TEXTURES};
use super::vulkan::{Context, device_needs, instance_needs};
use super::*;
use crate::dlss_ngx::{Code, Handle, RAY_RECONSTRUCTION, SUCCESS};
use crate::sync::lock;
use crate::vulkan_sr_inputs::{EngineInputs, tests::note, tests::wire};
use ash::vk;
use rsf_game_sys::backend_result::{
    ABI_MISMATCH, FEATURE_FAILED, INVALID_ARGUMENT, NOT_READY, NOT_SUPPORTED, OK,
};
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};
use std::collections::BTreeMap;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut, without_provenance_mut as number};
use std::sync::{Mutex, MutexGuard};

/// Spoils one thing of a record.
type Change<'a, T> = &'a dyn Fn(&mut T);

const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;
const FAILED: Code = 0xBAD0_0000;
/// `RSF_QUALITY_PERFORMANCE`.
const PERFORMANCE: u32 = 3;
/// The plan is 64x40; the engine draws in tiles of 16.
const RENDER: [u32; 2] = [64, 48];
const OUTPUT: [u32; 2] = [128, 80];
const NEEDED: [&CStr; 2] = [c"VK_NVX_binary_import", c"VK_KHR_push_descriptor"];
const GUIDES: u32 = RSF_RR_INPUT_COLOR
    | RSF_RR_INPUT_DEPTH
    | RSF_RR_INPUT_MOTION
    | RSF_RR_INPUT_CAMERA
    | RSF_RR_INPUT_NORMALS
    | RSF_RR_INPUT_ROUGHNESS
    | RSF_RR_INPUT_DIFFUSE_ALBEDO
    | RSF_RR_INPUT_SPECULAR_ALBEDO
    | RSF_RR_INPUT_SPECULAR_DISTANCE;

// ---- The driver ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Float(f32),
    Uint(u32),
    Int(i32),
    Pointer(usize),
}

/// `NVSDK_NGX_Parameter`: a table of 16 calls, then what the class keeps for itself.
#[repr(C)]
struct Block {
    table: *const [usize; 16],
    values: BTreeMap<String, Value>,
}

unsafe fn block<'a>(raw: Handle) -> &'a mut Block {
    unsafe { &mut *raw.cast::<Block>() }
}

fn name(raw: *const c_char) -> String {
    unsafe { CStr::from_ptr(raw) }.to_str().unwrap().to_owned()
}

macro_rules! accessors {
    ($($set:ident $get:ident $kind:ident $type:ty;)*) => {$(
        unsafe extern "C" fn $set(raw: Handle, key: *const c_char, value: $type) {
            unsafe { block(raw) }.values.insert(name(key), Value::$kind(value));
        }
        unsafe extern "C" fn $get(raw: Handle, key: *const c_char, out: *mut $type) -> Code {
            match unsafe { block(raw) }.values.get(&name(key)) {
                Some(Value::$kind(value)) => {
                    unsafe { out.write(*value) };
                    SUCCESS
                }
                _ => FAILED,
            }
        }
    )*};
}

// A pointer crosses in a register as a number of its size does.
accessors! {
    set_float get_float Float f32;
    set_uint get_uint Uint u32;
    set_int get_int Int i32;
    set_pointer get_pointer Pointer usize;
}

unsafe extern "C" fn unused() {
    panic!("a call DLSS on Vulkan has no use for");
}

/// Of MSVC: each group of overloads in the reverse of its declaration.
fn table() -> *const [usize; 16] {
    let mut table = [unused as *const () as usize; 16];
    for (slot, call) in [
        (6, set_float as *const () as usize),
        (4, set_uint as *const () as usize),
        (3, set_int as *const () as usize),
        (0, set_pointer as *const () as usize),
        (14, get_float as *const () as usize),
        (12, get_uint as *const () as usize),
        (11, get_int as *const () as usize),
        (8, get_pointer as *const () as usize),
    ] {
        table[slot] = call;
    }
    Box::leak(Box::new(table))
}

fn new_block(values: impl IntoIterator<Item = (&'static str, Value)>) -> Handle {
    let values = values
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    Box::into_raw(Box::new(Block {
        table: table(),
        values,
    }))
    .cast()
}

/// One evaluation as NGX saw it.
struct Seen {
    feature: usize,
    values: BTreeMap<String, Value>,
    /// By `TEXTURES`.
    images: [Option<Resource>; TEXTURES.len()],
}

struct Driver {
    calls: Vec<String>,
    /// What each feature was made with, by its number.
    made: BTreeMap<usize, BTreeMap<String, Value>>,
    seen: Vec<Seen>,
    unsupported: u32,
    available: bool,
    lists: bool,
    refuse_create: bool,
    refuse_evaluate: bool,
    vendor: u32,
    completed: u64,
}

static DRIVER: Mutex<Option<Driver>> = Mutex::new(None);
/// One test at a time has the driver.
static ONE: Mutex<()> = Mutex::new(());

fn driver<T>(with: impl FnOnce(&mut Driver) -> T) -> T {
    with(lock(&DRIVER).as_mut().expect("a stand-in"))
}

fn said(call: impl Into<String>) {
    driver(|driver| driver.calls.push(call.into()));
}

unsafe extern "C" fn init(
    project: *const c_char,
    engine: i32,
    _: *const c_char,
    data: *const u16,
    instance: Handle,
    physical: Handle,
    device: Handle,
    sdk: i32,
    info: *const crate::dlss_ngx::CommonInfo,
) -> Code {
    assert_eq!((name(project).as_str(), engine, sdk), (PROJECT, 0, 0x15));
    assert!(![instance, physical, device].contains(&null_mut()));
    assert!(!data.is_null() && !info.is_null());
    said("init");
    SUCCESS
}

unsafe extern "C" fn shutdown(_: Handle, left: *mut i32) -> Code {
    unsafe { left.write(0) };
    said("shutdown");
    SUCCESS
}

/// NVIDIA's plan and range for performance.
unsafe extern "C" fn optimal(raw: Handle) -> Code {
    let values = &mut unsafe { block(raw) }.values;
    assert_eq!(values["Width"], Value::Uint(OUTPUT[0]));
    assert_eq!(values["PerfQualityValue"], Value::Int(0));
    for (name, value) in [
        ("OutWidth", 64),
        ("OutHeight", 40),
        ("DLSS.Get.Dynamic.Min.Render.Width", 64),
        ("DLSS.Get.Dynamic.Min.Render.Height", 40),
        ("DLSS.Get.Dynamic.Max.Render.Width", 128),
        ("DLSS.Get.Dynamic.Max.Render.Height", 80),
    ] {
        values.insert(name.to_owned(), Value::Uint(value));
    }
    SUCCESS
}

unsafe extern "C" fn capabilities(out: *mut Handle) -> Code {
    let available = i32::from(driver(|driver| driver.available));
    let made = new_block([
        ("SuperSamplingDenoising.Available", Value::Int(available)),
        (
            "SuperSamplingDenoising.NeedsUpdatedDriver",
            Value::Int(1 - available),
        ),
        (
            "SuperSamplingDenoising.MinDriverVersionMajor",
            Value::Int(580),
        ),
        (
            "DLSSDOptimalSettingsCallback",
            Value::Pointer(optimal as *const () as usize),
        ),
    ]);
    unsafe { out.write(made) };
    SUCCESS
}

unsafe extern "C" fn allocate(out: *mut Handle) -> Code {
    unsafe { out.write(new_block([])) };
    SUCCESS
}

unsafe extern "C" fn destroy(raw: Handle) -> Code {
    drop(unsafe { Box::from_raw(raw.cast::<Block>()) });
    SUCCESS
}

unsafe extern "C" fn create(
    device: Handle,
    commands: Handle,
    feature: i32,
    raw: Handle,
    out: *mut Handle,
) -> Code {
    assert!(!device.is_null() && !commands.is_null());
    assert_eq!(feature, RAY_RECONSTRUCTION);
    driver(|driver| {
        if driver.refuse_create {
            return FAILED;
        }
        let number_of = driver.made.len() + 1;
        driver
            .made
            .insert(number_of, unsafe { block(raw) }.values.clone());
        driver.calls.push(format!("create {number_of}"));
        unsafe { out.write(number(number_of)) };
        SUCCESS
    })
}

unsafe extern "C" fn evaluate(
    commands: Handle,
    feature: Handle,
    raw: Handle,
    progress: *const c_void,
) -> Code {
    assert!(!commands.is_null() && progress.is_null());
    let values = unsafe { block(raw) }.values.clone();
    let images = TEXTURES.map(|name| match values[name.to_str().unwrap()] {
        Value::Pointer(0) => None,
        Value::Pointer(image) => Some(unsafe { *(image as *const Resource) }),
        other => panic!("{name:?} is {other:?}"),
    });
    driver(|driver| {
        if driver.refuse_evaluate {
            return FAILED;
        }
        driver.seen.push(Seen {
            feature: feature as usize,
            values,
            images,
        });
        SUCCESS
    })
}

unsafe extern "C" fn release(feature: Handle) -> Code {
    said(format!("release {}", feature as usize));
    SUCCESS
}

unsafe extern "C" fn support(
    _: Handle,
    _: Handle,
    discovery: *const Discovery,
    out: *mut Requirement,
) -> Code {
    let discovery = unsafe { &*discovery };
    assert_eq!(discovery.feature, RAY_RECONSTRUCTION);
    assert_eq!(name(discovery.project), PROJECT);
    unsafe { (*out).unsupported = driver(|driver| driver.unsupported) };
    SUCCESS
}

unsafe fn list(count: *mut u32, out: *mut *const vk::ExtensionProperties) -> Code {
    if !driver(|driver| driver.lists) {
        return 0xBAD0_0012; // not implemented
    }
    let named = NEEDED.map(|name| {
        let mut one = vk::ExtensionProperties::default();
        for (to, from) in one.extension_name.iter_mut().zip(name.to_bytes()) {
            *to = *from as c_char;
        }
        one
    });
    unsafe {
        count.write(named.len() as u32);
        out.write(Box::leak(Box::new(named)).as_ptr());
    }
    SUCCESS
}

unsafe extern "C" fn instance_extensions(
    _: *const Discovery,
    count: *mut u32,
    out: *mut *const vk::ExtensionProperties,
) -> Code {
    unsafe { list(count, out) }
}

unsafe extern "C" fn device_extensions(
    _: Handle,
    _: Handle,
    _: *const Discovery,
    count: *mut u32,
    out: *mut *const vk::ExtensionProperties,
) -> Code {
    unsafe { list(count, out) }
}

fn ngx() -> Result<Ngx, Capability> {
    Ok(Ngx {
        entries: Entries {
            init,
            shutdown,
            capabilities,
            allocate,
            destroy,
            create,
            evaluate,
            release,
        },
        queries: Queries {
            support: Some(support),
            instance: Some(instance_extensions),
            device: Some(device_extensions),
        },
    })
}

unsafe extern "system" fn properties(
    _: vk::PhysicalDevice,
    out: *mut vk::PhysicalDeviceProperties,
) {
    unsafe { (*out).vendor_id = driver(|driver| driver.vendor) };
}

unsafe extern "system" fn counter(_: vk::Device, _: vk::Semaphore, out: *mut u64) -> vk::Result {
    unsafe { out.write(driver(|driver| driver.completed)) };
    vk::Result::SUCCESS
}

unsafe extern "C" fn proc(_: Handle, wanted: *const c_char) -> rsf_vk_function {
    let call = match name(wanted).as_str() {
        "vkGetPhysicalDeviceProperties" => properties as *const (),
        "vkGetSemaphoreCounterValue" => counter as *const (),
        _ => return None,
    };
    Some(unsafe { std::mem::transmute::<*const (), unsafe extern "C" fn()>(call) })
}

// ---- The engine ----

const PROJECT: &str = "a0f57b54-1daf-4934-90ae-c4035c19df04";

fn runtime() -> rsf_rrvk_runtime {
    rsf_rrvk_runtime {
        struct_size: size_of::<rsf_rrvk_runtime>() as u32,
        abi_version: RSF_RRVK_ABI_VERSION,
        project_id_utf8: c"a0f57b54-1daf-4934-90ae-c4035c19df04".as_ptr(),
        ..Default::default()
    }
}

struct Engine {
    _one: MutexGuard<'static, ()>,
    /// The context keeps its address, and the engine moves.
    #[allow(clippy::box_collection)]
    log: Box<String>,
    runtime: rsf_rrvk_runtime,
    extensions: Vec<*const c_char>,
    features: u32,
    shared: u32,
}

impl Engine {
    fn new(vendor: u32) -> Self {
        let one = lock(&ONE);
        *lock(&DRIVER) = Some(Driver {
            calls: Vec::new(),
            made: BTreeMap::new(),
            seen: Vec::new(),
            unsupported: 0,
            available: true,
            lists: true,
            refuse_create: false,
            refuse_evaluate: false,
            vendor,
            completed: 0,
        });
        Self {
            _one: one,
            log: Box::default(),
            runtime: runtime(),
            extensions: NEEDED.map(CStr::as_ptr).to_vec(),
            features: RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE | RSF_RRVK_FEATURE_BUFFER_DEVICE_ADDRESS,
            shared: 0,
        }
    }

    fn setup(&mut self) -> rsf_rrvk_setup {
        rsf_rrvk_setup {
            struct_size: size_of::<rsf_rrvk_setup>() as u32,
            abi_version: RSF_RRVK_ABI_VERSION,
            runtime: &self.runtime,
            instance: number(1),
            physical_device: number(2),
            device: number(3),
            instance_proc: Some(proc),
            device_proc: Some(proc),
            extensions: self.extensions.as_ptr(),
            extension_count: self.extensions.len() as u32,
            features: self.features,
            timeline: 4,
            ngx_shared: self.shared,
            log: Some(note),
            user: (&raw mut *self.log).cast(),
            ..Default::default()
        }
    }

    fn context(&mut self) -> Context {
        let setup = self.setup();
        unsafe { Context::create(&setup, ngx) }.unwrap()
    }

    /// A context that was given its size.
    fn sized(&mut self) -> Context {
        let context = self.context();
        assert_eq!(resize(&context, RENDER), Ok(RENDER));
        context
    }
}

fn resize(context: &Context, size: [u32; 2]) -> Result<[u32; 2], i32> {
    let mut said = String::new();
    let mut extent = unsafe { EngineInputs::read(&wire(size[0], size[1], &mut said)) }.unwrap();
    context.set_size(PERFORMANCE, OUTPUT, &mut extent)
}

fn request(frame: u64) -> rsf_rr_request {
    rsf_rr_request {
        struct_size: size_of::<rsf_rr_request>() as u32,
        sr_backend: RSF_SR_AUTO,
        frame,
        inputs: GUIDES,
        render_width: RENDER[0],
        render_height: RENDER[1],
    }
}

fn camera() -> rsf_camera_frame {
    let whole: [f32; 16] = std::array::from_fn(|at| f32::from(at % 5 == 0));
    rsf_camera_frame {
        struct_size: size_of::<rsf_camera_frame>() as u32,
        abi_version: RSF_GAME_CAMERA_ABI_VERSION,
        view_to_clip: whole,
        world_to_view: whole,
        jitter_pixels: [0.25, -0.125],
        render_width: RENDER[0],
        render_height: RENDER[1],
        output_width: OUTPUT[0],
        output_height: OUTPUT[1],
        depth_inverted: 1,
        frame_time_seconds: 0.02,
        ..Default::default()
    }
}

fn image(id: u64, format: vk::Format) -> rsf_rrvk_image {
    rsf_rrvk_image {
        image: id,
        view: id + 100,
        format: format.as_raw() as u32,
        width: RENDER[0],
        height: RENDER[1],
        layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw() as u32,
        usage: vk::ImageUsageFlags::SAMPLED.as_raw(),
        reserved: 0,
    }
}

fn frame(camera: &rsf_camera_frame, number: u64) -> rsf_rrvk_frame {
    let float = vk::Format::R16G16B16A16_SFLOAT;
    rsf_rrvk_frame {
        struct_size: size_of::<rsf_rrvk_frame>() as u32,
        frame: number,
        camera,
        motion_to_uv: [1.0, -0.5],
        color: image(1, float),
        depth: image(2, vk::Format::D32_SFLOAT_S8_UINT),
        motion: image(3, vk::Format::R16G16_SFLOAT),
        normals: image(4, float),
        roughness: image(5, vk::Format::R8_UNORM),
        diffuse_albedo: image(6, vk::Format::R8G8B8A8_UNORM),
        specular_albedo: image(7, vk::Format::A2B10G10R10_UNORM_PACK32),
        specular_distance: image(8, vk::Format::R16_SFLOAT),
        output: rsf_rrvk_image {
            width: OUTPUT[0],
            height: OUTPUT[1],
            layout: vk::ImageLayout::GENERAL.as_raw() as u32,
            usage: vk::ImageUsageFlags::STORAGE.as_raw(),
            ..image(9, float)
        },
        ..Default::default()
    }
}

/// Decides a frame and carries it out.
fn draw(context: &Context, number: u64, change: impl FnOnce(&mut rsf_rrvk_frame)) -> i32 {
    let decision = context.begin(&request(number)).unwrap();
    assert_eq!(decision.provider, RSF_RR_DLSS, "{}", text(&decision));
    let camera = camera();
    let mut frame = frame(&camera, number);
    change(&mut frame);
    context.evaluate(std::ptr::without_provenance_mut(7), &frame, number)
}

fn text(decision: &rsf_rr_decision) -> String {
    name(decision.text_utf8)
}

// ---- The tests ----

#[test]
fn a_frame_reaches_ngx_with_every_guide_under_its_name() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    assert_eq!(draw(&context, 1, |_| {}), OK);
    assert_eq!(draw(&context, 2, |frame| frame.pre_exposure = 2.0), OK);
    driver(|driver| {
        assert_eq!(driver.made.len(), 1);
        let made = &driver.made[&1];
        for (name, value) in [
            ("Width", Value::Uint(64)),
            ("Height", Value::Uint(48)),
            ("OutWidth", Value::Uint(128)),
            ("OutHeight", Value::Uint(80)),
            ("PerfQualityValue", Value::Int(0)),
            // HDR, motion of the render size, inverted depth, automatic exposure.
            ("DLSS.Feature.Create.Flags", Value::Int(1 | 2 | 8 | 64)),
            ("DLSS.Denoise.Mode", Value::Int(1)),
            ("DLSS.Roughness.Mode", Value::Uint(0)),
            ("DLSS.Use.HW.Depth", Value::Uint(1)),
            (
                "RayReconstruction.Hint.Render.Preset.Performance",
                Value::Uint(0),
            ),
        ] {
            assert_eq!(made[name], value, "{name}");
        }
        let [first, second] = &driver.seen[..] else {
            panic!("{} evaluations", driver.seen.len());
        };
        let ids = first.images.map(|image| image.map_or(0, |it| it.image));
        assert_eq!(ids, [1, 2, 3, 4, 5, 6, 7, 8, 0, 9]);
        let [color, depth, .., output] = first.images.map(Option::unwrap_or_default);
        assert_eq!((color.view, color.aspect, color.writable), (101, 1, false));
        assert_eq!((depth.aspect, depth.width, depth.height), (2, 64, 48));
        assert_eq!((output.writable, output.width), (true, 128));
        for (name, value) in [
            ("Reset", Value::Int(1)),
            ("Jitter.Offset.X", Value::Float(0.25)),
            // From the pixel to its place in the last frame, in render pixels.
            ("MV.Scale.X", Value::Float(-64.0)),
            ("MV.Scale.Y", Value::Float(24.0)),
            ("DLSS.Pre.Exposure", Value::Float(1.0)),
            ("FrameTimeDeltaInMsec", Value::Float(20.0)),
            ("DLSS.Render.Subrect.Dimensions.Height", Value::Uint(48)),
        ] {
            assert_eq!(first.values[name], value, "{name}");
        }
        assert_ne!(first.values["WorldToViewMatrix"], Value::Pointer(0));
        assert_eq!(second.values["Reset"], Value::Int(0));
        assert_eq!(second.values["DLSS.Pre.Exposure"], Value::Float(2.0));
    });
}

#[test]
fn the_history_goes_after_a_gap_and_a_cut() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    for number in [1, 2, 4] {
        assert_eq!(draw(&context, number, |_| {}), OK);
    }
    assert_eq!(draw(&context, 5, |frame| frame.flags = RSF_RRVK_RESET), OK);
    let resets: Vec<_> = driver(|driver| driver.seen.iter().map(|it| it.values["Reset"]).collect());
    assert_eq!(resets, [1, 0, 1, 1].map(Value::Int));
}

#[test]
fn roughness_in_the_normals_and_motion_of_the_mirror_are_taken() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    let mut asked = request(1);
    asked.inputs |= RSF_RR_INPUT_SPECULAR_MOTION | RSF_RR_INPUT_TRANSPARENCY;
    let decision = context.begin(&asked).unwrap();
    assert_ne!(decision.inputs & RSF_RR_INPUT_SPECULAR_MOTION, 0);
    // DLSS has no use for the mask of glass, so nobody has to make it.
    assert_eq!(decision.inputs & RSF_RR_INPUT_TRANSPARENCY, 0);
    let camera = camera();
    let given = rsf_rrvk_frame {
        roughness: rsf_rrvk_image::default(),
        specular_motion: image(10, vk::Format::R32G32_SFLOAT),
        ..frame(&camera, 1)
    };
    assert_eq!(context.evaluate(number(7), &given, 1), OK);
    driver(|driver| {
        assert_eq!(driver.made[&1]["DLSS.Roughness.Mode"], Value::Uint(1));
        let ids = driver.seen[0]
            .images
            .map(|image| image.map_or(0, |it| it.image));
        assert_eq!(ids, [1, 2, 3, 4, 0, 6, 7, 8, 10, 9]);
    });
}

#[test]
fn the_engines_extent_is_held_against_nvidias_range_before_any_ray_stays_raw() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.context();
    let first = context.begin(&request(1)).unwrap();
    assert_eq!(
        (first.provider, first.reason, first.raw_signals),
        (RSF_RR_OFF, RSF_RR_REASON_REFUSED, 0)
    );
    assert!(text(&first).contains("has not named its size"));

    assert_eq!(resize(&context, [0, 0]), Ok([64, 40]));
    let other = context.begin(&request(2)).unwrap();
    assert_eq!((other.provider, other.raw_signals), (RSF_RR_OFF, 0));
    assert!(text(&other).contains("64x40") && text(&other).contains("64x48"));

    assert_eq!(resize(&context, [64, 32]), Err(NOT_SUPPORTED));
    let outside = context.begin(&request(3)).unwrap();
    assert_eq!((outside.provider, outside.raw_signals), (RSF_RR_OFF, 0));
    let why = text(&outside);
    assert!(
        why.contains("64x40 to 128x80") && why.contains("64x32"),
        "{why}"
    );

    assert_eq!(resize(&context, RENDER), Ok(RENDER));
    assert_eq!(context.begin(&request(4)).unwrap().provider, RSF_RR_DLSS);
}

#[test]
fn a_replaced_network_goes_once_the_timeline_has_passed_its_last_use() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    assert_eq!(draw(&context, 1, |_| {}), OK);
    assert_eq!(draw(&context, 2, |_| {}), OK);
    context.common.set_settings(Settings {
        dlss_preset: 5,
        ..Settings::default()
    });
    assert_eq!(draw(&context, 3, |_| {}), OK);
    assert_eq!((context.waiting(), context.idle()), (1, false));
    driver(|driver| {
        assert_eq!(driver.seen[2].feature, 2);
        assert_eq!(driver.seen[2].values["Reset"], Value::Int(1));
        assert_eq!(
            driver.made[&2]["RayReconstruction.Hint.Render.Preset.DLAA"],
            Value::Uint(5)
        );
        driver.completed = 1;
    });
    assert_eq!(draw(&context, 4, |_| {}), OK);
    assert_eq!(context.waiting(), 1);
    driver(|driver| driver.completed = 2);
    assert_eq!(draw(&context, 5, |_| {}), OK);
    assert_eq!(context.waiting(), 0);
    // Switched off, the last one waits for its frame as well.
    context.common.set_settings(Settings {
        choice: RSF_RR_OFF,
        ..Settings::default()
    });
    context.begin(&request(6)).unwrap();
    assert_eq!(context.waiting(), 1);
    driver(|driver| driver.completed = 5);
    context.begin(&request(7)).unwrap();
    assert_eq!((context.waiting(), context.idle()), (0, true));
    drop(context);
    let calls = driver(|driver| std::mem::take(&mut driver.calls));
    assert_eq!(
        calls,
        [
            "init",
            "create 1",
            "create 2",
            "release 1",
            "release 2",
            "shutdown"
        ]
    );
}

#[test]
fn ngx_ends_with_the_last_context_of_a_device_unless_somebody_else_uses_it() {
    let mut engine = Engine::new(NVIDIA);
    let (first, second) = (engine.context(), engine.context());
    drop(first);
    assert_eq!(driver(|driver| driver.calls.clone()), ["init"]);
    drop(second);
    assert_eq!(driver(|driver| driver.calls.clone()), ["init", "shutdown"]);
    engine.shared = 1;
    drop(engine.context());
    assert_eq!(
        driver(|driver| driver.calls.clone()),
        ["init", "shutdown", "init"]
    );
}

#[test]
fn what_is_wrong_with_a_guide_is_named_and_ends_the_provider() {
    let changes: [(&str, Change<'_, rsf_rrvk_frame>); 9] = [
        ("normals is not handed in", &|it| {
            it.normals = Default::default()
        }),
        ("diffuse albedo has a format", &|it| {
            it.diffuse_albedo.format = vk::Format::R8G8B8A8_SRGB.as_raw() as u32
        }),
        ("depth is in layout", &|it| {
            it.depth.layout = vk::ImageLayout::GENERAL.as_raw() as u32
        }),
        ("motion has 64x40 of 64x48", &|it| it.motion.height = 40),
        ("specular hit distance was made without usage", &|it| {
            it.specular_distance.usage = 0
        }),
        ("the output is one of the inputs", &|it| it.output.image = 1),
        ("the output was made without usage", &|it| {
            it.output.usage = vk::ImageUsageFlags::SAMPLED.as_raw()
        }),
        ("its camera is not there", &|it| it.camera = null()),
        ("motion_to_uv", &|it| it.motion_to_uv = [0.0, 1.0]),
    ];
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    for (at, (named, change)) in changes.into_iter().enumerate() {
        engine.log.clear();
        let number = at as u64 * 10 + 1;
        assert_eq!(draw(&context, number, change), INVALID_ARGUMENT, "{named}");
        assert!(engine.log.contains(named), "{named}: {}", engine.log);
        let after = context.begin(&request(number + 1)).unwrap();
        assert_eq!(
            (after.provider, after.reason, after.raw_signals),
            (RSF_RR_OFF, RSF_RR_REASON_FAILED, 0)
        );
        // Chosen again, it is tried again.
        context.common.set_settings(Settings::default());
    }
    assert_eq!(draw(&context, 100, |_| {}), OK);
}

#[test]
fn an_input_that_is_not_offered_is_named_before_the_frame() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    let mut asked = request(1);
    asked.inputs &= !(RSF_RR_INPUT_ROUGHNESS | RSF_RR_INPUT_SPECULAR_ALBEDO);
    let decision = context.begin(&asked).unwrap();
    assert_eq!(
        (decision.provider, decision.reason),
        (RSF_RR_OFF, RSF_RR_REASON_INPUTS)
    );
    assert!(text(&decision).contains("roughness, specular albedo"));
}

#[test]
fn ngx_that_refuses_ends_the_provider_and_keeps_what_the_list_may_use() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    driver(|driver| driver.refuse_evaluate = true);
    assert_eq!(draw(&context, 1, |_| {}), FEATURE_FAILED);
    assert_eq!((context.waiting(), context.idle()), (1, false));
    let after = context.begin(&request(2)).unwrap();
    assert_eq!(
        (after.reason, after.history_reset),
        (RSF_RR_REASON_FAILED, 1)
    );
    driver(|driver| (driver.refuse_evaluate, driver.refuse_create) = (false, true));
    context.common.set_settings(Settings::default());
    assert_eq!(draw(&context, 3, |_| {}), FEATURE_FAILED);
    assert!(engine.log.contains("64x48 to 128x80"), "{}", engine.log);
}

#[test]
fn a_call_that_does_not_follow_the_decision_is_refused_and_ends_nothing() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    let camera = camera();
    let given = frame(&camera, 1);
    assert_eq!(context.evaluate(number(7), &given, 1), NOT_READY);
    assert_eq!(draw(&context, 1, |_| {}), OK);
    assert_eq!(context.evaluate(number(7), &given, 2), NOT_READY);
    assert_eq!(context.begin(&request(2)).unwrap().provider, RSF_RR_DLSS);
}

#[test]
fn a_timeline_that_falls_is_refused() {
    let mut engine = Engine::new(NVIDIA);
    let context = engine.sized();
    assert_eq!(draw(&context, 9, |_| {}), OK);
    assert_eq!(draw(&context, 8, |_| {}), INVALID_ARGUMENT);
}

#[test]
fn amds_provider_is_refused_by_name_on_vulkan() {
    for vendor in [NVIDIA, AMD] {
        let mut engine = Engine::new(vendor);
        let context = engine.context();
        let provider = context.common.provider(RSF_RR_FSR).unwrap();
        assert_eq!(provider.reason, RSF_RR_REASON_API);
        context.common.set_settings(Settings {
            choice: RSF_RR_FSR,
            ..Settings::default()
        });
        let decision = context.begin(&request(1)).unwrap();
        assert_eq!(
            (decision.reason, decision.raw_signals),
            (RSF_RR_REASON_API, 0)
        );
        assert!(text(&decision).contains("Direct3D 12 only"));
    }
    // Automatic on such a card says it too, beside that there is nothing else.
    let mut engine = Engine::new(AMD);
    let context = engine.context();
    let decision = context.begin(&request(1)).unwrap();
    assert_eq!(decision.reason, RSF_RR_REASON_NO_PROVIDER);
    assert!(text(&decision).contains("Direct3D 12 only"));
    assert_eq!(resize(&context, RENDER), Err(NOT_SUPPORTED));
    assert!(driver(|driver| driver.calls.is_empty()));
}

#[test]
fn an_engine_learns_what_to_enable_and_is_refused_by_the_name_of_what_it_left_out() {
    let mut engine = Engine::new(NVIDIA);
    let place = || unsafe { Place::read(&runtime()) }.unwrap();
    let names = |needs: &rsf_rrvk_requirements| -> Vec<String> {
        (0..needs.extension_count as usize)
            .map(|at| name(unsafe { *needs.extensions.add(at) }))
            .collect()
    };
    let handles = [number(1), number(2)];
    let instance = instance_needs(ngx(), &place());
    assert_eq!(
        (instance.reason, instance.features),
        (RSF_RR_REASON_NONE, 0)
    );
    let device = device_needs(ngx, &place(), NVIDIA, handles);
    assert_eq!(names(&device), NEEDED.map(|it| it.to_str().unwrap()));
    assert_eq!(device.features, engine.features);
    // A driver without the query: the extensions that are known.
    driver(|driver| driver.lists = false);
    let known = device_needs(ngx, &place(), NVIDIA, handles);
    assert!(names(&known).contains(&"VK_NVX_image_view_handle".to_owned()));
    // Another maker's card needs the timeline alone, and its driver is not looked for.
    let other = device_needs(|| panic!("asked"), &place(), AMD, handles);
    assert_eq!(
        (other.reason, other.extension_count, other.features),
        (RSF_RR_REASON_CARD, 0, RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE)
    );
    driver(|driver| (driver.lists, driver.unsupported) = (true, 2 | 4));
    let old = device_needs(ngx, &place(), NVIDIA, handles);
    assert_eq!(old.reason, RSF_RR_REASON_REFUSED);
    let why = name(old.text_utf8);
    assert!(
        why.contains("driver is too old") && why.contains("RTX"),
        "{why}"
    );
    driver(|driver| driver.unsupported = 0);

    let refused = |engine: &mut Engine| {
        let context = engine.context();
        let dlss = context.common.provider(RSF_RR_DLSS).unwrap();
        (dlss.reason, name(dlss.text_utf8))
    };
    engine.extensions.pop();
    let (reason, why) = refused(&mut engine);
    assert_eq!(reason, RSF_RR_REASON_REFUSED);
    assert!(why.contains("VK_KHR_push_descriptor") && !why.contains("binary_import"));
    engine.features = RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE;
    assert!(refused(&mut engine).1.contains("bufferDeviceAddress"));
}

#[test]
fn a_driver_that_is_too_old_is_said_with_the_version_it_takes() {
    let mut engine = Engine::new(NVIDIA);
    driver(|driver| driver.available = false);
    let context = engine.context();
    let dlss = context.common.provider(RSF_RR_DLSS).unwrap();
    assert_eq!(dlss.reason, RSF_RR_REASON_REFUSED);
    assert!(name(dlss.text_utf8).contains("580.00"));
    // NGX had started, and ends with the refusal.
    assert_eq!(driver(|driver| driver.calls.clone()), ["init", "shutdown"]);
}

#[test]
fn a_folder_without_the_model_and_no_folder_at_all_are_said_as_that() {
    let mut engine = Engine::new(NVIDIA);
    engine.runtime.directory_utf8 = c"C:\\definitely\\not\\here".as_ptr();
    let context = engine.context();
    let dlss = context.common.provider(RSF_RR_DLSS).unwrap();
    assert_eq!(dlss.reason, RSF_RR_REASON_RUNTIME_MISSING);
    assert!(name(dlss.text_utf8).contains("nvngx_dlssd.dll"));
    let setup = rsf_rrvk_setup {
        runtime: null(),
        ..engine.setup()
    };
    let context = unsafe { Context::create(&setup, ngx) }.unwrap();
    let dlss = context.common.provider(RSF_RR_DLSS).unwrap();
    assert_eq!(dlss.reason, RSF_RR_REASON_RUNTIME_MISSING);
}

#[test]
fn a_setup_that_is_not_whole_makes_no_context() {
    let mut engine = Engine::new(NVIDIA);
    let whole = engine.setup();
    let other = rsf_rrvk_runtime {
        abi_version: RSF_RRVK_ABI_VERSION + 1,
        ..runtime()
    };
    let nameless = rsf_rrvk_runtime {
        project_id_utf8: null(),
        ..runtime()
    };
    let changes: [(i32, Change<'_, rsf_rrvk_setup>); 8] = [
        (INVALID_ARGUMENT, &|it| it.struct_size -= 1),
        (ABI_MISMATCH, &|it| it.abi_version += 1),
        (INVALID_ARGUMENT, &|it| it.device = null_mut()),
        (INVALID_ARGUMENT, &|it| it.timeline = 0),
        (INVALID_ARGUMENT, &|it| it.features = 0),
        (INVALID_ARGUMENT, &|it| it.extensions = null()),
        (ABI_MISMATCH, &|it| it.runtime = &other),
        (INVALID_ARGUMENT, &|it| it.runtime = &nameless),
    ];
    for (at, (expected, change)) in changes.into_iter().enumerate() {
        let mut setup = whole;
        change(&mut setup);
        let result = unsafe { Context::create(&setup, ngx) }.err();
        assert_eq!(result, Some(expected), "{at}");
    }
}
