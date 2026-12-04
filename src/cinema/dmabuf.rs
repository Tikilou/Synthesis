// SPDX-License-Identifier: AGPL-3.0-only
//! Exportable, immutable Vulkan presentation images. The exported fd owns
//! a reference to the memory payload; the producer never reuses that image.
//! No host mapping, readback, or CPU pixel conversion occurs on this path.
use ash::vk;
use std::os::fd::{FromRawFd, OwnedFd};

pub const FOURCC: u32 = u32::from_le_bytes(*b"AB24");
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::STORAGE.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
);
const HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
pub const EXTENSIONS: [&std::ffi::CStr; 4] = [
    ash::khr::image_format_list::NAME,
    ash::khr::external_memory_fd::NAME,
    ash::ext::external_memory_dma_buf::NAME,
    ash::ext::image_drm_format_modifier::NAME,
];
pub fn extensions_supported(instance: &ash::Instance, physical: vk::PhysicalDevice) -> bool {
    // SAFETY: physical is obtained from instance, properties are immutable.
    unsafe {
        instance
            .enumerate_device_extension_properties(physical)
            .is_ok_and(|p| {
                EXTENSIONS
                    .into_iter()
                    .chain([ash::ext::queue_family_foreign::NAME])
                    .all(|name| {
                        p.iter()
                            .any(|e| std::ffi::CStr::from_ptr(e.extension_name.as_ptr()) == name)
                    })
            })
    }
}
pub fn format_supported(instance: &ash::Instance, physical: vk::PhysicalDevice) -> bool {
    // Require an exportable, single-plane linear DRM-modifier storage image.
    // No assumption is made from the existence of an extension alone.
    unsafe {
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        instance.get_physical_device_format_properties2(
            physical,
            FORMAT,
            &mut vk::FormatProperties2::default().push_next(&mut list),
        );
        let mut props = vec![
            vk::DrmFormatModifierPropertiesEXT::default();
            list.drm_format_modifier_count as usize
        ];
        list = list.drm_format_modifier_properties(&mut props);
        instance.get_physical_device_format_properties2(
            physical,
            FORMAT,
            &mut vk::FormatProperties2::default().push_next(&mut list),
        );
        if !props.iter().any(|p| {
            p.drm_format_modifier == 0
                && p.drm_format_modifier_plane_count == 1
                && p.drm_format_modifier_tiling_features.contains(
                    vk::FormatFeatureFlags::STORAGE_IMAGE
                        | vk::FormatFeatureFlags::SAMPLED_IMAGE
                        | vk::FormatFeatureFlags::TRANSFER_SRC,
                )
        }) {
            return false;
        }
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(HANDLE);
        let mut modifier = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(0)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let query = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(FORMAT)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(USAGE)
            .push_next(&mut external)
            .push_next(&mut modifier);
        let mut result = vk::ExternalImageFormatProperties::default();
        let mut out = vk::ImageFormatProperties2::default().push_next(&mut result);
        instance
            .get_physical_device_image_format_properties2(physical, &query, &mut out)
            .is_ok()
            && result
                .external_memory_properties
                .external_memory_features
                .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
    }
}
#[derive(Debug)]
pub struct Frame {
    pub fd: OwnedFd,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
}
pub struct Image {
    device: ash::Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    width: u32,
    height: u32,
    family: u32,
}
fn error(e: impl std::fmt::Debug) -> String {
    format!("DMA-BUF Vulkan : {e:?}")
}
impl Image {
    pub fn new(
        device: &ash::Device,
        mem: &vk::PhysicalDeviceMemoryProperties,
        family: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let mut owned = Self {
            device: device.clone(),
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            width,
            height,
            family,
        };
        // SAFETY: live device with negotiated external memory extensions.
        // The dedicated allocation ensures an unambiguous exported payload.
        unsafe {
            let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(HANDLE);
            let mut modifier =
                vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&[0]);
            owned.image = device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(FORMAT)
                        .extent(vk::Extent3D {
                            width,
                            height,
                            depth: 1,
                        })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                        .usage(USAGE)
                        .sharing_mode(vk::SharingMode::EXCLUSIVE)
                        .initial_layout(vk::ImageLayout::UNDEFINED)
                        .push_next(&mut external)
                        .push_next(&mut modifier),
                    None,
                )
                .map_err(error)?;
            let req = device.get_image_memory_requirements(owned.image);
            let index = (0..mem.memory_type_count)
                .filter(|&i| req.memory_type_bits & (1 << i) != 0)
                .min_by_key(|&i| {
                    u8::from(
                        !mem.memory_types[i as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL),
                    )
                })
                .ok_or_else(|| "DMA-BUF : aucune mémoire compatible".to_owned())?;
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(HANDLE);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(owned.image);
            owned.memory = device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index)
                        .push_next(&mut export)
                        .push_next(&mut dedicated),
                    None,
                )
                .map_err(error)?;
            device
                .bind_image_memory(owned.image, owned.memory, 0)
                .map_err(error)?;
            owned.view = device
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(owned.image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(FORMAT)
                        .subresource_range(range()),
                    None,
                )
                .map_err(error)?;
        }
        Ok(owned)
    }
    /// Independent Vulkan consumer, used only to test pixel integrity
    /// after the producer has destroyed its VkDevice. The live consumer is GDK.
    #[cfg(test)]
    pub fn import_for_test(
        instance: &ash::Instance,
        device: &ash::Device,
        mem: &vk::PhysicalDeviceMemoryProperties,
        family: u32,
        frame: &Frame,
    ) -> Result<Self, String> {
        use std::os::fd::{AsRawFd, IntoRawFd};
        let mut owned = Self {
            device: device.clone(),
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
            width: frame.width,
            height: frame.height,
            family,
        };
        let fd = frame.fd.try_clone().map_err(error)?;
        // SAFETY: immutable producer payload has completed its release
        // fence. Duplicated fd remains owned by Rust until import succeeds.
        unsafe {
            let layout = [vk::SubresourceLayout {
                offset: u64::from(frame.offset),
                row_pitch: u64::from(frame.stride),
                size: 0,
                array_pitch: 0,
                depth_pitch: 0,
            }];
            let mut modifier = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
                .drm_format_modifier(0)
                .plane_layouts(&layout);
            let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(HANDLE);
            owned.image = device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(FORMAT)
                        .extent(vk::Extent3D {
                            width: frame.width,
                            height: frame.height,
                            depth: 1,
                        })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                        .usage(USAGE)
                        .sharing_mode(vk::SharingMode::EXCLUSIVE)
                        .initial_layout(vk::ImageLayout::UNDEFINED)
                        .push_next(&mut external)
                        .push_next(&mut modifier),
                    None,
                )
                .map_err(error)?;
            let req = device.get_image_memory_requirements(owned.image);
            let mut properties = vk::MemoryFdPropertiesKHR::default();
            ash::khr::external_memory_fd::Device::new(instance, device)
                .get_memory_fd_properties(HANDLE, fd.as_raw_fd(), &mut properties)
                .map_err(error)?;
            let bits = properties.memory_type_bits & req.memory_type_bits;
            let index = (0..mem.memory_type_count)
                .find(|&i| bits & (1 << i) != 0)
                .ok_or("Aucune mémoire DMA-BUF importable")?;
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(HANDLE)
                .fd(fd.as_raw_fd());
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(owned.image);
            owned.memory = device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index)
                        .push_next(&mut import)
                        .push_next(&mut dedicated),
                    None,
                )
                .map_err(error)?;
            let _ = fd.into_raw_fd(); // Vulkan now owns the duplicate.
            device
                .bind_image_memory(owned.image, owned.memory, 0)
                .map_err(error)?;
        }
        Ok(owned)
    }
    #[cfg(test)]
    pub fn copy_for_test(&self, cmd: vk::CommandBuffer, destination: vk::Buffer) {
        let acquire = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::GENERAL)
            .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .dst_queue_family_index(self.family)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
            .image(self.image)
            .subresource_range(range());
        let region = vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            )
            .image_extent(vk::Extent3D {
                width: self.width,
                height: self.height,
                depth: 1,
            });
        let host = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::HOST_READ);
        // SAFETY: command records one foreign ownership acquire and a
        // bounded image read into a sufficiently large staging buffer.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[acquire],
            );
            self.device.cmd_copy_image_to_buffer(
                cmd,
                self.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                destination,
                &[region],
            );
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[host],
                &[],
                &[],
            );
        }
    }
    pub fn begin(&self, cmd: vk::CommandBuffer) {
        let b = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_access_mask(vk::AccessFlags::SHADER_WRITE)
            .image(self.image)
            .subresource_range(range());
        // SAFETY: this fresh image has no prior accesses; cmd is recording.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[b],
            );
        }
    }
    pub fn release(&self, cmd: vk::CommandBuffer) {
        let b = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::GENERAL)
            .new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(self.family)
            .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
            .src_access_mask(vk::AccessFlags::SHADER_WRITE)
            .image(self.image)
            .subresource_range(range());
        // SAFETY: ownership released once, after shader stores; no producer
        // accesses after this barrier. The caller waits for the fence.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[b],
            );
        }
    }
    pub fn export(&self, instance: &ash::Instance) -> Result<Frame, String> {
        // SAFETY: the image owns bound, exportable memory. Exporting a handle
        // does not expose it to a consumer until the release fence completes.
        // vkGetMemoryFdKHR transfers ownership of a NEW descriptor to us.
        unsafe {
            let modifier = ash::ext::image_drm_format_modifier::Device::new(instance, &self.device);
            let mut properties = vk::ImageDrmFormatModifierPropertiesEXT::default();
            modifier
                .get_image_drm_format_modifier_properties(self.image, &mut properties)
                .map_err(error)?;
            if properties.drm_format_modifier != 0 {
                return Err("DMA-BUF : modificateur inattendu".into());
            }
            let layout = self.device.get_image_subresource_layout(
                self.image,
                vk::ImageSubresource {
                    aspect_mask: vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
                    mip_level: 0,
                    array_layer: 0,
                },
            );
            let stride = u32::try_from(layout.row_pitch).map_err(error)?;
            let offset = u32::try_from(layout.offset).map_err(error)?;
            if stride < self.width * 4 {
                return Err("DMA-BUF : stride invalide".into());
            }
            let fd = ash::khr::external_memory_fd::Device::new(instance, &self.device)
                .get_memory_fd(
                    &vk::MemoryGetFdInfoKHR::default()
                        .memory(self.memory)
                        .handle_type(HANDLE),
                )
                .map_err(error)?;
            Ok(Frame {
                fd: OwnedFd::from_raw_fd(fd),
                width: self.width,
                height: self.height,
                stride,
                offset,
            })
        }
    }
}
fn range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: render worker keeps this object alive through submission
        // completion. Exported immutable payload remains referenced by fd.
        unsafe {
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}
