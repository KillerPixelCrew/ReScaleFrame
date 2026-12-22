// SPDX-License-Identifier: MIT
//! STUAA on a real Vulkan device beside STUAA on Direct3D 12: the same frames have to give the same
//! picture. Ignored by default, since it needs a Vulkan device.
use crate::checks::{Bench, TURN, options};
use crate::half;
use crate::methods::camera;
use crate::scene::Scenario;
use ash::vk::{self, Handle as _};
use rsf_game_sys::{RSF_GAME_FRAME_ABI_VERSION, rsf_frame_record};
use rsf_orchestrator::sys::*;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

unsafe extern "C" {
    fn rsf_srvk_create(setup: *const rsf_srvk_setup, out: *mut *mut c_void) -> i32;
    fn rsf_srvk_evaluate(
        owner: *mut c_void,
        commands: *mut c_void,
        frame: *const rsf_srvk_frame,
    ) -> i32;
    fn rsf_srvk_retire_commands(owner: *mut c_void, commands: *mut c_void);
    fn rsf_srvk_destroy(owner: *mut c_void) -> i32;
}

static PROCS: OnceLock<(vk::PFN_vkGetInstanceProcAddr, vk::PFN_vkGetDeviceProcAddr)> =
    OnceLock::new();

unsafe extern "C" fn instance_proc(object: *mut c_void, name: *const c_char) -> rsf_vk_function {
    let instance = vk::Instance::from_raw(object as u64);
    unsafe {
        std::mem::transmute::<vk::PFN_vkVoidFunction, rsf_vk_function>((PROCS.get().unwrap().0)(
            instance, name,
        ))
    }
}
unsafe extern "C" fn device_proc(object: *mut c_void, name: *const c_char) -> rsf_vk_function {
    let device = vk::Device::from_raw(object as u64);
    unsafe {
        std::mem::transmute::<vk::PFN_vkVoidFunction, rsf_vk_function>((PROCS.get().unwrap().1)(
            device, name,
        ))
    }
}

struct Vulkan {
    _entry: ash::Entry,
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    queue: vk::Queue,
    commands: vk::CommandBuffer,
}

struct Shared {
    image: vk::Image,
    size: [u32; 2],
    format: vk::Format,
    texel: usize,
    buffer: vk::Buffer,
    mapped: *mut u8,
}

impl Vulkan {
    unsafe fn new() -> Self {
        unsafe {
            let entry = ash::Entry::load().expect("a Vulkan loader");
            let application =
                vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 0, 0));
            let instance = entry
                .create_instance(
                    &vk::InstanceCreateInfo::default().application_info(&application),
                    None,
                )
                .unwrap();
            let get = entry.static_fn().get_instance_proc_addr;
            let device_get = get(instance.handle(), c"vkGetDeviceProcAddr".as_ptr()).unwrap();
            PROCS.get_or_init(|| {
                (
                    get,
                    std::mem::transmute::<unsafe extern "system" fn(), vk::PFN_vkGetDeviceProcAddr>(
                        device_get,
                    ),
                )
            });
            let physical = *instance
                .enumerate_physical_devices()
                .unwrap()
                .iter()
                .find(|&&physical| {
                    instance
                        .get_physical_device_properties(physical)
                        .device_type
                        == vk::PhysicalDeviceType::DISCRETE_GPU
                })
                .expect("a discrete GPU");
            let family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .unwrap() as u32;
            let queues = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(family)
                .queue_priorities(&[1.0])];
            // No optional feature and no extension: STUAA has to do without.
            let device = instance
                .create_device(
                    physical,
                    &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
                    None,
                )
                .unwrap();
            let pool = device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )
                .unwrap();
            let commands = device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .command_buffer_count(1),
                )
                .unwrap()[0];
            let queue = device.get_device_queue(family, 0);
            Self {
                _entry: entry,
                instance,
                physical,
                device,
                queue,
                commands,
            }
        }
    }

    unsafe fn memory(
        &self,
        wanted: vk::MemoryRequirements,
        flags: vk::MemoryPropertyFlags,
    ) -> vk::DeviceMemory {
        unsafe {
            let types = self
                .instance
                .get_physical_device_memory_properties(self.physical);
            let index = (0..types.memory_type_count)
                .find(|&i| {
                    wanted.memory_type_bits & 1 << i != 0
                        && types.memory_types[i as usize]
                            .property_flags
                            .contains(flags)
                })
                .unwrap();
            self.device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(wanted.size)
                        .memory_type_index(index),
                    None,
                )
                .unwrap()
        }
    }

    unsafe fn shared(&self, size: [u32; 2], format: vk::Format, texel: usize) -> Shared {
        unsafe {
            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D {
                            width: size[0],
                            height: size[1],
                            depth: 1,
                        })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .usage(
                            vk::ImageUsageFlags::SAMPLED
                                | vk::ImageUsageFlags::TRANSFER_SRC
                                | vk::ImageUsageFlags::TRANSFER_DST,
                        ),
                    None,
                )
                .unwrap();
            let memory = self.memory(
                self.device.get_image_memory_requirements(image),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            );
            self.device.bind_image_memory(image, memory, 0).unwrap();
            let bytes = u64::from(size[0] * size[1]) * texel as u64;
            let buffer = self
                .device
                .create_buffer(
                    &vk::BufferCreateInfo::default().size(bytes).usage(
                        vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
                    ),
                    None,
                )
                .unwrap();
            let memory = self.memory(
                self.device.get_buffer_memory_requirements(buffer),
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            );
            self.device.bind_buffer_memory(buffer, memory, 0).unwrap();
            let mapped = self
                .device
                .map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .unwrap();
            Shared {
                image,
                size,
                format,
                texel,
                buffer,
                mapped: mapped.cast(),
            }
        }
    }

    unsafe fn layout(&self, shared: &Shared, from: vk::ImageLayout, to: vk::ImageLayout) {
        let all = vk::PipelineStageFlags::ALL_COMMANDS;
        let any = vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE;
        unsafe {
            self.device.cmd_pipeline_barrier(
                self.commands,
                all,
                all,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .image(shared.image)
                    .old_layout(from)
                    .new_layout(to)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .src_access_mask(any)
                    .dst_access_mask(any)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    })],
            );
        }
    }
}

