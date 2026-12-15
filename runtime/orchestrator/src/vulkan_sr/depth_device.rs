// SPDX-License-Identifier: MIT
//! Manual Windows Vulkan test of the packed-depth extraction inside the SR owner.
use super::{Handle, Image, Setup, depth_copy, depth_storage, rsf_vk_function};
use ash::vk::{self, Handle as _};
use std::ffi::{CStr, c_char};

use std::sync::LazyLock;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA,
};

// Load only for this opt-in test. Keep both resolvers valid for the process.
static PROCS: LazyLock<(vk::PFN_vkGetInstanceProcAddr, vk::PFN_vkGetDeviceProcAddr)> =
    LazyLock::new(|| unsafe {
        let dll = LoadLibraryExA(
            c"vulkan-1.dll".as_ptr().cast(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        assert!(!dll.is_null(), "missing Vulkan loader");
        let instance = GetProcAddress(dll, c"vkGetInstanceProcAddr".as_ptr().cast()).unwrap();
        let device = GetProcAddress(dll, c"vkGetDeviceProcAddr".as_ptr().cast()).unwrap();
        (
            std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                vk::PFN_vkGetInstanceProcAddr,
            >(instance),
            std::mem::transmute::<unsafe extern "system" fn() -> isize, vk::PFN_vkGetDeviceProcAddr>(
                device,
            ),
        )
    });

unsafe extern "C" fn instance_proc(object: Handle, name: *const c_char) -> rsf_vk_function {
    unsafe {
        std::mem::transmute::<vk::PFN_vkVoidFunction, rsf_vk_function>((PROCS.0)(
            vk::Instance::from_raw(object as u64),
            name,
        ))
    }
}

unsafe extern "C" fn device_proc(object: Handle, name: *const c_char) -> rsf_vk_function {
    unsafe {
        std::mem::transmute::<vk::PFN_vkVoidFunction, rsf_vk_function>((PROCS.1)(
            vk::Device::from_raw(object as u64),
            name,
        ))
    }
}

#[test]
#[ignore = "Requires a Windows Vulkan device and the Vulkan SDK loader import library"]
fn depth_device_roundtrip() {
    use vk::{
        AccessFlags as A, ImageAspectFlags as Aspect, ImageLayout as L, PipelineStageFlags as S,
    };
    const W: u32 = 37;
    const H: u32 = 19;
    const COUNT: usize = (W * H) as usize;
    const VALUE: f32 = 0.375;
    let extent = vk::Extent3D {
        width: W,
        height: H,
        depth: 1,
    };
    let ds = Aspect::DEPTH | Aspect::STENCIL;
    let range = |aspect| {
        vk::ImageSubresourceRange::default()
            .aspect_mask(aspect)
            .level_count(1)
            .layer_count(1)
    };
    // SAFETY: this test owns a single queue, submits once and waits before all
    // readback and destruction. The loader remains loaded for the entire process.
    unsafe {
        let entry = ash::Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: PROCS.0,
        });
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let instance = entry
            .create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )
            .unwrap();
        let fmt = vk::Format::D32_SFLOAT_S8_UINT;
        let (physical, family) = instance
            .enumerate_physical_devices()
            .unwrap()
            .into_iter()
            .find_map(|p| {
                let features = instance
                    .get_physical_device_format_properties(p, fmt)
                    .optimal_tiling_features;
                if !features.contains(
                    vk::FormatFeatureFlags::SAMPLED_IMAGE
                        | vk::FormatFeatureFlags::TRANSFER_SRC
                        | vk::FormatFeatureFlags::TRANSFER_DST
                        | vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT,
                ) {
                    return None;
                }
                instance
                    .get_physical_device_queue_family_properties(p)
                    .iter()
                    .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                    .map(|i| (p, i as u32))
            })
            .expect("D32S8 graphics device");
        let props = instance.get_physical_device_properties(physical);
        eprintln!(
            "Vulkan device {:?}",
            CStr::from_ptr(props.device_name.as_ptr())
        );
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let device = instance
            .create_device(
                physical,
                &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
                None,
            )
            .unwrap();
        let queue = device.get_device_queue(family, 0);
        let setup = Setup {
            instance: instance.handle().as_raw() as Handle,
            physical_device: physical.as_raw() as Handle,
            device: device.handle().as_raw() as Handle,
            instance_proc: Some(instance_proc),
            device_proc: Some(device_proc),
            ..std::mem::zeroed()
        };
        let mem = instance.get_physical_device_memory_properties(physical);
        let allocate = |req: vk::MemoryRequirements, flags: vk::MemoryPropertyFlags| {
            let index = (0..mem.memory_type_count)
                .find(|i| {
                    req.memory_type_bits & (1u32 << *i) != 0
                        && mem.memory_types[*i as usize].property_flags.contains(flags)
                })
                .expect("compatible memory");
            device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index),
                    None,
                )
                .unwrap()
        };
        let depth = device
            .create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(fmt)
                    .extent(extent)
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(
                        vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                            | vk::ImageUsageFlags::TRANSFER_DST
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::SAMPLED,
                    ),
                None,
            )
            .unwrap();
        let depth_mem = allocate(
            device.get_image_memory_requirements(depth),
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        );
        device.bind_image_memory(depth, depth_mem, 0).unwrap();
        let buf = device
            .create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(COUNT as u64 * 4)
                    .usage(vk::BufferUsageFlags::TRANSFER_DST),
                None,
            )
            .unwrap();
        let host_mem = allocate(
            device.get_buffer_memory_requirements(buf),
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        );
        device.bind_buffer_memory(buf, host_mem, 0).unwrap();
        let scratch = depth_storage::Storage::new(&setup, W, H).unwrap();
        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(family),
                None,
            )
            .unwrap();
        let commands = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .unwrap();
        let cmd = commands[0];
        device
            .begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .unwrap();
        let transition = |image, aspect, old, new, src, dst| {
            let barrier = vk::ImageMemoryBarrier::default()
                .image(image)
                .subresource_range(range(aspect))
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .old_layout(old)
                .new_layout(new)
                .src_access_mask(src)
                .dst_access_mask(dst);
            device.cmd_pipeline_barrier(
                cmd,
                S::ALL_COMMANDS,
                S::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
        };
        transition(
            depth,
            ds,
            L::UNDEFINED,
            L::TRANSFER_DST_OPTIMAL,
            A::empty(),
            A::TRANSFER_WRITE,
        );
        device.cmd_clear_depth_stencil_image(
            cmd,
            depth,
            L::TRANSFER_DST_OPTIMAL,
            &vk::ClearDepthStencilValue {
                depth: VALUE,
                stencil: 0x9d,
            },
            &[range(ds)],
        );
        transition(
            depth,
            ds,
            L::TRANSFER_DST_OPTIMAL,
            L::SHADER_READ_ONLY_OPTIMAL,
            A::TRANSFER_WRITE,
            A::SHADER_READ,
        );
        let source = Image {
            device: setup.device,
            image: depth.as_raw(),
            format: fmt.as_raw() as u32,
            width: W,
            height: H,
            layout: L::SHADER_READ_ONLY_OPTIMAL.as_raw() as u32,
            copy_source: 1,
        };
        depth_copy::record(
            &setup,
            cmd.as_raw() as Handle,
            &source,
            scratch.image(),
            scratch.buffer(),
        )
        .unwrap();
        let result = vk::Image::from_raw(scratch.image());
        transition(
            result,
            Aspect::COLOR,
            L::SHADER_READ_ONLY_OPTIMAL,
            L::TRANSFER_SRC_OPTIMAL,
            A::MEMORY_WRITE | A::SHADER_READ,
            A::TRANSFER_READ,
        );
        let region = vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(Aspect::COLOR)
                    .layer_count(1),
            )
            .image_extent(extent);
        device.cmd_copy_image_to_buffer(cmd, result, L::TRANSFER_SRC_OPTIMAL, buf, &[region]);
        let host = vk::MemoryBarrier::default()
            .src_access_mask(A::TRANSFER_WRITE)
            .dst_access_mask(A::HOST_READ);
        device.cmd_pipeline_barrier(
            cmd,
            S::TRANSFER,
            S::HOST,
            vk::DependencyFlags::empty(),
            &[host],
            &[],
            &[],
        );
        device.end_command_buffer(cmd).unwrap();
        device
            .queue_submit(
                queue,
                &[vk::SubmitInfo::default().command_buffers(&commands)],
                vk::Fence::null(),
            )
            .unwrap();
        device.queue_wait_idle(queue).unwrap();
        let ptr = device
            .map_memory(host_mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            .unwrap();
        let values = std::slice::from_raw_parts(ptr.cast::<f32>(), COUNT).to_vec();
        device.unmap_memory(host_mem);
        device.destroy_command_pool(pool, None);
        drop(scratch);
        device.destroy_buffer(buf, None);
        device.free_memory(host_mem, None);
        device.destroy_image(depth, None);
        device.free_memory(depth_mem, None);
        device.destroy_device(None);
        instance.destroy_instance(None);
        for (i, v) in values.iter().enumerate() {
            assert_eq!(v.to_bits(), VALUE.to_bits(), "depth mismatch at {i}");
        }
        eprintln!("{COUNT} depth samples matched {VALUE} bit-for-bit");
    }
}
