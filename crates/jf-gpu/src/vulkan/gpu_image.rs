//! `GpuImage`: a 2D NV12 image with its own memory and a view.

use vulkanalia::vk;
use vulkanalia::vk::Handle;

use crate::gpu_error::GpuError;
use crate::vulkan::gpu_memory;
use crate::vulkan::video_device::VideoDevice;

/// The format of decoded 8-bit 4:2:0 pictures.
pub(crate) const NV12: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;

/// What a `GpuImage` is made for.
pub(crate) struct ImageSpec<'a> {
    pub(crate) extent: vk::Extent2D,
    pub(crate) usage: vk::ImageUsageFlags,
    /// More than one family shares the image concurrently.
    pub(crate) families: &'a [u32],
    /// The video profiles it serves.
    pub(crate) profiles: &'a vk::VideoProfileListInfoKHR,
}

/// An NV12 image in device-local memory, with a view of all of it.
pub(crate) struct GpuImage<'device> {
    device: &'device VideoDevice,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

impl<'device> GpuImage<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        spec: &ImageSpec<'_>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        let concurrent = spec.families.len() > 1;
        let info = vk::ImageCreateInfo {
            next: (&raw const *spec.profiles).cast(),
            image_type: vk::ImageType::_2D,
            format: NV12,
            extent: vk::Extent3D {
                width: spec.extent.width,
                height: spec.extent.height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: vk::SampleCountFlags::_1,
            tiling: vk::ImageTiling::OPTIMAL,
            usage: spec.usage,
            sharing_mode: if concurrent {
                vk::SharingMode::CONCURRENT
            } else {
                vk::SharingMode::EXCLUSIVE
            },
            queue_family_index_count: if concurrent {
                u32::try_from(spec.families.len()).expect("a handful of queue families")
            } else {
                0
            },
            queue_family_indices: spec.families.as_ptr(),
            initial_layout: vk::ImageLayout::UNDEFINED,
            ..Default::default()
        };
        let raw = device.device();
        // SAFETY: `info` and what it points to (the families and profiles
        // in `spec`) live for the call.
        let image = unsafe { raw.create_image(&info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateImage", code))?;
        let mut this = Self {
            device,
            image,
            memory: vk::DeviceMemory::null(),
            view: vk::ImageView::null(),
        };
        // SAFETY: `image` was just made on this device.
        let requirements = unsafe { raw.get_image_memory_requirements(image) };
        this.memory =
            gpu_memory::allocate(device, requirements, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        // SAFETY: the memory fits the image and is bound once.
        unsafe { raw.bind_image_memory(image, this.memory, 0) }
            .map_err(|code| GpuError::vulkan("vkBindImageMemory", code))?;
        let view_info = vk::ImageViewCreateInfo {
            image,
            view_type: vk::ImageViewType::_2D,
            format: NV12,
            subresource_range: color_range(),
            ..Default::default()
        };
        // SAFETY: the image is bound to memory; the view covers it.
        this.view = unsafe { raw.create_image_view(&view_info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateImageView", code))?;
        Ok(this)
    }

    pub(crate) fn image(&self) -> vk::Image {
        self.image
    }

    pub(crate) fn view(&self) -> vk::ImageView {
        self.view
    }
}

/// The whole image (one level, one layer), all planes.
pub(crate) fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

impl Drop for GpuImage<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        let raw = self.device.device();
        // SAFETY: the owner waits for the GPU work using the image first;
        // null handles are ignored by the destroy calls.
        unsafe {
            raw.destroy_image_view(self.view, None);
            raw.destroy_image(self.image, None);
            if !self.memory.is_null() {
                raw.free_memory(self.memory, None);
            }
        }
    }
}
