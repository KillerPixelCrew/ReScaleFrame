// SPDX-License-Identifier: MIT
//! DLSS Ray Reconstruction through `rescaleframe/ray_reconstruction_vulkan.h` on a real card, under
//! Khronos' validation layer: the requirements before there is a device, frames of one grey that must
//! come back grey, another size and another model while the old network is in use, and the end.
//! Needs RSF_VULKAN_RR_RUNTIME, the folder of nvngx_dlssd.dll, an NVIDIA RTX card and the layer.
use super::vulkan_gpu::{self, Library, NO_LOADER};
use super::{TestResult, check};
use crate::dxgi_format::half_to_f32;
use crate::sys::*;
use crate::vulkan_fg_copy::COLOR_RANGE;
use ash::vk::{self, Handle as _};
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

const LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";
const OUTPUT: [u32; 2] = [1920, 1080];
/// `RSF_QUALITY_PERFORMANCE`: the plan is 960x540, and tiles of 16 make 960x544 of it.
const QUALITY: u32 = 3;
const TILED: [u32; 2] = [960, 544];
const GREY: f32 = 0.25;
const PIXEL: usize = 8;
const UNDEFINED: vk::ImageLayout = vk::ImageLayout::UNDEFINED;
const WRITE: vk::ImageLayout = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
const COPY: vk::ImageLayout = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
const READ: vk::ImageLayout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
const GENERAL: vk::ImageLayout = vk::ImageLayout::GENERAL;
const WAIT_NS: u64 = 15_000_000_000;

static ERRORS: AtomicU32 = AtomicU32::new(0);
/// Of images NVIDIA's library makes and names itself. With its default model the first evaluation of a
/// network reads two of them before it gave them a layout (nvngx_dlssd.dll 310.9.1). They hold nothing
/// of ours, and nothing here can reach them.
static THEIRS: AtomicU32 = AtomicU32::new(0);

fn is_theirs(message: &str) -> bool {
    message.contains("expects VkImage")
        && message.contains("[nv.ngx.dlssd.resource]")
        && message.contains("VUID-vkCmdDraw-None-09600")
}

unsafe extern "system" fn heard(
    _: vk::DebugUtilsMessageSeverityFlagsEXT,
    _: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _: *mut c_void,
) -> vk::Bool32 {
    let text = unsafe { (*data).message_as_c_str() }.unwrap_or(c"");
    let text = text.to_string_lossy();
    let count = if is_theirs(&text) { &THEIRS } else { &ERRORS };
    count.fetch_add(1, Ordering::Relaxed);
    eprintln!("validation: {text}");
    vk::FALSE
}

unsafe extern "C" fn log(_: *mut c_void, message: *const c_char) {
    println!("{}", unsafe { CStr::from_ptr(message) }.to_string_lossy());
}

fn text(raw: *const c_char) -> String {
    unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned()
}

fn record<T>() -> u32 {
    size_of::<T>() as u32
}