fn whole(shared: &Shared) -> [vk::BufferImageCopy; 1] {
    [vk::BufferImageCopy {
        image_subresource: vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        image_extent: vk::Extent3D {
            width: shared.size[0],
            height: shared.size[1],
            depth: 1,
        },
        ..Default::default()
    }]
}

/// Stripes that pass behind a bar that stands still, some of them far brighter than white.
fn scene(frame: u32, x: f32, y: f32) -> (f32, f32, f32) {
    if (x - 50.0 + 0.4 * y).abs() < 4.0 {
        return (0.6, 0.05, 0.0);
    }
    let along = x - 1.3 * frame as f32;
    let bright = (along * 0.7 + y * 0.31).sin() * 0.4 + 0.45;
    let lamp = along.rem_euclid(23.0) < 0.8;
    (if lamp { 30.0 } else { bright }, 0.01, 1.3)
}

#[test]
#[ignore = "needs a Vulkan device"]
fn vulkan_draws_what_direct3d_draws() {
    let _turn = TURN.lock();
    let vulkan = unsafe { Vulkan::new() };
    for (scale, wide) in [(1.0, 0), (1.5, 1), (2.0, 0), (3.0, 0)] {
        let far = unsafe { compare(&vulkan, scale, wide) };
        println!("scale {scale}, wide {wide}: at most {far:.5} of the display's range apart");
        assert!(far < 0.01, "scale {scale}: {far}");
    }
}

