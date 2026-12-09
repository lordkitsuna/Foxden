//! `ScaledFrame`: an NV12 picture the libplacebo stage renders into.

use jf_placebo_sys::ffi;
use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::nv12_frame::Nv12Frame;
use crate::vulkan::frame_readback::FrameReadback;
use crate::vulkan::gpu_image::GpuImage;
use crate::vulkan::gpu_image::ImageSpec;
use crate::vulkan::placebo_stage::PlaceboStage;

/// An NV12 image on the general queue, wrapped for libplacebo, which
/// renders into its planes; read back with [`ScaledFrame::read`].
pub struct ScaledFrame<'stage> {
    stage: &'stage PlaceboStage<'stage>,
    /// Destroyed (in `drop`) before the image.
    texture: ffi::pl_tex,
    image: GpuImage<'stage>,
    extent: vk::Extent2D,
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
        extent: vk::Extent2D,
    ) -> Result<Self, GpuError> {
        if extent.width == 0
            || extent.height == 0
            || !extent.width.is_multiple_of(2)
            || !extent.height.is_multiple_of(2)
        {
            return Err(GpuError::NotSupported(format!(
                "an NV12 frame of {}x{}",
                extent.width, extent.height
            )));
        }
        let device = stage.device();
        // libplacebo renders into plane views (R8, RG8): a mutable format
        // whose usage is checked per plane.
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let families = [device.general_queue().family];
        let image = GpuImage::new(
            device,
            &ImageSpec {
                extent,
                usage,
                flags: vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE,
                families: &families,
                profiles: None,
                view_usage: None,
            },
        )?;
        // Everything that can fail comes before the wrap: once wrapped,
        // only `Drop` may destroy the image.
        let readback = FrameReadback::new(device)?;
        let texture = stage.wrap_image(image.image(), extent, usage)?;
        Ok(Self {
            stage,
            texture,
            image,
            extent,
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

    /// The width in luma samples.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.extent.width
    }

    /// The height in luma samples.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.extent.height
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