/// Everything in the order it is given back.
struct Gpu {
    context: *mut rsf_rrvk,
    device: Option<ash::Device>,
    timeline: vk::Semaphore,
    pool: vk::CommandPool,
    views: Vec<vk::ImageView>,
    images: Vec<(vk::Image, vk::DeviceMemory)>,
    buffer: (vk::Buffer, vk::DeviceMemory),
    messenger: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    instance: ash::Instance,
    _library: Library,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            if let Some(device) = &self.device {
                let _ = device.device_wait_idle();
                if rsf_rrvk_destroy(self.context) != 0 {
                    // NGX still has the device: it stays until the process ends.
                    eprintln!("the ray reconstruction context did not go");
                    return;
                }
                for &view in &self.views {
                    device.destroy_image_view(view, None);
                }
                for &(image, memory) in &self.images {
                    device.destroy_image(image, None);
                    device.free_memory(memory, None);
                }
                device.destroy_buffer(self.buffer.0, None);
                device.free_memory(self.buffer.1, None);
                device.destroy_command_pool(self.pool, None);
                device.destroy_semaphore(self.timeline, None);
                device.destroy_device(None);
            }
            if let Some((utils, messenger)) = &self.messenger {
                utils.destroy_debug_utils_messenger(*messenger, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

/// The images of one input size.
struct Inputs {
    given: rsf_rrvk_frame,
    /// Each with what it is cleared to.
    values: Vec<(u64, [f32; 4])>,
    fresh: bool,
}

struct Bench {
    gpu: Gpu,
    queue: vk::Queue,
    memory: vk::PhysicalDeviceMemoryProperties,
    commands: vk::CommandBuffer,
    camera: rsf_camera_frame,
    number: u64,
}

fn names(needs: &rsf_rrvk_requirements) -> Vec<*const c_char> {
    (0..needs.extension_count as usize)
        .map(|at| unsafe { *needs.extensions.add(at) })
        .collect()
}

impl Bench {
    /// None: there is nothing here that could run it, which was said.
    fn open(directory: &CStr) -> TestResult<Option<Self>> {
        let runtime = rsf_rrvk_runtime {
            struct_size: record::<rsf_rrvk_runtime>(),
            abi_version: RSF_RRVK_ABI_VERSION,
            directory_utf8: directory.as_ptr(),
            project_id_utf8: c"d9435fe3-13d4-4d81-b880-ccb98271f876".as_ptr(),
            engine_version_utf8: c"1.0".as_ptr(),
            ..Default::default()
        };
        let mut needs = rsf_rrvk_requirements {
            struct_size: record::<rsf_rrvk_requirements>(),
            ..Default::default()
        };
        check(
            unsafe { rsf_rrvk_instance_requirements(&runtime, &mut needs) } == 0,
            "instance requirements",
        )?;
        if needs.reason != RSF_RR_REASON_NONE {
            println!("SKIP: {}", text(needs.text_utf8));
            return Ok(None);
        }
        let (library, entry) = vulkan_gpu::entry(None)?;
        let layers = unsafe { entry.enumerate_instance_layer_properties() }?;
        if !layers
            .iter()
            .any(|layer| layer.layer_name_as_c_str() == Ok(LAYER))
        {
            println!("SKIP: Khronos' validation layer is not installed");
            return Ok(None);
        }
        let mut extensions = names(&needs);
        extensions.push(ash::ext::debug_utils::NAME.as_ptr());
        let layers = [LAYER.as_ptr()];
        let app = vk::ApplicationInfo::default()
            .application_name(c"ReScaleFrame ray reconstruction fixture")
            .api_version(vk::API_VERSION_1_3);
        let info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_layer_names(&layers)
            .enabled_extension_names(&extensions);
        let instance = unsafe { entry.create_instance(&info, None) }?;
        let utils = ash::ext::debug_utils::Instance::new(&entry, &instance);
        let mut gpu = Gpu {
            context: ptr::null_mut(),
            device: None,
            timeline: vk::Semaphore::null(),
            pool: vk::CommandPool::null(),
            views: Vec::new(),
            images: Vec::new(),
            buffer: Default::default(),
            messenger: None,
            instance,
            _library: library,
        };
        let messages = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR)
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::GENERAL,
            )
            .pfn_user_callback(Some(heard));
        let messenger = unsafe { utils.create_debug_utils_messenger(&messages, None) }?;
        gpu.messenger = Some((utils, messenger));

        let (instance_proc, device_proc) = vulkan_gpu::procs(&entry, &gpu.instance);
        let raw_instance = gpu.instance.handle().as_raw() as *mut c_void;
        let devices = unsafe { gpu.instance.enumerate_physical_devices() }?;
        // The one vulkan_gpu::create_device takes.
        let discrete = |device: &vk::PhysicalDevice| {
            unsafe { gpu.instance.get_physical_device_properties(*device) }.device_type
                == vk::PhysicalDeviceType::DISCRETE_GPU
        };
        let physical = devices
            .iter()
            .copied()
            .find(discrete)
            .or(devices.first().copied())
            .ok_or("no GPU")?;
        let raw_physical = physical.as_raw() as *mut c_void;
        check(
            unsafe {
                rsf_rrvk_device_requirements(
                    &runtime,
                    raw_instance,
                    raw_physical,
                    instance_proc,
                    &mut needs,
                )
            } == 0,
            "device requirements",
        )?;
        println!("device: {}", text(needs.text_utf8));
        if needs.reason != RSF_RR_REASON_NONE {
            println!("SKIP: this card and driver cannot run it");
            return Ok(None);
        }
        let extensions = names(&needs);
        for &name in &extensions {
            println!("device extension {}", text(name));
        }
        // It enables every feature the card has.
        let (created_on, device, family) =
            vulkan_gpu::create_device(&gpu.instance, "Ray reconstruction fixture", &extensions)?;
        gpu.device = Some(device.clone());
        check(created_on == physical, "one physical device")?;
        let memory = unsafe { gpu.instance.get_physical_device_memory_properties(physical) };
        let commands = unsafe {
            let mut kind =
                vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            let info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
            gpu.timeline = device.create_semaphore(&info, None)?;
            let info = vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
            gpu.pool = device.create_command_pool(&info, None)?;
            let info = vk::CommandBufferAllocateInfo::default()
                .command_pool(gpu.pool)
                .command_buffer_count(1);
            device.allocate_command_buffers(&info)?[0]
        };
        let info = vk::BufferCreateInfo::default()
            .size(u64::from(OUTPUT[0] * OUTPUT[1]) * PIXEL as u64)
            .usage(vk::BufferUsageFlags::TRANSFER_DST);
        gpu.buffer.0 = unsafe { device.create_buffer(&info, None) }?;
        gpu.buffer.1 = vulkan_gpu::allocate(
            &device,
            &memory,
            unsafe { device.get_buffer_memory_requirements(gpu.buffer.0) },
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        unsafe { device.bind_buffer_memory(gpu.buffer.0, gpu.buffer.1, 0) }?;

        let setup = rsf_rrvk_setup {
            struct_size: record::<rsf_rrvk_setup>(),
            abi_version: RSF_RRVK_ABI_VERSION,
            runtime: &runtime,
            instance: raw_instance,
            physical_device: raw_physical,
            device: device.handle().as_raw() as *mut c_void,
            instance_proc,
            device_proc,
            extensions: extensions.as_ptr(),
            extension_count: extensions.len() as u32,
            features: needs.features,
            timeline: gpu.timeline.as_raw(),
            log: Some(log),
            ..Default::default()
        };
        check(
            unsafe { rsf_rrvk_create(&setup, &mut gpu.context) } == 0,
            "create the context",
        )?;
        let mut provider = rsf_rr_provider {
            struct_size: record::<rsf_rr_provider>(),
            ..Default::default()
        };
        check(
            unsafe { rsf_rrvk_get_provider(gpu.context, RSF_RR_DLSS, &mut provider) } == 0
                && provider.reason == RSF_RR_REASON_NONE,
            "the card can, so the provider has to start",
        )?;
        let queue = unsafe { device.get_device_queue(family, 0) };
        Ok(Some(Self {
            gpu,
            queue,
            memory,
            commands,
            camera: camera(),
            number: 0,
        }))
    }

    fn device(&self) -> ash::Device {
        self.gpu.device.clone().expect("an open device")
    }

    fn resize(&mut self, size: [u32; 2]) -> TestResult<(i32, rsf_srvk_engine_inputs)> {
        let mut extent = rsf_srvk_engine_inputs {
            struct_size: record::<rsf_srvk_engine_inputs>(),
            abi_version: RSF_SRVK_ENGINE_INPUTS_ABI_VERSION,
            width: size[0],
            height: size[1],
            log: Some(log),
            ..Default::default()
        };
        let result = unsafe {
            rsf_rrvk_set_size(self.gpu.context, QUALITY, OUTPUT[0], OUTPUT[1], &mut extent)
        };
        println!(
            "asked {}x{}: {result}, taken {}x{}, plan {}x{}, range {}x{} to {}x{}",
            size[0],
            size[1],
            extent.width,
            extent.height,
            extent.planned_width,
            extent.planned_height,
            extent.min_width,
            extent.min_height,
            extent.max_width,
            extent.max_height
        );
        Ok((result, extent))
    }

    fn image(
        &mut self,
        size: [u32; 2],
        format: vk::Format,
        layout: vk::ImageLayout,
        extra: vk::ImageUsageFlags,
    ) -> TestResult<rsf_rrvk_image> {
        let device = self.device();
        let usage = extra | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
        let extent = vk::Extent3D {
            width: size[0],
            height: size[1],
            depth: 1,
        };
        let image = vulkan_gpu::create_image(
            &device,
            &self.memory,
            &mut self.gpu.images,
            extent,
            format,
            usage,
        )?;
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(COLOR_RANGE);
        let view = unsafe { device.create_image_view(&info, None) }?;
        self.gpu.views.push(view);
        Ok(rsf_rrvk_image {
            image: image.as_raw(),
            view: view.as_raw(),
            format: format.as_raw() as u32,
            width: size[0],
            height: size[1],
            layout: layout.as_raw() as u32,
            usage: usage.as_raw(),
            reserved: 0,
        })
    }

    fn inputs(&mut self, render: [u32; 2]) -> TestResult<Inputs> {
        let half = vk::Format::R16G16B16A16_SFLOAT;
        let mut values = Vec::new();
        let mut guide = |format, value| -> TestResult<rsf_rrvk_image> {
            let image = self.image(render, format, READ, vk::ImageUsageFlags::empty())?;
            values.push((image.image, value));
            Ok(image)
        };
        let mut given = rsf_rrvk_frame {
            struct_size: record::<rsf_rrvk_frame>(),
            motion_to_uv: [1.0, 1.0],
            pre_exposure: 1.0,
            view_space_to_meters: 1.0,
            color: guide(half, [GREY, GREY, GREY, 1.0])?,
            depth: guide(vk::Format::R32_SFLOAT, [0.02, 0.0, 0.0, 0.0])?,
            motion: guide(vk::Format::R16G16_SFLOAT, [0.0; 4])?,
            normals: guide(half, [0.0, 0.0, 1.0, 0.0])?,
            roughness: guide(vk::Format::R8_UNORM, [0.5, 0.0, 0.0, 0.0])?,
            diffuse_albedo: guide(vk::Format::R8G8B8A8_UNORM, [0.5, 0.5, 0.5, 1.0])?,
            specular_albedo: guide(vk::Format::R8G8B8A8_UNORM, [0.04, 0.04, 0.04, 1.0])?,
            specular_distance: guide(vk::Format::R16_SFLOAT, [5.0, 0.0, 0.0, 0.0])?,
            ..Default::default()
        };
        given.output = self.image(
            OUTPUT,
            half,
            GENERAL,
            vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
        )?;
        [self.camera.render_width, self.camera.render_height] = render;
        Ok(Inputs {
            given,
            values,
            fresh: true,
        })
    }

    /// One whole frame; returns the mean of the picture's red over its middle.
    fn draw(&mut self, inputs: &mut Inputs, flags: u32) -> TestResult<f32> {
        self.number += 1;
        let number = self.number;
        let request = rsf_rr_request {
            struct_size: record::<rsf_rr_request>(),
            sr_backend: RSF_SR_AUTO,
            frame: number,
            inputs: RSF_RR_INPUT_COLOR
                | RSF_RR_INPUT_DEPTH
                | RSF_RR_INPUT_MOTION
                | RSF_RR_INPUT_CAMERA
                | RSF_RR_INPUT_NORMALS
                | RSF_RR_INPUT_ROUGHNESS
                | RSF_RR_INPUT_DIFFUSE_ALBEDO
                | RSF_RR_INPUT_SPECULAR_ALBEDO
                | RSF_RR_INPUT_SPECULAR_DISTANCE,
            render_width: inputs.given.color.width,
            render_height: inputs.given.color.height,
        };
        let mut decision = rsf_rr_decision {
            struct_size: record::<rsf_rr_decision>(),
            ..Default::default()
        };
        check(
            unsafe { rsf_rrvk_begin_frame(self.gpu.context, &request, &mut decision) } == 0,
            "decide the frame",
        )?;
        check(
            decision.kind == RSF_RR_KIND_JOINT,
            &text(decision.text_utf8),
        )?;
        let device = self.device();
        let commands = self.commands;
        let turn = |image, from, to| vulkan_gpu::transition(&device, commands, image, from, to);
        let output = inputs.given.output.image;
        unsafe {
            device.reset_command_buffer(commands, vk::CommandBufferResetFlags::empty())?;
            let info = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            device.begin_command_buffer(commands, &info)?;
        }
        if inputs.fresh {
            for &(image, value) in &inputs.values {
                turn(image, UNDEFINED, WRITE);
                vulkan_gpu::fill(&device, commands, image, value);
                turn(image, WRITE, READ);
            }
            inputs.fresh = false;
        }
        turn(output, UNDEFINED, WRITE);
        vulkan_gpu::fill(&device, commands, output, [9.0; 4]);
        turn(output, WRITE, GENERAL);
        inputs.given.frame = number;
        inputs.given.flags = flags;
        inputs.given.camera = &self.camera;
        let result = unsafe {
            rsf_rrvk_evaluate(
                self.gpu.context,
                commands.as_raw() as *mut c_void,
                &inputs.given,
                number,
            )
        };
        turn(output, GENERAL, COPY);
        let region = vk::BufferImageCopy::default()
            .image_extent(vk::Extent3D {
                width: OUTPUT[0],
                height: OUTPUT[1],
                depth: 1,
            })
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            );
        let host = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::HOST_READ);
        unsafe {
            device.cmd_copy_image_to_buffer(
                commands,
                vk::Image::from_raw(output),
                COPY,
                self.gpu.buffer.0,
                &[region],
            );
            device.cmd_pipeline_barrier(
                commands,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[host],
                &[],
                &[],
            );
            device.end_command_buffer(commands)?;
            let (signals, values, lists) = ([self.gpu.timeline], [number], [commands]);
            let mut timeline =
                vk::TimelineSemaphoreSubmitInfo::default().signal_semaphore_values(&values);
            let submit = vk::SubmitInfo::default()
                .command_buffers(&lists)
                .signal_semaphores(&signals)
                .push_next(&mut timeline);
            device.queue_submit(self.queue, &[submit], vk::Fence::null())?;
            let wait = vk::SemaphoreWaitInfo::default()
                .semaphores(&signals)
                .values(&values);
            device.wait_semaphores(&wait, WAIT_NS)?;
        }
        check(result == 0, "evaluate the frame")?;
        self.middle(&device)
    }

