// SPDX-License-Identifier: MIT
//! A D32_SFLOAT_S8_UINT depth-aspect buffer copy packs one f32 per pixel.
//! The second transfer writes those bits directly into a private R32_SFLOAT image.
use super::{Handle, Image, Setup};
use crate::dx12_vulkan_platform::entry;
use ash::vk::{self, Handle as _};
use rsf_game_sys::backend_result::MISSING_ENTRY_POINT;
use std::ptr;

struct Plan {
    before: [vk::ImageMemoryBarrier<'static>; 2],
    depth: vk::BufferImageCopy,
    between: vk::BufferMemoryBarrier<'static>,
    colour: vk::BufferImageCopy,
    after: [vk::ImageMemoryBarrier<'static>; 2],
}

fn plan(source: &Image, destination: u64, buffer: u64) -> Plan {
    use vk::{AccessFlags as Access, ImageAspectFlags as Aspect, ImageLayout as Layout};
    let image = |handle, aspects| {
        vk::ImageMemoryBarrier::default()
            .image(vk::Image::from_raw(handle))
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(aspects)
                    .level_count(1)
                    .layer_count(1),
            )
    };
    // Keep layouts coupled even on devices without separateDepthStencilLayouts.
    let src = image(source.image, Aspect::DEPTH | Aspect::STENCIL);
    let dst = image(destination, Aspect::COLOR);
    let region = |aspect| {
        vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(aspect)
                    .layer_count(1),
            )
            .image_extent(vk::Extent3D {
                width: source.width,
                height: source.height,
                depth: 1,
            })
    };
    Plan {
        before: [
            src.old_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
                .new_layout(Layout::TRANSFER_SRC_OPTIMAL)
                .src_access_mask(Access::MEMORY_READ | Access::MEMORY_WRITE)
                .dst_access_mask(Access::TRANSFER_READ),
            dst.old_layout(Layout::UNDEFINED)
                .new_layout(Layout::TRANSFER_DST_OPTIMAL)
                .dst_access_mask(Access::TRANSFER_WRITE),
        ],
        depth: region(Aspect::DEPTH),
        between: vk::BufferMemoryBarrier::default()
            .src_access_mask(Access::TRANSFER_WRITE)
            .dst_access_mask(Access::TRANSFER_READ)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(vk::Buffer::from_raw(buffer))
            .size(vk::WHOLE_SIZE),
        colour: region(Aspect::COLOR),
        after: [
            src.old_layout(Layout::TRANSFER_SRC_OPTIMAL)
                .new_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
                .src_access_mask(Access::TRANSFER_READ)
                .dst_access_mask(Access::SHADER_READ),
            dst.old_layout(Layout::TRANSFER_DST_OPTIMAL)
                .new_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
                .src_access_mask(Access::TRANSFER_WRITE)
                .dst_access_mask(Access::SHADER_READ),
        ],
    }
}

