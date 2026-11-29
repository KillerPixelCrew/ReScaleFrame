// SPDX-License-Identifier: MIT
//! The Vulkan frame capture: the readable swapchain request, the Runtime's frame dump owner and
//! the capture stages of the engine's final image. The host reaches it only in a build with
//! the Vulkan SR providers (`SR_BUILT`), which is every build with the Vulkan frame dump: both need
//! the Vulkan headers.
use super::*;
use crate::frame_capture_vk::{
    Owner as StageCapture, rsf_core_capture_vk_create, rsf_core_capture_vk_destroy,
};
use ash::vk::Handle as _;
use rsf_game_sys::{RSF_FRAME_FLAG_NO_FG, RSF_FRAME_FLAG_NO_SR};

const TRANSFER_SRC: vk::ImageUsageFlags = vk::ImageUsageFlags::TRANSFER_SRC;
const SWAPCHAIN_IMAGES: usize = 16;

#[derive(Default)]
pub(super) struct Capture {
    owner: *mut rsf_input_dump_vk,
    // Retained until stop confirms no recordings still borrow this owner.
    stages: *mut StageCapture,
    setup: rsf_input_dump_vk_setup,
    format: u32,
    width: u32,
    height: u32,
    usage: vk::ImageUsageFlags,
    chain: vk::SwapchainKHR,
    record: Option<rsf_frame_record>,
}

pub(super) fn readable_create(
    setup: &rsf_fgvk_setup,
) -> Option<vk::SwapchainCreateInfoKHR<'static>> {
    let info = setup
        .create_info
        .cast::<vk::SwapchainCreateInfoKHR<'static>>();
    if info.is_null() {
        return None;
    }
    let mut info = unsafe { info.read() };
    let graphics = &setup.graphics;
    if let Some(instance_proc) = graphics.instance_proc {
        let get = unsafe {
            std::mem::transmute::<
                Option<VkFunction>,
                Option<vk::PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR>,
            >(instance_proc(
                graphics.instance,
                c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR".as_ptr(),
            ))
        };
        let mut caps = vk::SurfaceCapabilitiesKHR::default();
        if get.is_some_and(|get| unsafe {
            get(handle(graphics.physical_device), info.surface, &mut caps)
        } == vk::Result::SUCCESS)
            && caps.supported_usage_flags.contains(TRANSFER_SRC)
        {
            info.image_usage |= TRANSFER_SRC;
        }
    }
    Some(info)
}

impl Capture {
    pub(super) fn user(&self) -> Handle {
        self.setup.user
    }

    pub(super) fn setup(&mut self, setup: &rsf_fgvk_setup) {
        if !self.owner.is_null() && self.setup.user != setup.queue_user {
            return;
        }
        let Some(info) = (unsafe {
            setup
                .create_info
                .cast::<vk::SwapchainCreateInfoKHR<'static>>()
                .as_ref()
        }) else {
            return;
        };
        self.setup = rsf_input_dump_vk_setup {
            struct_size: size_of::<rsf_input_dump_vk_setup>() as u32,
            abi_version: 1,
            graphics: rsf_srvk_setup {
                runtime_directory_utf8: ptr::null(),
                ..setup.graphics
            },
            queue: setup.queues[0],
            queue_family: setup.queue_family,
            submit: setup.graphics_submit,
            user: setup.queue_user,
        };
        if self.owner.is_null() {
            let _ = unsafe { rsf_input_dump_vk_create(&self.setup, &mut self.owner) };
        }
        self.format = info.image_format.as_raw() as u32;
        self.width = info.image_extent.width;
        self.height = info.image_extent.height;
        self.usage = info.image_usage;
        if let Some(proc) = setup.graphics.instance_proc {
            let properties = unsafe {
                std::mem::transmute::<
                    Option<VkFunction>,
                    Option<vk::PFN_vkGetPhysicalDeviceMemoryProperties>,
                >(proc(
                    setup.graphics.instance,
                    c"vkGetPhysicalDeviceMemoryProperties".as_ptr(),
                ))
            };
            if let Some(properties) = properties {
                let mut memory = vk::PhysicalDeviceMemoryProperties::default();
                unsafe { properties(handle(setup.graphics.physical_device), &mut memory) };
                if self.stages.is_null() {
                    self.stages = rsf_core_capture_vk_create(0);
                }
                if let Some(stages) = unsafe { self.stages.as_mut() } {
                    stages.initialize(setup.graphics.device, setup.graphics.device_proc, &memory);
                }
            }
        }
    }

    pub(super) fn release(&mut self, user: Handle) -> i32 {
        if self.owner.is_null() || self.setup.user != user {
            return backend_result::OK;
        }
        let joined = unsafe { rsf_input_dump_vk_drain(self.owner) };
        if joined != backend_result::OK && joined != RSF_INPUT_DUMP_VK_DEVICE_LOST {
            return joined;
        }
        let stopped = unsafe { rsf_input_dump_vk_destroy(self.owner) };
        if stopped != backend_result::OK {
            return stopped;
        }
        if let Some(stages) = unsafe { self.stages.as_ref() } {
            if joined == backend_result::OK {
                stages.flush_all();
            } else {
                stages.discard_all();
            }
        }
        self.owner = ptr::null_mut();
        self.chain = vk::SwapchainKHR::null();
        self.record = None;
        self.setup = rsf_input_dump_vk_setup::default();
        backend_result::OK
    }

