// SPDX-License-Identifier: MIT
//! Private transfer resources for one packed depth extraction. The SR owner
//! keeps these alive until every use of the recording has retired.
use super::Setup;
use crate::dx12_vulkan_platform::{device_local_mask, entry};
use crate::vulkan_fg_resources::MemoryChoice;
use ash::vk::{self, Handle};
use rsf_game_sys::backend_result::{
    INIT_FAILED, INVALID_ARGUMENT, MISSING_ENTRY_POINT, NOT_SUPPORTED,
};
use std::ptr;

pub(super) struct Storage {
    device: vk::Device,
    image: vk::Image,
    image_memory: vk::DeviceMemory,
    buffer: vk::Buffer,
    buffer_memory: vk::DeviceMemory,
    destroy_image: vk::PFN_vkDestroyImage,
    destroy_buffer: vk::PFN_vkDestroyBuffer,
    free: vk::PFN_vkFreeMemory,
}

fn transfer_bytes(width: u32, height: u32) -> Result<u64, i32> {
    (u64::from(width) * u64::from(height))
        .checked_mul(4)
        .filter(|&n| n != 0)
        .ok_or(INVALID_ARGUMENT)
}

fn allocate(
    device: vk::Device,
    allocate_memory: vk::PFN_vkAllocateMemory,
    required: vk::MemoryRequirements,
    local: u32,
) -> Result<vk::DeviceMemory, i32> {
    let index = MemoryChoice::DeviceLocal
        .select(required.memory_type_bits, local)
        .ok_or(NOT_SUPPORTED)?;
    let info = vk::MemoryAllocateInfo::default()
        .allocation_size(required.size)
        .memory_type_index(index);
    let mut memory = vk::DeviceMemory::null();
    let result = unsafe { allocate_memory(device, &info, ptr::null(), &mut memory) };
    if result != vk::Result::SUCCESS || memory.is_null() {
        return Err(INIT_FAILED);
    }
    Ok(memory)
}

impl Storage {
    /// # Safety
    /// The setup supplies the matching Vulkan resolvers and a device that stays
    /// live through destruction. Drop only after the last GPU use has completed.
    pub(super) unsafe fn new(setup: &Setup, width: u32, height: u32) -> Result<Self, i32> {
        let bytes = transfer_bytes(width, height)?;
        // Resolve even the teardown functions before creating the first handle.
        let properties: vk::PFN_vkGetPhysicalDeviceMemoryProperties = unsafe {
            entry(
                setup.instance_proc,
                setup.instance,
                c"vkGetPhysicalDeviceMemoryProperties",
            )
        }
        .ok_or(MISSING_ENTRY_POINT)?;
        macro_rules! load {
            ($name:literal) => {
                unsafe { entry(setup.device_proc, setup.device, $name) }
                    .ok_or(MISSING_ENTRY_POINT)?
            };
        }
        let create_image: vk::PFN_vkCreateImage = load!(c"vkCreateImage");
        let create_buffer: vk::PFN_vkCreateBuffer = load!(c"vkCreateBuffer");
        let image_requirements: vk::PFN_vkGetImageMemoryRequirements =
            load!(c"vkGetImageMemoryRequirements");
        let buffer_requirements: vk::PFN_vkGetBufferMemoryRequirements =
            load!(c"vkGetBufferMemoryRequirements");
        let bind_image: vk::PFN_vkBindImageMemory = load!(c"vkBindImageMemory");
        let bind_buffer: vk::PFN_vkBindBufferMemory = load!(c"vkBindBufferMemory");
        let allocate_memory: vk::PFN_vkAllocateMemory = load!(c"vkAllocateMemory");
        let device = vk::Device::from_raw(setup.device as u64);
        let mut storage = Self {
            device,
            image: vk::Image::null(),
            image_memory: vk::DeviceMemory::null(),
            buffer: vk::Buffer::null(),
            buffer_memory: vk::DeviceMemory::null(),
            destroy_image: load!(c"vkDestroyImage"),
            destroy_buffer: load!(c"vkDestroyBuffer"),
            free: load!(c"vkFreeMemory"),
        };
        let physical = vk::PhysicalDevice::from_raw(setup.physical_device as u64);
        let mut memory = vk::PhysicalDeviceMemoryProperties::default();
        unsafe { properties(physical, &mut memory) };
        let local = device_local_mask(&memory);

        let image_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R32_SFLOAT)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(
                vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::SAMPLED,
            );
        // Only adopt successful outputs. A failed Vulkan call can leave its
        // output parameter undefined. Drop unwinds every previously owned handle.
        let mut image = vk::Image::null();
        let result = unsafe { create_image(device, &image_info, ptr::null(), &mut image) };
        if result != vk::Result::SUCCESS || image.is_null() {
            return Err(INIT_FAILED);
        }
        storage.image = image;
        let mut required = vk::MemoryRequirements::default();
        unsafe { image_requirements(device, image, &mut required) };
        storage.image_memory = allocate(device, allocate_memory, required, local)?;
        if unsafe { bind_image(device, image, storage.image_memory, 0) } != vk::Result::SUCCESS {
            return Err(INIT_FAILED);
        }

