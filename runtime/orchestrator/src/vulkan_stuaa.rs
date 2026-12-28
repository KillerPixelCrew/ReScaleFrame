// SPDX-License-Identifier: MIT
//! STUAA on Vulkan: the method and the shaders of `crate::stuaa`, compiled to SPIR-V by
//! tools/compile-stuaa-spirv.py. It uses core Vulkan 1.0 alone and no optional device feature, so
//! any engine's device serves it.
use crate::dx12_vulkan_platform::entry;
use crate::stuaa::{
    CONSTANT_BYTES, Constants, HAS_EXPOSURE, HAS_IGNORE, HAS_REACTIVE, HAS_TRANSPARENCY, Room,
    TURNS, Timeline,
};
use crate::sys::{rsf_srvk_frame as Frame, rsf_srvk_image as Image, rsf_srvk_setup as Setup};
use crate::vulkan_sharpening::{
    Host as Sharpen, rsf_sharpenvk_host_clear, rsf_sharpenvk_host_retire, rsf_sharpenvk_host_run,
};
use crate::vulkan_sr::History;
use ash::vk::{self, Handle as _};
use rsf_game_sys::backend_result::{INIT_FAILED, INVALID_ARGUMENT, MISSING_ENTRY_POINT};
use std::ffi::c_void;
use std::ptr;

type Handle = *mut c_void;

const READS: u32 = 10;
const WRITES: u32 = 4;
const UNIFORM: u32 = READS + WRITES;
const COLOR: vk::Format = vk::Format::R16G16B16A16_SFLOAT;

/// Passes by whether the kept colours are packed into 32 bits.
const LINK: [&[u8]; 2] = [
    include_bytes!("stuaa/spirv/link-wide.spv"),
    include_bytes!("stuaa/spirv/link.spv"),
];
const GATHER: [&[u8]; 2] = [
    include_bytes!("stuaa/spirv/gather-wide.spv"),
    include_bytes!("stuaa/spirv/gather.spv"),
];

fn refused(_: vk::Result) -> i32 {
    INIT_FAILED
}

/// An image of the owner's, always in GENERAL once it was used.
#[derive(Default)]
struct Own {
    image: vk::Image,
    memory: vk::DeviceMemory,
    /// The whole image, and each slice for writing.
    view: vk::ImageView,
    slices: Vec<vk::ImageView>,
}

struct Kept {
    colors: Own,
    facts: Own,
    gains: Own,
    fresh: bool,
}

pub(crate) struct Owner {
    device: ash::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    setup: Setup,
    render: [u32; 2],
    timeline: Timeline,
    history: History,
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    /// Link and gather, wide and packed.
    pipelines: [[vk::Pipeline; 2]; 2],
    pool: vk::DescriptorPool,
    sets: Vec<vk::DescriptorSet>,
    /// Views of the engine's images, by turn.
    views: [Vec<vk::ImageView>; TURNS],
    constants: vk::Buffer,
    constants_memory: vk::DeviceMemory,
    mapped: *mut u8,
    output: Own,
    output_fresh: bool,
    kept: Option<Kept>,
    retired: Vec<(u64, Kept)>,
    sharpen: Sharpen,
}

fn range(aspect: vk::ImageAspectFlags, slice: u32, slices: u32) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: aspect,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: slice,
        layer_count: slices,
    }
}

impl Owner {
    pub(crate) unsafe fn create(setup: &Setup) -> Result<Box<Self>, i32> {
        let output = [setup.output_width, setup.output_height];
        let properties: vk::PFN_vkGetPhysicalDeviceMemoryProperties = unsafe {
            entry(
                setup.instance_proc,
                setup.instance,
                c"vkGetPhysicalDeviceMemoryProperties",
            )
        }
        .ok_or(MISSING_ENTRY_POINT)?;
        let mut memory = vk::PhysicalDeviceMemoryProperties::default();
        unsafe {
            properties(
                vk::PhysicalDevice::from_raw(setup.physical_device as u64),
                &mut memory,
            );
        }
        // Entries the owner uses are core; what a device lacks beyond them stays null in ash.
        let device = unsafe {
            ash::Device::load_with(
                |name| {
                    entry::<vk::PFN_vkVoidFunction>(setup.device_proc, setup.device, name)
                        .flatten()
                        .map_or(ptr::null(), |function| function as *const c_void)
                },
                vk::Device::from_raw(setup.device as u64),
            )
        };
        let mut setup = *setup;
        setup.runtime_directory_utf8 = ptr::null();
        let mut owner = Box::new(Self {
            device,
            memory,
            setup,
            render: crate::fsr1::plan(output, setup.quality),
            timeline: Timeline::new(output, setup.depth_inverted != 0),
            history: History::default(),
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            pipelines: [[vk::Pipeline::null(); 2]; 2],
            pool: vk::DescriptorPool::null(),
            sets: Vec::new(),
            views: std::array::from_fn(|_| Vec::new()),
            constants: vk::Buffer::null(),
            constants_memory: vk::DeviceMemory::null(),
            mapped: ptr::null_mut(),
            output: Own::default(),
            output_fresh: true,
            kept: None,
            retired: Vec::new(),
            sharpen: Sharpen::default(),
        });
        // What was made before a refusal goes with the owner.
        unsafe { owner.initialize(output) }?;
        Ok(owner)
    }