    pub(super) fn stop(&mut self) {
        // Leave any still-borrowed recordings with their owner.
        if self.owner.is_null()
            && unsafe { self.stages.as_ref() }.is_none_or(|stages| stages.pending() == 0)
        {
            unsafe {
                rsf_core_capture_vk_destroy(std::mem::replace(&mut self.stages, ptr::null_mut()))
            };
        }
    }

    pub(super) fn retire(&self, commands: Handle) {
        if let Some(stages) = unsafe { self.stages.as_ref() } {
            stages.retire(commands as usize);
        }
    }

    pub(super) fn render(
        &mut self,
        commands: Handle,
        packet: &rsf_vkhost_packet,
        record: rsf_frame_record,
        backend: u32,
    ) {
        self.record = Some(record);
        if packet.pass.role == RSF_GAME_RENDER_SR {
            let _ = unsafe { rsf_input_dump_begin_record(&record, backend) };
        }
        // Poll previously captured snapshots even after the selected frame.
        let stages = unsafe { self.stages.as_ref() };
        if let Some(stages) = stages {
            stages.poll(record.frame_id);
        }
        if unsafe { rsf_input_dump_wants(&record) } == 0 {
            return;
        }
        unsafe { rsf_input_dump_pass_metadata(&packet.pass) };
        if packet.pass.role == RSF_GAME_RENDER_FINAL_SCENE
            && let Some(stages) = stages
        {
            stages.record(
                commands as usize,
                &image(packet, &packet.color, SHADER_READ),
                &record,
                c"hudless_color",
                record.flags,
                true,
                &mut 0,
                0,
            );
        }
    }

    pub(super) fn can_present(&self) -> bool {
        !self.owner.is_null()
    }

    /// Whether the snapshot of the presented image failed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn present(
        &mut self,
        owner: *mut rsf_fgvk,
        info: *const c_void,
        result: i32,
        begin: bool,
        session: u64,
        backend: u32,
        frame: u64,
    ) -> bool {
        let record = self
            .record
            .filter(|record| record.frame_id == frame)
            .unwrap_or_else(|| rsf_frame_record {
                struct_size: size_of::<rsf_frame_record>() as u32,
                abi_version: RSF_GAME_FRAME_ABI_VERSION,
                session_id: session,
                frame_id: frame,
                output_width: self.width,
                output_height: self.height,
                flags: RSF_FRAME_FLAG_NO_SR | RSF_FRAME_FLAG_NO_FG,
                ..Default::default()
            });
        if !begin {
            unsafe { rsf_input_dump_complete(&record, result) };
            return false;
        }
        let _ = unsafe { rsf_input_dump_begin_record(&record, backend) };
        if unsafe { rsf_input_dump_wants(&record) } == 0 {
            return false;
        }

        let info = unsafe { &*info.cast::<vk::PresentInfoKHR<'_>>() };
        if info.swapchain_count != 1
            || info.p_swapchains.is_null()
            || info.p_image_indices.is_null()
        {
            return false;
        }
        let chain = unsafe { *info.p_swapchains };
        if owner.is_null() && self.chain != vk::SwapchainKHR::null() && self.chain != chain {
            return false;
        }
        self.chain = chain;
        let index = unsafe { *info.p_image_indices } as usize;
        let Some((value, layout)) = self.present_image(owner, index) else {
            return false;
        };
        let image = rsf_srvk_image {
            device: self.setup.graphics.device,
            image: value,
            format: self.format,
            width: self.width,
            height: self.height,
            layout,
            copy_source: u32::from(self.usage.contains(TRANSFER_SRC)),
        };
        unsafe {
            rsf_input_dump_vk_snapshot(self.owner, &record, &image, c"final_color".as_ptr())
                != backend_result::OK
        }
    }

    fn present_image(&self, owner: *mut rsf_fgvk, index: usize) -> Option<(u64, u32)> {
        let mut count = 0;
        let mut layout = PRESENT_LAYOUT;
        let value = if !owner.is_null() {
            if unsafe { rsf_fgvk_images(owner, &mut count, ptr::null_mut()) } != backend_result::OK
                || count == 0
                || count as usize > SWAPCHAIN_IMAGES
            {
                return None;
            }
            let mut images = [0u64; SWAPCHAIN_IMAGES];
            if unsafe { rsf_fgvk_images(owner, &mut count, images.as_mut_ptr()) }
                != backend_result::OK
                || unsafe { rsf_fgvk_image_layout(owner, &mut layout) } != backend_result::OK
                || index >= count as usize
            {
                return None;
            }
            *images.get(index)?
        } else {
            let proc = self.setup.graphics.device_proc?;
            let device = self.setup.graphics.device;
            let get = unsafe {
                std::mem::transmute::<Option<VkFunction>, Option<vk::PFN_vkGetSwapchainImagesKHR>>(
                    proc(device, c"vkGetSwapchainImagesKHR".as_ptr()),
                )
            }?;
            if unsafe { get(handle(device), self.chain, &mut count, ptr::null_mut()) }
                != vk::Result::SUCCESS
                || count == 0
                || count as usize > SWAPCHAIN_IMAGES
            {
                return None;
            }
            let mut images = [vk::Image::null(); SWAPCHAIN_IMAGES];
            if unsafe { get(handle(device), self.chain, &mut count, images.as_mut_ptr()) }
                != vk::Result::SUCCESS
                || index >= count as usize
            {
                return None;
            }
            images.get(index)?.as_raw()
        };
        Some((value, layout))
    }
}