        let buffer_info = vk::BufferCreateInfo::default()
            .size(bytes)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST);
        let mut buffer = vk::Buffer::null();
        let result = unsafe { create_buffer(device, &buffer_info, ptr::null(), &mut buffer) };
        if result != vk::Result::SUCCESS || buffer.is_null() {
            return Err(INIT_FAILED);
        }
        storage.buffer = buffer;
        unsafe { buffer_requirements(device, buffer, &mut required) };
        storage.buffer_memory = allocate(device, allocate_memory, required, local)?;
        if unsafe { bind_buffer(device, buffer, storage.buffer_memory, 0) } != vk::Result::SUCCESS {
            return Err(INIT_FAILED);
        }
        Ok(storage)
    }

    pub(super) fn image(&self) -> u64 {
        self.image.as_raw()
    }

    pub(super) fn buffer(&self) -> u64 {
        self.buffer.as_raw()
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        unsafe {
            if !self.buffer.is_null() {
                (self.destroy_buffer)(self.device, self.buffer, ptr::null());
            }
            if !self.image.is_null() {
                (self.destroy_image)(self.device, self.image, ptr::null());
            }
            for memory in [self.buffer_memory, self.image_memory] {
                if !memory.is_null() {
                    (self.free)(self.device, memory, ptr::null());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn depth_plane_excludes_stencil_and_rejects_bad_extents() {
        assert_eq!(transfer_bytes(2560, 1440), Ok(14_745_600));
        assert_eq!(transfer_bytes(0, 100), Err(INVALID_ARGUMENT));
        assert_eq!(transfer_bytes(1, 0), Err(INVALID_ARGUMENT));
        assert_eq!(transfer_bytes(u32::MAX, u32::MAX), Err(INVALID_ARGUMENT));
    }

    #[test]
    fn no_resolver_means_no_allocation() {
        let setup: Setup = unsafe { std::mem::zeroed() };
        assert!(matches!(
            unsafe { Storage::new(&setup, 4, 4) },
            Err(MISSING_ENTRY_POINT)
        ));
    }

    thread_local! {
        static RELEASED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn destroy_buffer(
        _: vk::Device,
        buffer: vk::Buffer,
        _: *const vk::AllocationCallbacks<'_>,
    ) {
        RELEASED.with_borrow_mut(|calls| calls.push(buffer.as_raw()));
    }

    unsafe extern "system" fn destroy_image(
        _: vk::Device,
        image: vk::Image,
        _: *const vk::AllocationCallbacks<'_>,
    ) {
        RELEASED.with_borrow_mut(|calls| calls.push(image.as_raw()));
    }

    unsafe extern "system" fn free(
        _: vk::Device,
        memory: vk::DeviceMemory,
        _: *const vk::AllocationCallbacks<'_>,
    ) {
        RELEASED.with_borrow_mut(|calls| calls.push(memory.as_raw()));
    }

    #[test]
    fn release_allocation_prefixes_in_dependency_order() {
        for prefix in 0..=4 {
            let handle = |n| if n <= prefix { n } else { 0 };
            let storage = Storage {
                device: vk::Device::null(),
                image: vk::Image::from_raw(handle(1)),
                image_memory: vk::DeviceMemory::from_raw(handle(2)),
                buffer: vk::Buffer::from_raw(handle(3)),
                buffer_memory: vk::DeviceMemory::from_raw(handle(4)),
                destroy_image,
                destroy_buffer,
                free,
            };
            assert_eq!(storage.image(), handle(1));
            assert_eq!(storage.buffer(), handle(3));
            drop(storage);
            let calls = RELEASED.with(|log| log.take());
            let expected: Vec<_> = [3, 1, 4, 2].into_iter().filter(|&n| n <= prefix).collect();
            assert_eq!(calls, expected);
        }
    }
}
