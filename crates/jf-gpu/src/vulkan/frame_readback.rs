//! `FrameReadback`: copies a decoded two-plane 4:2:0 image (NV12 or
//! P010) to the host on the general queue.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::nv12_frame::Nv12Frame;
use crate::vulkan::gpu_buffer::GpuBuffer;
use crate::vulkan::one_time_commands::OneTimeCommands;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::vulkan_barrier;
use crate::vulkan::vulkan_barrier::LayoutChange;
use crate::vulkan::vulkan_barrier::Scope;

/// The two planes of a picture as bytes, rows without padding.
pub(crate) struct FramePlanes {
    /// `width * height` samples.
    pub(crate) luma: Vec<u8>,
    /// `width * height / 2` samples: Cb and Cr alternate.
    pub(crate) chroma: Vec<u8>,
}

pub(crate) struct FrameReadback<'device> {
    device: &'device VideoDevice,
    commands: OneTimeCommands<'device>,
    /// Grown to the largest frame read.
    buffer: Option<GpuBuffer<'device>>,
}

impl<'device> FrameReadback<'device> {
    pub(crate) fn new(device: &'device VideoDevice) -> Result<Self, GpuError> {
        Ok(Self {
            device,
            commands: OneTimeCommands::new(device, device.general_queue())?,
            buffer: None,
        })
    }

    /// Reads the NV12 `image` (of `extent`, in `layout`, which it is left
    /// in) and waits.
    pub(crate) fn read(
        &mut self,
        image: vk::Image,
        layout: vk::ImageLayout,
        extent: vk::Extent2D,
    ) -> Result<Nv12Frame, GpuError> {
        let planes = self.read_planes(image, layout, extent, PictureFormat::Nv12)?;
        Ok(Nv12Frame {
            width: extent.width,
            height: extent.height,
            luma: planes.luma,
            chroma: planes.chroma,
        })
    }

    /// Reads `image` (of `extent` in `format`, in `layout`, which it is
    /// left in) and waits.
    pub(crate) fn read_planes(
        &mut self,
        image: vk::Image,
        layout: vk::ImageLayout,
        extent: vk::Extent2D,
        format: PictureFormat,
    ) -> Result<FramePlanes, GpuError> {
        let luma_size = extent.width as usize * extent.height as usize * format.sample_bytes();
        let size = luma_size + luma_size / 2;
        let buffer = match self.buffer.take() {
            Some(buffer) if buffer.size() >= size => buffer,
            _ => {
                GpuBuffer::new_mapped(self.device, size, vk::BufferUsageFlags::TRANSFER_DST, None)?
            }
        };
        let command_buffer = self.commands.begin()?;
        record_copy(
            self.device,
            command_buffer,
            image,
            layout,
            extent,
            luma_size as vk::DeviceSize,
            buffer.buffer(),
        );
        let submitted = self.commands.submit_and_wait();
        let buffer = self.buffer.insert(buffer);
        submitted?;
        // SAFETY: the copy into the buffer was waited for and nothing else
        // uses it.
        let bytes = unsafe { buffer.bytes() };
        Ok(FramePlanes {
            luma: bytes[..luma_size].to_vec(),
            chroma: bytes[luma_size..size].to_vec(),
        })
    }
}

/// Layout to transfer, both planes into `buffer` (luma, then the
/// interleaved chroma at `luma_size`), layout back, and the copy made
/// visible to the host.
fn record_copy(
    device: &VideoDevice,
    command_buffer: vk::CommandBuffer,
    image: vk::Image,
    layout: vk::ImageLayout,
    extent: vk::Extent2D,
    luma_size: vk::DeviceSize,
    buffer: vk::Buffer,
) {
    use vulkanalia::vk::DeviceV1_0;
    use vulkanalia::vk::DeviceV1_3;
    use vulkanalia::vk::HasBuilder;

    let copy_read = Scope {
        stage: vk::PipelineStageFlags2::COPY,
        access: vk::AccessFlags2::TRANSFER_READ,
    };
    let anything = Scope {
        stage: vk::PipelineStageFlags2::ALL_COMMANDS,
        access: vk::AccessFlags2::empty(),
    };
    let transfer = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
    let there = LayoutChange {
        old: layout,
        new: transfer,
    };
    let back = LayoutChange {
        old: transfer,
        new: layout,
    };
    let to_transfer = [vulkan_barrier::layout(image, there, anything, copy_read)];
    let back = [vulkan_barrier::layout(image, back, copy_read, anything)];
    let to_host = [vk::MemoryBarrier2::builder()
        .src_stage_mask(vk::PipelineStageFlags2::COPY)
        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::HOST)
        .dst_access_mask(vk::AccessFlags2::HOST_READ)];
    let regions = [
        plane_copy(
            vk::ImageAspectFlags::PLANE_0,
            0,
            extent.width,
            extent.height,
        ),
        plane_copy(
            vk::ImageAspectFlags::PLANE_1,
            luma_size,
            extent.width / 2,
            extent.height / 2,
        ),
    ];
    let raw = device.device();
    // SAFETY: the buffer is recording on the general queue, which shares
    // the image; the work that wrote the image was waited for; the
    // regions lie inside image and buffer.
    unsafe {
        raw.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::builder().image_memory_barriers(&to_transfer),
        );
        raw.cmd_copy_image_to_buffer(command_buffer, image, transfer, buffer, &regions);
        raw.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::builder()
                .image_memory_barriers(&back)
                .memory_barriers(&to_host),
        );
    }
}

/// One plane of the image into the buffer at `offset`, rows packed.
fn plane_copy(
    aspect: vk::ImageAspectFlags,
    offset: vk::DeviceSize,
    width: u32,
    height: u32,
) -> vk::BufferImageCopy {
    vk::BufferImageCopy {
        buffer_offset: offset,
        buffer_row_length: 0,
        buffer_image_height: 0,
        image_subresource: vk::ImageSubresourceLayers {
            aspect_mask: aspect,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        image_offset: vk::Offset3D::default(),
        image_extent: vk::Extent3D {
            width,
            height,
            depth: 1,
        },
    }
}