    unsafe fn initialize(&mut self, output: [u32; 2]) -> Result<(), i32> {
        let binding = |index: u32, kind| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(index)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        };
        let bindings: Vec<_> = (0..=UNIFORM)
            .map(|index| match index {
                0..READS => binding(index, vk::DescriptorType::SAMPLED_IMAGE),
                READS..UNIFORM => binding(index, vk::DescriptorType::STORAGE_IMAGE),
                _ => binding(index, vk::DescriptorType::UNIFORM_BUFFER),
            })
            .collect();
        let d = self.device.clone();
        unsafe {
            self.set_layout = d
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                    None,
                )
                .map_err(refused)?;
            let layouts = [self.set_layout];
            self.layout = d
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts),
                    None,
                )
                .map_err(refused)?;
            for (pass, codes) in [LINK, GATHER].into_iter().enumerate() {
                for (packed, code) in codes.into_iter().enumerate() {
                    self.pipelines[pass][packed] = self.pipeline(code)?;
                }
            }
            let turns = TURNS as u32;
            let sizes = [
                (vk::DescriptorType::SAMPLED_IMAGE, READS),
                (vk::DescriptorType::STORAGE_IMAGE, WRITES),
                (vk::DescriptorType::UNIFORM_BUFFER, 1),
            ]
            .map(|(ty, count)| vk::DescriptorPoolSize {
                ty,
                descriptor_count: count * turns,
            });
            self.pool = d
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(turns)
                        .pool_sizes(&sizes),
                    None,
                )
                .map_err(refused)?;
            let layouts = [self.set_layout; TURNS];
            self.sets = d
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(self.pool)
                        .set_layouts(&layouts),
                )
                .map_err(refused)?;
            self.constants = d
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size((TURNS * CONSTANT_BYTES) as u64)
                        .usage(vk::BufferUsageFlags::UNIFORM_BUFFER),
                    None,
                )
                .map_err(refused)?;
            let wanted = d.get_buffer_memory_requirements(self.constants);
            self.constants_memory = self.allocate(
                wanted,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            d.bind_buffer_memory(self.constants, self.constants_memory, 0)
                .map_err(refused)?;
            self.mapped = d
                .map_memory(
                    self.constants_memory,
                    0,
                    vk::WHOLE_SIZE,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(refused)?
                .cast();
            // Sharpening samples it, and the engine's output is copied from it.
            let usage = vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            self.output = self.image(output, 1, COLOR, usage)?;
        }
        Ok(())
    }

    unsafe fn pipeline(&self, code: &[u8]) -> Result<vk::Pipeline, i32> {
        let words: Vec<u32> = code
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
            .collect();
        unsafe {
            let module = self
                .device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .map_err(refused)?;
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let made = self.device.create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(self.layout)],
                None,
            );
            self.device.destroy_shader_module(module, None);
            made.map(|pipelines| pipelines[0])
                .map_err(|(_, error)| refused(error))
        }
    }

    unsafe fn allocate(
        &self,
        wanted: vk::MemoryRequirements,
        flags: vk::MemoryPropertyFlags,
    ) -> Result<vk::DeviceMemory, i32> {
        let index = (0..self.memory.memory_type_count)
            .find(|&index| {
                wanted.memory_type_bits & (1 << index) != 0
                    && self.memory.memory_types[index as usize]
                        .property_flags
                        .contains(flags)
            })
            .ok_or(INIT_FAILED)?;
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(wanted.size)
            .memory_type_index(index);
        unsafe { self.device.allocate_memory(&info, None) }.map_err(refused)
    }

    unsafe fn view(
        &self,
        image: vk::Image,
        kind: vk::ImageViewType,
        format: vk::Format,
        range: vk::ImageSubresourceRange,
    ) -> Result<vk::ImageView, i32> {
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(kind)
            .format(format)
            .subresource_range(range);
        unsafe { self.device.create_image_view(&info, None) }.map_err(refused)
    }

    /// `slices` of 0 makes a plain image, more an array with a view of each slice.
    unsafe fn image(
        &self,
        [width, height]: [u32; 2],
        slices: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Own, i32> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(slices)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage);
        let mut own = Own::default();
        let array = slices > 1;
        let made = (|| unsafe {
            own.image = self.device.create_image(&info, None).map_err(refused)?;
            let wanted = self.device.get_image_memory_requirements(own.image);
            own.memory = self.allocate(wanted, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
            self.device
                .bind_image_memory(own.image, own.memory, 0)
                .map_err(refused)?;
            let kind = if array {
                vk::ImageViewType::TYPE_2D_ARRAY
            } else {
                vk::ImageViewType::TYPE_2D
            };
            let color = vk::ImageAspectFlags::COLOR;
            own.view = self.view(own.image, kind, format, range(color, 0, slices))?;
            for slice in 0..if array { slices } else { 0 } {
                let one = self.view(own.image, kind, format, range(color, slice, 1))?;
                own.slices.push(one);
            }
            Ok(())
        })();
        match made {
            Ok(()) => Ok(own),
            Err(error) => {
                unsafe { self.release(own) };
                Err(error)
            }
        }
    }

    unsafe fn release(&self, own: Own) {
        unsafe {
            for view in own.slices.into_iter().chain([own.view]) {
                self.device.destroy_image_view(view, None);
            }
            self.device.destroy_image(own.image, None);
            self.device.free_memory(own.memory, None);
        }
    }

    unsafe fn release_kept(&self, kept: Kept) {
        for own in [kept.colors, kept.facts, kept.gains] {
            unsafe { self.release(own) };
        }
    }

    unsafe fn make_room(&mut self, room: Room) -> Result<(), i32> {
        let usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED;
        let format = if room.wide {
            COLOR
        } else {
            vk::Format::R32_UINT
        };
        let made = unsafe {
            let colors = self.image(room.size, room.slices, format, usage)?;
            let facts =
                match self.image(room.size, room.slices, vk::Format::R16G16B16A16_UINT, usage) {
                    Ok(facts) => facts,
                    Err(error) => {
                        self.release(colors);
                        return Err(error);
                    }
                };
            match self.image([TURNS as u32, 2], 1, vk::Format::R32_SFLOAT, usage) {
                Ok(gains) => Kept {
                    colors,
                    facts,
                    gains,
                    fresh: true,
                },
                Err(error) => {
                    self.release(colors);
                    self.release(facts);
                    return Err(error);
                }
            }
        };
        if let Some(old) = self.kept.replace(made) {
            self.retired
                .push((self.timeline.turn() + TURNS as u64, old));
        }
        Ok(())
    }

    pub(crate) fn plan(&self) -> [u32; 2] {
        self.render
    }

    pub(crate) unsafe fn evaluate(&mut self, commands: Handle, frame: &Frame) -> i32 {
        match unsafe { self.record(commands, frame) } {
            Ok(()) => 0,
            Err(error) => {
                self.history = History::default();
                error
            }
        }
    }

    unsafe fn record(&mut self, commands: Handle, frame: &Frame) -> Result<(), i32> {
        let record = unsafe { &*frame.record };
        let camera = &record.camera;
        let render = [record.render_width, record.render_height];
        if render.contains(&1) {
            return Err(INVALID_ARGUMENT);
        }
        let turn = self.timeline.turn();
        let (over, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.retired)
            .into_iter()
            .partition(|(until, _)| *until <= turn);
        self.retired = kept;
        for (_, old) in over {
            unsafe { self.release_kept(old) };
        }
        if let Some(room) = self.timeline.admit(render)
            && let Err(error) = unsafe { self.make_room(room) }
        {
            self.timeline.forget();
            return Err(error);
        }
        let mut flags = 0;
        for (image, flag) in [
            (&frame.exposure, HAS_EXPOSURE),
            (&frame.reactive, HAS_REACTIVE),
            (&frame.composition, HAS_TRANSPARENCY),
            (&frame.bias_current_color, HAS_IGNORE),
        ] {
            flags |= if image.image != 0 { flag } else { 0 };
        }
        let constants = self.timeline.next(
            self.history.needs_reset(record),
            camera.jitter_pixels,
            render,
            [frame.motion_scale_x, frame.motion_scale_y],
            frame.pre_exposure,
            [camera.near_plane, camera.far_plane],
            flags,
        );
        let packed = usize::from(!self.timeline.wide());
        let index = (turn % TURNS as u64) as usize;
        let set = self.sets[index];
        unsafe {
            for view in std::mem::take(&mut self.views[index]) {
                self.device.destroy_image_view(view, None);
            }
            ptr::copy_nonoverlapping(
                (&raw const constants).cast::<u8>(),
                self.mapped.add(index * CONSTANT_BYTES),
                size_of::<Constants>(),
            );
            self.describe(index, frame, constants.newest)?;
        }
        let kept = self.kept.as_mut().ok_or(INIT_FAILED)?;
        let commands_vk = vk::CommandBuffer::from_raw(commands as u64);
        let d = &self.device;
        let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
        let written = vk::AccessFlags::SHADER_WRITE;
        let used = vk::AccessFlags::SHADER_READ | written;
        let general = vk::ImageLayout::GENERAL;
        let mut first = Vec::new();
        let color = vk::ImageAspectFlags::COLOR;
        let begin = |image, slices| {
            vk::ImageMemoryBarrier::default()
                .image(image)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(general)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_access_mask(used)
                .subresource_range(range(color, 0, slices))
        };
        if std::mem::take(&mut kept.fresh) {
            first.push(begin(kept.colors.image, constants.slices));
            first.push(begin(kept.facts.image, constants.slices));
            first.push(begin(kept.gains.image, 1));
        }
        if std::mem::take(&mut self.output_fresh) {
            first.push(begin(self.output.image, 1));
        }
        let between = [vk::MemoryBarrier::default()
            .src_access_mask(written | vk::AccessFlags::TRANSFER_READ)
            .dst_access_mask(used)];
        let groups = |[width, height]: [u32; 2]| [width.div_ceil(8), height.div_ceil(8)];
        let output = [record.output_width, record.output_height];
        unsafe {
            d.cmd_pipeline_barrier(
                commands_vk,
                compute | vk::PipelineStageFlags::TRANSFER,
                compute,
                vk::DependencyFlags::empty(),
                &between,
                &[],
                &first,
            );
            d.cmd_bind_descriptor_sets(
                commands_vk,
                vk::PipelineBindPoint::COMPUTE,
                self.layout,
                0,
                &[set],
                &[],
            );
            for (pass, [x, y]) in [groups(render), groups(output)].into_iter().enumerate() {
                d.cmd_bind_pipeline(
                    commands_vk,
                    vk::PipelineBindPoint::COMPUTE,
                    self.pipelines[pass][packed],
                );
                d.cmd_dispatch(commands_vk, x, y, 1);
                d.cmd_pipeline_barrier(
                    commands_vk,
                    compute,
                    compute | vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(written)
                        .dst_access_mask(used | vk::AccessFlags::TRANSFER_READ)],
                    &[],
                    &[],
                );
            }
            let own = self.output.image;
            rsf_sharpenvk_host_run(
                &mut self.sharpen,
                &self.setup,
                commands,
                frame,
                own.as_raw(),
            );
            let layer = vk::ImageSubresourceLayers {
                aspect_mask: color,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            };
            self.device.cmd_pipeline_barrier(
                commands_vk,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)],
                &[],
                &[],
            );
            self.device.cmd_copy_image(
                commands_vk,
                own,
                general,
                vk::Image::from_raw(frame.output.image),
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::ImageCopy {
                    src_subresource: layer,
                    dst_subresource: layer,
                    extent: vk::Extent3D {
                        width: output[0],
                        height: output[1],
                        depth: 1,
                    },
                    ..Default::default()
                }],
            );
        }
        self.history.commit(record);
        Ok(())
    }

    unsafe fn describe(&mut self, index: usize, frame: &Frame, newest: u32) -> Result<(), i32> {
        let kept = self.kept.as_ref().ok_or(INIT_FAILED)?;
        let mut reads = Vec::with_capacity(READS as usize);
        // An absent input is not read (its flag is clear), but its place has to hold something.
        let absent = (kept.gains.view, vk::ImageLayout::GENERAL);
        let inputs: [&Image; 7] = [
            &frame.color,
            &frame.depth,
            &frame.motion,
            &frame.exposure,
            &frame.reactive,
            &frame.composition,
            &frame.bias_current_color,
        ];
        let mut views = Vec::new();
        let mut failed = None;
        for input in inputs {
            if input.image == 0 {
                reads.push(absent);
                continue;
            }
            let format = vk::Format::from_raw(input.format as i32);
            let aspect = if format == vk::Format::D32_SFLOAT {
                vk::ImageAspectFlags::DEPTH
            } else {
                vk::ImageAspectFlags::COLOR
            };
            let image = vk::Image::from_raw(input.image);
            let kind = vk::ImageViewType::TYPE_2D;
            match unsafe { self.view(image, kind, format, range(aspect, 0, 1)) } {
                Ok(view) => {
                    views.push(view);
                    reads.push((view, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL));
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
        }
        let general = |view| (view, vk::ImageLayout::GENERAL);
        reads.extend([&kept.colors, &kept.facts, &kept.gains].map(|own| general(own.view)));
        let writes = [
            kept.colors.slices[newest as usize],
            kept.facts.slices[newest as usize],
            self.output.view,
            kept.gains.view,
        ]
        .map(general);
        // Destroyed at this turn's next use, also where the frame was refused.
        self.views[index] = views;
        if let Some(error) = failed {
            return Err(error);
        }
        let images: Vec<_> = reads
            .into_iter()
            .chain(writes)
            .map(|(view, layout)| {
                [vk::DescriptorImageInfo {
                    sampler: vk::Sampler::null(),
                    image_view: view,
                    image_layout: layout,
                }]
            })
            .collect();
        let buffer = [vk::DescriptorBufferInfo {
            buffer: self.constants,
            offset: (index * CONSTANT_BYTES) as u64,
            range: size_of::<Constants>() as u64,
        }];
        let set = self.sets[index];
        let mut updates: Vec<_> = images
            .iter()
            .enumerate()
            .map(|(binding, image)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding as u32)
                    .descriptor_type(if binding < READS as usize {
                        vk::DescriptorType::SAMPLED_IMAGE
                    } else {
                        vk::DescriptorType::STORAGE_IMAGE
                    })
                    .image_info(image)
            })
            .collect();
        updates.push(
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(UNIFORM)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(&buffer),
        );
        unsafe { self.device.update_descriptor_sets(&updates, &[]) };
        Ok(())
    }

    pub(crate) fn retire_commands(&mut self, commands: Handle) {
        unsafe { rsf_sharpenvk_host_retire(&mut self.sharpen, commands) };
    }

    /// The caller has drained all work that uses this owner.
    pub(crate) fn destroy(&mut self) -> i32 {
        unsafe { rsf_sharpenvk_host_clear(&mut self.sharpen) };
        0
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            for views in std::mem::take(&mut self.views) {
                for view in views {
                    self.device.destroy_image_view(view, None);
                }
            }
            let kept: Vec<_> = self
                .kept
                .take()
                .into_iter()
                .chain(self.retired.drain(..).map(|(_, kept)| kept))
                .collect();
            for kept in kept {
                self.release_kept(kept);
            }
            let output = std::mem::take(&mut self.output);
            self.release(output);
            let d = &self.device;
            for pipeline in self.pipelines.as_flattened() {
                d.destroy_pipeline(*pipeline, None);
            }
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_buffer(self.constants, None);
            d.free_memory(self.constants_memory, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stuaa::{options, set_option};

    /// How many frames are kept is one setting for the process (`rsf_stuaa_set_options`), and the
    /// Vulkan owner makes its room by it like the Direct3D 12 one: no field of a setup says it.
    #[test]
    fn the_kept_frames_follow_the_setting_of_every_graphics_interface() {
        let before = options().frames;
        let mut timeline = Timeline::new([1920, 1080], true);
        let mut slices = |frames| {
            assert_eq!(set_option(0, frames), 0);
            timeline.admit([960, 544]).map(|room| room.slices)
        };
        let made = [5, 5, 12, 0].map(&mut slices);
        assert_eq!(set_option(0, before), 0);
        assert_eq!(made, [Some(5), None, Some(12), Some(16)]);
    }

    /// The SPIR-V is what the shaders beside it compile to (tools/compile-stuaa-spirv.py).
    #[test]
    fn the_spirv_is_of_these_sources() {
        let sources = [
            include_str!("stuaa/common.hlsl"),
            include_str!("stuaa/link.hlsl"),
            include_str!("stuaa/gather.hlsl"),
        ];
        let hash = sources
            .iter()
            .flat_map(|source| source.bytes())
            .filter(|byte| *byte != b'\r')
            .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            });
        assert_eq!(
            format!("{hash:016x}"),
            include_str!("stuaa/spirv/sources.txt").trim(),
            "run tools/compile-stuaa-spirv.py"
        );
    }
}
