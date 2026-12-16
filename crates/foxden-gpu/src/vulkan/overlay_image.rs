//! `OverlayImage`: an RGBA picture uploaded for libplacebo to draw over
//! frames (subtitles, ADR 0057), kept while it shows.

use std::marker::PhantomData;

use foxden_placebo_sys::ffi;

use crate::gpu_error::GpuError;

/// An RGBA image (straight alpha) on the stage's GPU, freed on drop.
#[derive(Debug)]
pub struct OverlayImage<'stage> {
    texture: ffi::pl_tex,
    gpu: ffi::pl_gpu,
    width: u32,
    height: u32,
    /// The stage it was uploaded to outlives it.
    stage: PhantomData<&'stage ()>,
}

impl OverlayImage<'_> {
    /// Uploads `width` x `height` pixels of R, G, B and straight alpha.
    pub(crate) fn upload(
        gpu: ffi::pl_gpu,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<Self, GpuError> {
        let side = |value: u32| i32::try_from(value).ok().filter(|value| *value > 0);
        let (Some(texture_width), Some(texture_height)) = (side(width), side(height)) else {
            return Err(GpuError::NotSupported(format!(
                "an overlay of {width}x{height}"
            )));
        };
        let expected = u64::from(width) * u64::from(height) * 4;
        if u64::try_from(rgba.len()).ok() != Some(expected) {
            return Err(GpuError::NotSupported(format!(
                "an overlay of {width}x{height} from {} bytes",
                rgba.len()
            )));
        }
        // SAFETY: the GPU is live; the name is a NUL-terminated string.
        let format = unsafe { ffi::pl_find_named_fmt(gpu, c"rgba8".as_ptr()) };
        if format.is_null() {
            return Err(GpuError::Placebo {
                call: "pl_find_named_fmt",
            });
        }
        let params = ffi::pl_tex_params {
            w: texture_width,
            h: texture_height,
            format,
            sampleable: true,
            initial_data: rgba.as_ptr().cast(),
            ..Default::default()
        };
        // SAFETY: the parameters describe a 2D sampleable RGBA8 texture
        // whose initial data, `rgba`, holds every pixel tightly packed.
        let texture = unsafe { ffi::pl_tex_create(gpu, &raw const params) };
        if texture.is_null() {
            return Err(GpuError::Placebo {
                call: "pl_tex_create",
            });
        }
        Ok(Self {
            texture,
            gpu,
            width,
            height,
            stage: PhantomData,
        })
    }

    /// Pixels across.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Pixels down.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    pub(crate) fn texture(&self) -> ffi::pl_tex {
        self.texture
    }
}

impl Drop for OverlayImage<'_> {
    fn drop(&mut self) {
        // SAFETY: the texture is this GPU's; libplacebo keeps it until the
        // GPU work using it is done.
        unsafe { ffi::pl_tex_destroy(self.gpu, &raw mut self.texture) };
    }
}