/// # Safety
/// The device owns the recording command buffer, the single-sample depth source
/// (both aspects shader-readable, transfer source), the fresh R32F destination
/// (sampled, transfer destination) and a private transfer buffer with four bytes
/// per pixel. The caller retains them through completion and records outside a pass.
pub(super) unsafe fn record(
    setup: &Setup,
    commands: Handle,
    source: &Image,
    destination: u64,
    buffer: u64,
) -> Result<(), i32> {
    let proc = setup.device_proc;
    let device = setup.device;
    // Resolve the complete command set before changing either image's layout.
    let barrier =
        unsafe { entry::<vk::PFN_vkCmdPipelineBarrier>(proc, device, c"vkCmdPipelineBarrier") }
            .ok_or(MISSING_ENTRY_POINT)?;
    let read =
        unsafe { entry::<vk::PFN_vkCmdCopyImageToBuffer>(proc, device, c"vkCmdCopyImageToBuffer") }
            .ok_or(MISSING_ENTRY_POINT)?;
    let write =
        unsafe { entry::<vk::PFN_vkCmdCopyBufferToImage>(proc, device, c"vkCmdCopyBufferToImage") }
            .ok_or(MISSING_ENTRY_POINT)?;
    let p = plan(source, destination, buffer);
    let cmd = vk::CommandBuffer::from_raw(commands as u64);
    let sync = |from,
                to,
                buffers: &[vk::BufferMemoryBarrier<'_>],
                images: &[vk::ImageMemoryBarrier<'_>]| unsafe {
        barrier(
            cmd,
            from,
            to,
            vk::DependencyFlags::empty(),
            0,
            ptr::null(),
            buffers.len() as u32,
            buffers.as_ptr(),
            images.len() as u32,
            images.as_ptr(),
        )
    };
    use vk::PipelineStageFlags as Stage;
    sync(Stage::ALL_COMMANDS, Stage::TRANSFER, &[], &p.before);
    unsafe {
        read(
            cmd,
            p.before[0].image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            p.between.buffer,
            1,
            &p.depth,
        )
    };
    sync(Stage::TRANSFER, Stage::TRANSFER, &[p.between], &[]);
    unsafe {
        write(
            cmd,
            p.between.buffer,
            p.before[1].image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            1,
            &p.colour,
        )
    };
    sync(Stage::TRANSFER, Stage::ALL_COMMANDS, &[], &p.after);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vk::{AccessFlags as Access, ImageAspectFlags as Aspect, ImageLayout as Layout};

    fn source() -> Image {
        Image {
            device: std::ptr::dangling_mut::<u8>().cast(),
            image: 11,
            width: 137,
            height: 73,
            format: vk::Format::D32_SFLOAT_S8_UINT.as_raw() as u32,
            layout: super::super::SHADER_READ,
            copy_source: 1,
        }
    }

    #[test]
    fn odd_extent_is_tightly_packed_and_never_copies_stencil() {
        let p = plan(&source(), 12, 13);
        assert!(p.depth.image_subresource.aspect_mask == Aspect::DEPTH);
        assert!(p.colour.image_subresource.aspect_mask == Aspect::COLOR);
        for region in [p.depth, p.colour] {
            assert_eq!(region.buffer_offset, 0);
            assert_eq!(region.buffer_row_length, 0);
            assert_eq!(region.buffer_image_height, 0);
            assert_eq!(region.image_subresource.mip_level, 0);
            assert_eq!(region.image_subresource.base_array_layer, 0);
            assert_eq!(region.image_subresource.layer_count, 1);
            let size = region.image_extent;
            assert_eq!([size.width, size.height, size.depth], [137, 73, 1]);
        }
        assert_eq!(p.between.buffer.as_raw(), 13);
        assert!(p.between.src_access_mask == Access::TRANSFER_WRITE);
        assert!(p.between.dst_access_mask == Access::TRANSFER_READ);
        assert_eq!(p.between.size, vk::WHOLE_SIZE);
    }

    #[test]
    fn layouts_cover_both_depth_aspects_and_publish_shader_reads() {
        let p = plan(&source(), 12, 13);
        assert!(p.before[0].old_layout == Layout::SHADER_READ_ONLY_OPTIMAL);
        assert!(p.before[1].old_layout == Layout::UNDEFINED);
        for (i, aspect, layout) in [
            (
                0,
                Aspect::DEPTH | Aspect::STENCIL,
                Layout::TRANSFER_SRC_OPTIMAL,
            ),
            (1, Aspect::COLOR, Layout::TRANSFER_DST_OPTIMAL),
        ] {
            for step in [p.before[i], p.after[i]] {
                assert_eq!(step.image.as_raw(), 11 + i as u64);
                assert!(step.subresource_range.aspect_mask == aspect);
                assert_eq!(step.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
                assert_eq!(step.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
            }
            assert!(p.before[i].new_layout == layout);
            assert!(p.after[i].old_layout == layout);
            assert!(p.before[i].dst_access_mask == p.after[i].src_access_mask);
            assert!(p.after[i].new_layout == Layout::SHADER_READ_ONLY_OPTIMAL);
            assert!(p.after[i].dst_access_mask == Access::SHADER_READ);
        }
    }
}