    fn middle(&self, device: &ash::Device) -> TestResult<f32> {
        let memory = self.gpu.buffer.1;
        let [width, height] = OUTPUT.map(|side| side as usize);
        let mapped =
            unsafe { device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) }?;
        let texels =
            unsafe { std::slice::from_raw_parts(mapped.cast::<[u16; 4]>(), width * height) };
        let (mut sum, mut count) = (0.0, 0.0);
        for y in height / 4..height * 3 / 4 {
            for texel in &texels[y * width + width / 4..y * width + width * 3 / 4] {
                sum += f64::from(half_to_f32(texel[0]));
                count += 1.0;
            }
        }
        unsafe { device.unmap_memory(memory) };
        Ok((sum / count) as f32)
    }

    fn grey(&mut self, inputs: &mut Inputs, frames: u32, what: &str) -> TestResult {
        for at in 0..frames {
            let mean = self.draw(inputs, if at == 0 { RSF_RRVK_RESET } else { 0 })?;
            println!("{what}, frame {at}: mean {mean}");
            // A network, not a filter: near the grey it was given, and not what stood there before.
            check(
                (mean - GREY).abs() < 0.1 * GREY,
                &format!("{what}: {mean} of {GREY}"),
            )?;
        }
        Ok(())
    }
}

fn camera() -> rsf_camera_frame {
    let mut whole = [0.0; 16];
    for at in [0, 5, 10, 15] {
        whole[at] = 1.0;
    }
    // Inverted depth without a far plane, near at 0.1, looking down -Z; row vectors.
    let focal = 1.0 / 0.5f32.tan();
    let aspect = OUTPUT[0] as f32 / OUTPUT[1] as f32;
    let mut view_to_clip = [0.0; 16];
    view_to_clip[0] = focal / aspect;
    view_to_clip[5] = focal;
    view_to_clip[11] = -1.0;
    view_to_clip[14] = 0.1;
    rsf_camera_frame {
        struct_size: record::<rsf_camera_frame>(),
        abi_version: RSF_GAME_CAMERA_ABI_VERSION,
        view_to_clip,
        view_to_world: whole,
        world_to_view: whole,
        clip_to_previous_clip: whole,
        output_width: OUTPUT[0],
        output_height: OUTPUT[1],
        near_plane: 0.1,
        vertical_fov_radians: 1.0,
        depth_inverted: 1,
        frame_time_seconds: 0.016,
        ..Default::default()
    }
}