unsafe fn compare(vulkan: &Vulkan, scale: f32, wide: u32) -> f32 {
    let mut chosen = options(0);
    chosen.wide_color = wide;
    let mut bench = Bench::new(scale, false);
    bench.method.stuaa = Some(chosen);
    let (render, output) = (bench.shape.render, bench.shape.output);
    let d = &vulkan.device;
    unsafe {
        let color = vulkan.shared(render, vk::Format::R16G16B16A16_SFLOAT, 8);
        let depth = vulkan.shared(render, vk::Format::R32_SFLOAT, 4);
        let motion = vulkan.shared(render, vk::Format::R16G16_SFLOAT, 4);
        let shown = vulkan.shared(output, vk::Format::R16G16B16A16_SFLOAT, 8);
        let setup = rsf_srvk_setup {
            struct_size: size_of::<rsf_srvk_setup>() as u32,
            abi_version: RSF_SRVK_ABI_VERSION,
            instance: vulkan.instance.handle().as_raw() as *mut c_void,
            physical_device: vulkan.physical.as_raw() as *mut c_void,
            device: d.handle().as_raw() as *mut c_void,
            instance_proc: Some(instance_proc),
            device_proc: Some(device_proc),
            backend: RSF_SR_STUAA,
            quality: 0,
            output_width: output[0],
            output_height: output[1],
            depth_inverted: 1,
            ..Default::default()
        };
        let mut owner = std::ptr::null_mut();
        assert_eq!(rsf_srvk_create(&setup, &mut owner), 0);
        let mut apart = 0f32;
        for number in 0..24 {
            let jitter = bench.jitter(number);
            let [colors, depths, motions] = bench.inputs_of(jitter, |x, y| scene(number, x, y));
            for (shared, bytes) in [(&color, &colors), (&depth, &depths), (&motion, &motions)] {
                assert_eq!(bytes.len(), (render[0] * render[1]) as usize * shared.texel);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), shared.mapped, bytes.len());
            }
            let direct = bench.record([&colors, &depths, &motions], jitter);

            d.begin_command_buffer(vulkan.commands, &vk::CommandBufferBeginInfo::default())
                .unwrap();
            let (undefined, target, read, source) = (
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            );
            for shared in [&color, &depth, &motion] {
                vulkan.layout(shared, undefined, target);
                d.cmd_copy_buffer_to_image(
                    vulkan.commands,
                    shared.buffer,
                    shared.image,
                    target,
                    &whole(shared),
                );
                vulkan.layout(shared, target, read);
            }
            vulkan.layout(&shown, undefined, target);
            let camera = camera(Scenario::Still, 1, &bench.shape, [jitter; 2]);
            let record = rsf_frame_record {
                struct_size: size_of::<rsf_frame_record>() as u32,
                abi_version: RSF_GAME_FRAME_ABI_VERSION,
                frame_id: u64::from(number) + 1,
                session_id: 1,
                camera,
                render_width: render[0],
                render_height: render[1],
                output_width: output[0],
                output_height: output[1],
                frame_time_ms: 16.0,
                ..Default::default()
            };
            let lent = |shared: &Shared, layout: vk::ImageLayout| rsf_srvk_image {
                device: setup.device,
                image: shared.image.as_raw(),
                format: shared.format.as_raw() as u32,
                width: shared.size[0],
                height: shared.size[1],
                layout: layout.as_raw() as u32,
                copy_source: 1,
            };
            let frame = rsf_srvk_frame {
                struct_size: size_of::<rsf_srvk_frame>() as u32,
                abi_version: RSF_SRVK_ABI_VERSION,
                record: &record,
                color: lent(&color, read),
                depth: lent(&depth, read),
                motion: lent(&motion, read),
                output: lent(&shown, target),
                motion_scale_x: -(render[0] as f32),
                motion_scale_y: -(render[1] as f32),
                pre_exposure: 1.0,
                ..Default::default()
            };
            let commands = vulkan.commands.as_raw() as *mut c_void;
            assert_eq!(rsf_srvk_evaluate(owner, commands, &frame), 0);
            vulkan.layout(&shown, target, source);
            d.cmd_copy_image_to_buffer(
                vulkan.commands,
                shown.image,
                source,
                shown.buffer,
                &whole(&shown),
            );
            d.end_command_buffer(vulkan.commands).unwrap();
            let lists = [vulkan.commands];
            d.queue_submit(
                vulkan.queue,
                &[vk::SubmitInfo::default().command_buffers(&lists)],
                vk::Fence::null(),
            )
            .unwrap();
            d.queue_wait_idle(vulkan.queue).unwrap();
            d.reset_command_buffer(vulkan.commands, vk::CommandBufferResetFlags::empty())
                .unwrap();
            rsf_srvk_retire_commands(owner, commands);
            let display = |v: f32| (v / (1.0 + v)).powf(1.0 / 2.2);
            for (index, direct) in direct.iter().enumerate() {
                let own = half(shown.mapped.add(index * 8).cast::<u16>().read());
                assert!(own.is_finite());
                apart = apart.max((display(own) - display(*direct)).abs());
            }
        }
        assert_eq!(rsf_srvk_destroy(owner), 0);
        // The images and buffers go with the process.
        apart
    }
}
