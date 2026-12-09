//! Image layout barriers (synchronization2).

use vulkanalia::vk;

use crate::vulkan::gpu_image;

/// A pipeline stage and the memory accesses in it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Scope {
    pub(crate) stage: vk::PipelineStageFlags2,
    pub(crate) access: vk::AccessFlags2,
}

impl Scope {
    /// No earlier work to wait for (the image's contents are discarded or
    /// were waited for on the host).
    pub(crate) const NONE: Self = Self {
        stage: vk::PipelineStageFlags2::NONE,
        access: vk::AccessFlags2::empty(),
    };
}

/// An image layout before and after a barrier.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayoutChange {
    pub(crate) old: vk::ImageLayout,
    pub(crate) new: vk::ImageLayout,
}

/// A layout change of a whole NV12 image between two scopes, without a
/// queue family transfer.
pub(crate) fn layout(
    image: vk::Image,
    change: LayoutChange,
    source: Scope,
    destination: Scope,
) -> vk::ImageMemoryBarrier2 {
    vk::ImageMemoryBarrier2 {
        src_stage_mask: source.stage,
        src_access_mask: source.access,
        dst_stage_mask: destination.stage,
        dst_access_mask: destination.access,
        old_layout: change.old,
        new_layout: change.new,
        src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
        dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
        image,
        subresource_range: gpu_image::color_range(),
        ..Default::default()
    }
}
