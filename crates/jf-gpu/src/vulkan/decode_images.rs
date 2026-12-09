//! `DecodeImages`: a decoder's DPB images and, unless outputs live in
//! the DPB, one output image per slot.

use vulkanalia::vk;

use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::vulkan::decode_limits::OutputMode;
use crate::vulkan::gpu_image::GpuImage;
use crate::vulkan::gpu_image::ImageSpec;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::video_device::VideoDevice;

pub(crate) struct DecodeImages<'device> {
    dpb: Vec<GpuImage<'device>>,
    /// Empty when outputs are written to the DPB slot itself.
    outputs: Vec<GpuImage<'device>>,
}

impl<'device> DecodeImages<'device> {
    /// `slot_count` images of `extent` in `format` for the profile list
    /// `profiles`.
    pub(crate) fn new(
        device: &'device VideoDevice,
        format: PictureFormat,
        extent: vk::Extent2D,
        slot_count: usize,
        output: OutputMode,
        profiles: &vk::VideoProfileListInfoKHR,
    ) -> Result<Self, GpuError> {
        let decode_family = device.decode_queue().family;
        let general_family = device.general_queue().family;
        let both = [decode_family, general_family];
        // Output pictures are read on the general queue.
        let shared: &[u32] = if decode_family == general_family {
            &both[..1]
        } else {
            &both
        };
        // Output pictures are copied out and sampled by libplacebo through
        // plane views (R8, RG8), which need a mutable format.
        let readable = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::SAMPLED;
        let plane_views =
            vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
        let dpb_spec = if output == OutputMode::InDpb {
            ImageSpec {
                format,
                extent,
                layers: 1,
                usage: vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR | readable,
                flags: plane_views,
                families: shared,
                profiles: Some(profiles),
                view_usage: Some(
                    vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR
                        | vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR,
                ),
            }
        } else {
            ImageSpec {
                format,
                extent,
                layers: 1,
                usage: vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR,
                flags: vk::ImageCreateFlags::empty(),
                families: &both[..1],
                profiles: Some(profiles),
                view_usage: Some(vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR),
            }
        };
        let mut dpb = Vec::with_capacity(slot_count);
        for _ in 0..slot_count {
            dpb.push(GpuImage::new(device, &dpb_spec)?);
        }
        let mut outputs = Vec::new();
        if output == OutputMode::Distinct {
            let output_spec = ImageSpec {
                format,
                extent,
                layers: 1,
                usage: readable,
                flags: plane_views,
                families: shared,
                profiles: Some(profiles),
                view_usage: Some(vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR),
            };
            for _ in 0..slot_count {
                outputs.push(GpuImage::new(device, &output_spec)?);
            }
        }
        Ok(Self { dpb, outputs })
    }

    pub(crate) fn dpb(&self, slot: DpbSlot) -> &GpuImage<'device> {
        &self.dpb[usize::from(slot.0)]
    }

    pub(crate) fn all_dpb(&self) -> &[GpuImage<'device>] {
        &self.dpb
    }

    /// Where the picture decoded into `slot` is written, and that image's
    /// layout between calls.
    pub(crate) fn output(&self, slot: DpbSlot) -> (&GpuImage<'device>, vk::ImageLayout) {
        match self.outputs.get(usize::from(slot.0)) {
            Some(output) => (output, vk::ImageLayout::VIDEO_DECODE_DST_KHR),
            None => (self.dpb(slot), vk::ImageLayout::VIDEO_DECODE_DPB_KHR),
        }
    }

    /// The usage output images were made with.
    pub(crate) fn output_usage(&self) -> vk::ImageUsageFlags {
        let usage = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::SAMPLED;
        if self.has_separate_outputs() {
            usage
        } else {
            usage | vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR
        }
    }

    pub(crate) fn has_separate_outputs(&self) -> bool {
        !self.outputs.is_empty()
    }
}
