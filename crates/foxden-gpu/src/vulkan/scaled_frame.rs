//! `ScaledFrame`: an NV12 picture the libplacebo stage renders into.

use foxden_placebo_sys::ffi;
use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::nv12_frame::Nv12Frame;
use crate::vulkan::frame_readback::FrameReadback;
use crate::vulkan::gpu_image::GpuImage;
use crate::vulkan::gpu_image::ImageSpec;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::placebo_stage::PlaceboStage;

/// The image a `ScaledFrame` renders into.
pub(crate) struct FrameSpec<'a> {
    /// The image's size (an encoder's coded size, whole macroblocks).
    pub(crate) extent: vk::Extent2D,
    /// The part rendered into, from the top left corner.
    pub(crate) visible: vk::Extent2D,
    /// Made to be encoded: the encoder's profiles and queue family.
    pub(crate) encode: Option<EncodeUse<'a>>,
}

pub(crate) struct EncodeUse<'a> {
    pub(crate) profiles: &'a vk::VideoProfileListInfoKHR,
    pub(crate) family: u32,
}

/// An NV12 image on the general queue, wrapped for libplacebo, which
/// renders into its planes; read back with [`ScaledFrame::read`], or
/// handed to the `H264Encoder` it was made for.
///
/// Its [`read`](ScaledFrame::read) returns the whole image: for an
/// encoder's frame that is the coded size, of which the top left
/// `width` x `height` is the picture.
pub struct ScaledFrame<'stage> {
    stage: &'stage PlaceboStage<'stage>,
    /// Destroyed (in `drop`) before the image.
    texture: ffi::pl_tex,
    image: GpuImage<'stage>,
    extent: vk::Extent2D,
    visible: vk::Extent2D,
    /// Between renders and reads.
    layout: vk::ImageLayout,
    /// Ours, not libplacebo's: false after libplacebo failed to hand it
    /// back, and then the frame is unusable.
    held: bool,
    readback: FrameReadback<'stage>,
}

impl<'stage> ScaledFrame<'stage> {
    pub(crate) fn new(
        stage: &'stage PlaceboStage<'stage>,
        spec: &FrameSpec<'_>,
    ) -> Result<Self, GpuError> {
        let extent = spec.extent;
        let visible = spec.visible;
        if visible.width == 0
            || visible.height == 0
            || !visible.width.is_multiple_of(2)
            || !visible.height.is_multiple_of(2)
            || visible.width > extent.width
            || visible.height > extent.height
        {
            return Err(GpuError::NotSupported(format!(
                "an NV12 frame of {}x{}",
                visible.width, visible.height
            )));
        }
        let device = stage.device();
        // libplacebo renders into plane views (R8, RG8): a mutable format
        // whose usage is checked per plane. Where it renders a plane
        // apart first, it blits the result in (`TRANSFER_DST`).
        let mut usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let mut families = vec![device.general_queue().family];
        if let Some(encode) = &spec.encode {
            usage |= vk::ImageUsageFlags::VIDEO_ENCODE_SRC_KHR;
            if encode.family != families[0] {
                families.push(encode.family);
            }
        }
        let image = GpuImage::new(
            device,
            &ImageSpec {
                format: PictureFormat::Nv12,
                extent,
                layers: 1,
                usage,
                flags: vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE,
                families: &families,
                profiles: spec.encode.as_ref().map(|encode| encode.profiles),
                // The encoder reads the picture through a view.
                view_usage: spec
                    .encode
                    .as_ref()
                    .map(|_| vk::ImageUsageFlags::VIDEO_ENCODE_SRC_KHR),
            },
        )?;
        // Everything that can fail comes before the wrap: once wrapped,
        // only `Drop` may destroy the image.
        let readback = FrameReadback::new(device)?;
        let texture = stage.wrap_image(image.image(), PictureFormat::Nv12, extent, usage)?;
        Ok(Self {
            stage,
            texture,
            image,
            extent,
            visible,
            layout: vk::ImageLayout::UNDEFINED,
            held: true,
            readback,
        })
    }

    /// Copies the picture to the host.
    ///
    /// # Errors
    /// Nothing was rendered yet, or a Vulkan call fails.
    pub fn read(&mut self) -> Result<Nv12Frame, GpuError> {
        if !self.held {
            return Err(GpuError::Placebo {
                call: "pl_vulkan_hold_ex",
            });
        }
        if self.layout == vk::ImageLayout::UNDEFINED {
            return Err(GpuError::NotSupported(
                "reading a frame nothing was rendered into".to_owned(),
            ));
        }
        self.readback
            .read(self.image.image(), self.layout, self.extent)
    }

    /// The picture's width in luma samples.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.visible.width
    }

    /// The picture's height in luma samples.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.visible.height
    }

    pub(crate) fn visible(&self) -> vk::Extent2D {
        self.visible
    }

    pub(crate) fn image(&self) -> &GpuImage<'stage> {
        &self.image
    }

    /// Whether the frame holds a rendered picture the GPU may use now.
    pub(crate) fn is_ready(&self) -> bool {
        self.held && self.layout != vk::ImageLayout::UNDEFINED
    }

    pub(crate) fn texture(&self) -> ffi::pl_tex {
        self.texture
    }

    pub(crate) fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    pub(crate) fn layout(&self) -> vk::ImageLayout {
        self.layout
    }

    pub(crate) fn is_held(&self) -> bool {
        self.held
    }

    /// Records the outcome of handing the frame back: held in `layout`, or
    /// lost to libplacebo (`None`).
    pub(crate) fn set_held(&mut self, layout: Option<vk::ImageLayout>) {
        match layout {
            Some(layout) => {
                self.held = true;
                self.layout = layout;
            }
            None => self.held = false,
        }
    }
}

impl Drop for ScaledFrame<'_> {
    fn drop(&mut self) {
        // SAFETY: every render holds the texture back and waits (or, when
        // that fails, waits for all of libplacebo's work), so the GPU is
        // done with it; destroying a wrapped texture leaves the image,
        // which is destroyed after.
        unsafe { ffi::pl_tex_destroy(self.stage.gpu(), &raw mut self.texture) };
    }
}