fn run(directory: &CStr) -> TestResult<bool> {
    let Some(mut bench) = Bench::open(directory)? else {
        return Ok(false);
    };
    let (result, extent) = bench.resize([0, 0])?;
    check(result == 0, "NVIDIA's plan")?;
    let mut planned = bench.inputs([extent.width, extent.height])?;
    bench.grey(&mut planned, 4, "planned size")?;

    // Whether NVIDIA allows the size is NVIDIA's answer. Both of ours are held to it.
    let within = (extent.min_width..=extent.max_width).contains(&TILED[0])
        && (extent.min_height..=extent.max_height).contains(&TILED[1]);
    let (result, _) = bench.resize(TILED)?;
    check((result == 0) == within, "the answer follows the range")?;
    if within {
        let mut tiled = bench.inputs(TILED)?;
        bench.grey(&mut tiled, 4, "in tiles of 16")?;
    }
    let (result, _) = bench.resize([16, 16])?;
    check(result != 0, "a size far below the range is refused")?;
    let (result, _) = bench.resize([extent.width, extent.height])?;
    check(result == 0, "back to the plan")?;
    [bench.camera.render_width, bench.camera.render_height] = [extent.width, extent.height];

    let mut options = rsf_rr_options {
        struct_size: record::<rsf_rr_options>(),
        ..Default::default()
    };
    check(
        unsafe { rsf_rrvk_get_options(bench.gpu.context, &mut options) } == 0,
        "options",
    )?;
    options.dlss_preset = 4;
    check(
        unsafe { rsf_rrvk_set_options(bench.gpu.context, &options) } == 0,
        "another model",
    )?;
    bench.grey(&mut planned, 3, "model D")?;
    drop(bench);
    let errors = ERRORS.load(Ordering::Relaxed);
    check(errors == 0, &format!("{errors} validation errors"))?;
    Ok(true)
}

#[unsafe(no_mangle)]
extern "C" fn rsf_rr_vulkan_fixture() -> i32 {
    let Ok(directory) = std::env::var("RSF_VULKAN_RR_RUNTIME") else {
        println!("SKIP: set RSF_VULKAN_RR_RUNTIME to the folder of nvngx_dlssd.dll");
        return 77;
    };
    match CString::new(directory)
        .map_err(Into::into)
        .and_then(|directory| run(&directory))
    {
        Ok(true) => {
            println!(
                "PASS: DLSS Ray Reconstruction on Vulkan under validation, {} messages about images \
                 of NVIDIA's own",
                THEIRS.load(Ordering::Relaxed)
            );
            0
        }
        Ok(false) => 77,
        Err(error) if error.to_string() == NO_LOADER => {
            println!("SKIP: {error}");
            77
        }
        Err(error) => {
            eprintln!("Vulkan ray reconstruction fixture FAILED: {error}");
            1
        }
    }
}
