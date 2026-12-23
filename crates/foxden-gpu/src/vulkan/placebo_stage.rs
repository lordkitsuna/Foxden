//! `PlaceboStage`: libplacebo on foxden-gpu's device, scaling and converting
//! decoded pictures (P16.4, ADR 0045).

use std::cell::Cell;
use std::ffi::c_void;

use foxden_placebo_sys::PlaceboGpu;
use foxden_placebo_sys::PlaceboLog;
use foxden_placebo_sys::ffi;
use parking_lot::Mutex;
use vulkanalia::vk;
use vulkanalia::vk::Handle;

use crate::gpu_error::GpuError;
use crate::nv12_frame::VisibleRect;
use crate::picture_colour::PictureColour;
use crate::tone_map_algorithm::ToneMapAlgorithm;
use crate::video_colour::VideoColour;
use crate::vulkan::av1_encoder::Av1Encoder;
use crate::vulkan::h264_encoder::H264Encoder;
use crate::vulkan::hevc_encoder::HevcEncoder;
use crate::vulkan::overlay::Overlay;
use crate::vulkan::overlay_image::OverlayImage;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::placebo_colour;
use crate::vulkan::placebo_film_grain;
use crate::vulkan::scaled_frame::FrameSpec;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::source_picture::SourcePicture;
use crate::vulkan::timeline_semaphore::TimelineSemaphore;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::vulkan_error;

/// A Vulkan image handed to libplacebo for one render: its handle, its
/// layout before and after, its usage, size and format.
pub(crate) struct SourceImage {
    pub(crate) image: vk::Image,
    pub(crate) format: PictureFormat,
    pub(crate) layout: vk::ImageLayout,
    pub(crate) usage: vk::ImageUsageFlags,
    pub(crate) extent: vk::Extent2D,
}

/// libplacebo imported onto a [`VideoDevice`] (its general queue, shared
/// through the device's queue lock), with a renderer.
pub struct PlaceboStage<'device> {
    /// First: libplacebo is finished (and destroyed) before the semaphore
    /// it signals goes.
    gpu: PlaceboGpu,
    semaphore: TimelineSemaphore<'device>,
    /// The last value the semaphore was asked to reach.
    signalled: Cell<u64>,
    /// How HDR sources are brought into SDR targets.
    tone_mapping: Cell<ToneMapAlgorithm>,
    device: &'device VideoDevice,
}

impl<'device> PlaceboStage<'device> {
    /// The API version of the libplacebo linked: how HDR is tone mapped
    /// changes between versions (ADR 0050).
    pub const LIBRARY_API_VERSION: u32 = ffi::PL_API_VER;

    /// Imports `device` into libplacebo.
    ///
    /// # Errors
    /// libplacebo rejects the device (it logs why), or a Vulkan call fails.
    pub fn new(device: &'device VideoDevice) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::InstanceV1_0;

        let log = PlaceboLog::new()?;
        let mut extension_names = Vec::with_capacity(device.extensions().len());
        for extension in device.extensions() {
            extension_names.push(extension.as_ptr());
        }
        let num_extensions = i32::try_from(extension_names.len())
            .map_err(|_| GpuError::NotSupported("that many device extensions".to_owned()))?;
        // The features the device was made with (`create_device`).
        let mut vulkan13 = vk::PhysicalDeviceVulkan13Features {
            synchronization2: vk::TRUE,
            ..Default::default()
        };
        let mut vulkan12 = vk::PhysicalDeviceVulkan12Features {
            next: (&raw mut vulkan13).cast(),
            timeline_semaphore: vk::TRUE,
            host_query_reset: vk::TRUE,
            ..Default::default()
        };
        let features = vk::PhysicalDeviceFeatures2 {
            next: (&raw mut vulkan12).cast(),
            ..Default::default()
        };
        let general = ffi::pl_vulkan_queue {
            index: device.general_queue().family,
            count: 1,
            flags: 0,
        };
        let params = ffi::pl_vulkan_import_params {
            instance: dispatchable(device.instance().handle().as_raw()),
            // libplacebo's own link to the loader vulkanalia also opened.
            get_proc_addr: None,
            phys_device: dispatchable(device.physical().as_raw()),
            device: dispatchable(device.device().handle().as_raw()),
            extensions: extension_names.as_ptr(),
            num_extensions,
            queue_graphics: general,
            queue_compute: general,
            queue_transfer: general,
            features: (&raw const features).cast(),
            lock_queue: Some(lock_queue),
            unlock_queue: Some(unlock_queue),
            queue_ctx: std::ptr::from_ref(device.queue_lock()).cast_mut().cast(),
            ..Default::default()
        };
        // SAFETY: every handle is live and outlives the stage (`'device`);
        // the extensions and features are those the device was made with;
        // the general family has one queue, with graphics, compute and
        // transfer; `queue_ctx` points to the device's queue lock, which
        // lives as long; the chain lives for the call.
        let gpu = unsafe { PlaceboGpu::import(log, &params) }?;
        Ok(Self {
            gpu,
            semaphore: TimelineSemaphore::new(device)?,
            signalled: Cell::new(0),
            tone_mapping: Cell::new(ToneMapAlgorithm::default()),
            device,
        })
    }

    /// How many errors libplacebo has logged in this process: a failed
    /// validation is only logged, and the render still succeeds.
    #[must_use]
    pub fn logged_errors() -> u64 {
        foxden_placebo_sys::error_count()
    }

    /// How many compiled objects (shaders) the process's libplacebo
    /// cache holds for the next stage.
    #[must_use]
    pub fn cached_shaders() -> usize {
        foxden_placebo_sys::cached_shaders()
    }

    /// Tone maps HDR sources with `algorithm` from now on (BT.2390 until
    /// set), with no peak detection, as Jellyfin's libplacebo filter does.
    pub fn set_tone_mapping(&self, algorithm: ToneMapAlgorithm) {
        self.tone_mapping.set(algorithm);
    }

    /// An NV12 picture of `width` x `height` (even, at least 2) to render
    /// into.
    ///
    /// # Errors
    /// The size is odd or zero, or a Vulkan call fails.
    pub fn new_frame(&self, width: u32, height: u32) -> Result<ScaledFrame<'_>, GpuError> {
        let extent = vk::Extent2D { width, height };
        ScaledFrame::new(
            self,
            &FrameSpec {
                extent,
                visible: extent,
                encode: None,
            },
        )
    }

    /// A picture of the H.264 encoder's size to render into and then
    /// encode.
    ///
    /// # Errors
    /// A Vulkan call fails.
    pub fn new_h264_frame(&self, encoder: &H264Encoder<'_>) -> Result<ScaledFrame<'_>, GpuError> {
        ScaledFrame::new(self, &encoder.frame_spec())
    }

    /// A picture of the AV1 encoder's size to render into and then
    /// encode.
    ///
    /// # Errors
    /// A Vulkan call fails.
    pub fn new_av1_frame(&self, encoder: &Av1Encoder<'_>) -> Result<ScaledFrame<'_>, GpuError> {
        ScaledFrame::new(self, &encoder.frame_spec())
    }

    /// A picture of the HEVC encoder's size to render into and then
    /// encode.
    ///
    /// # Errors
    /// A Vulkan call fails.
    pub fn new_hevc_frame(&self, encoder: &HevcEncoder<'_>) -> Result<ScaledFrame<'_>, GpuError> {
        ScaledFrame::new(self, &encoder.frame_spec())
    }

    /// Uploads an RGBA image (straight alpha) to draw over frames with
    /// `render`.
    ///
    /// # Errors
    /// The size is zero or does not match `rgba`, or libplacebo fails.
    pub fn upload_overlay(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<OverlayImage<'_>, GpuError> {
        OverlayImage::upload(self.gpu.gpu(), width, height, rgba)
    }

    /// Renders the visible part of `picture` onto all of `target` in
    /// `target_colour`: scaled, its colours converted (libplacebo's
    /// default quality, dithered; HDR tone mapped as `set_tone_mapping`
    /// says), its film grain added; then `overlays` drawn over it in
    /// order, blended by their alpha in the target's colours (their RGB
    /// values taken as the target's, as ffmpeg's `overlay` takes them).
    ///
    /// # Errors
    /// libplacebo fails (it logs why), or a Vulkan call fails.
    pub fn render(
        &self,
        picture: &SourcePicture<'_>,
        target: &mut ScaledFrame<'_>,
        target_colour: VideoColour,
        overlays: &[Overlay<'_>],
    ) -> Result<(), GpuError> {
        let source = &picture.image.source;
        let source_texture = self.wrap(source)?;
        let mut source_frame = frame(
            source_texture,
            source.format,
            picture.colour,
            rect(picture.visible),
        );
        if let Some(grain) = picture.film_grain {
            source_frame.film_grain = placebo_film_grain::data(grain);
        }
        let target_render = TargetRender {
            frame: target,
            colour: target_colour,
            overlays,
        };
        let result = self.render_wrapped(source, source_texture, &source_frame, target_render);
        let mut texture = source_texture;
        // SAFETY: the GPU is done with the texture: `render_wrapped`
        // waited for the semaphore or, on any failure after the release,
        // for all of libplacebo's work; destroying a wrapped texture
        // leaves the image.
        unsafe { ffi::pl_tex_destroy(self.gpu.gpu(), &raw mut texture) };
        result
    }

    fn render_wrapped(
        &self,
        source: &SourceImage,
        source_texture: ffi::pl_tex,
        source_frame: &ffi::pl_frame,
        target_render: TargetRender<'_, '_, '_>,
    ) -> Result<(), GpuError> {
        let TargetRender {
            frame: target,
            colour: target_colour,
            overlays,
        } = target_render;
        if !target.is_held() {
            return Err(GpuError::Placebo {
                call: "pl_vulkan_hold_ex",
            });
        }
        // Both images are idle: decodes and readbacks wait for the GPU.
        self.release(source_texture, source.layout);
        self.release(target.texture(), target.layout());
        let algorithm = self.tone_mapping.get();
        let colour_map = colour_map_params(algorithm);
        let params = render_params(&colour_map);
        let mut target_frame = target_frame(target, target_colour);
        let parts = overlay_parts(overlays);
        let placebo_overlays = placebo_overlays(overlays, &parts, target_frame.color);
        if !placebo_overlays.is_empty() {
            target_frame.overlays = placebo_overlays.as_ptr();
            target_frame.num_overlays = i32::try_from(placebo_overlays.len())
                .map_err(|_| GpuError::NotSupported("that many overlays".to_owned()))?;
        }
        let renderer = self.gpu.renderer();
        // SAFETY: both frames name live textures of this GPU, as do the
        // overlays, whose parts live for the call; `params` and the colour
        // map parameters it points to live for the call.
        let rendered = unsafe {
            ffi::pl_render_image(
                renderer,
                source_frame,
                &raw const target_frame,
                &raw const params,
            )
        };
        // Hold both back even after a failure, so the decoder and the
        // readback find their images in the layouts they expect.
        let source_held = self.hold(source_texture, source.layout);
        let target_held = self.hold(target.texture(), vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
        let waited = self.semaphore.wait(self.signalled.get());
        target.set_held(target_held.then_some(vk::ImageLayout::TRANSFER_SRC_OPTIMAL));
        if waited.is_err() || !(source_held && target_held) {
            // No semaphore says when the images are free: wait for all of
            // libplacebo's work before the caller destroys or reuses them.
            // SAFETY: the GPU is live.
            unsafe { ffi::pl_gpu_finish(self.gpu.gpu()) };
        }
        waited?;
        if !(source_held && target_held) {
            return Err(GpuError::Placebo {
                call: "pl_vulkan_hold_ex",
            });
        }
        if !rendered {
            // SAFETY: the GPU is live.
            if unsafe { ffi::pl_gpu_is_failed(self.gpu.gpu()) } {
                vulkan_error::record_device_loss();
            }
            return Err(GpuError::Placebo {
                call: "pl_render_image",
            });
        }
        Ok(())
    }

    /// Wraps a decoder's image for libplacebo; it starts held.
    fn wrap(&self, source: &SourceImage) -> Result<ffi::pl_tex, GpuError> {
        self.wrap_image(source.image, source.format, source.extent, source.usage)
    }

    pub(crate) fn wrap_image(
        &self,
        image: vk::Image,
        format: PictureFormat,
        extent: vk::Extent2D,
        usage: vk::ImageUsageFlags,
    ) -> Result<ffi::pl_tex, GpuError> {
        let params = ffi::pl_vulkan_wrap_params {
            image: non_dispatchable(image.as_raw()),
            width: i32::try_from(extent.width).expect("a checked coded width"),
            height: i32::try_from(extent.height).expect("a checked coded height"),
            format: ffi::VkFormat(format.format().as_raw().cast_unsigned()),
            usage: usage.bits(),
            ..Default::default()
        };
        // SAFETY: the image is a live image of the device with this
        // format, size and usage, usable by the general family.
        let texture = unsafe { ffi::pl_vulkan_wrap(self.gpu.gpu(), &raw const params) };
        if texture.is_null() {
            return Err(GpuError::Placebo {
                call: "pl_vulkan_wrap",
            });
        }
        Ok(texture)
    }

    /// Hands a held, idle texture in `layout` to libplacebo.
    fn release(&self, texture: ffi::pl_tex, layout: vk::ImageLayout) {
        let params = ffi::pl_vulkan_release_params {
            tex: texture,
            layout: ffi::VkImageLayout(layout.as_raw().cast_unsigned()),
            qf: vk::QUEUE_FAMILY_IGNORED,
            ..Default::default()
        };
        // SAFETY: the texture is held and nothing uses the image.
        unsafe { ffi::pl_vulkan_release_ex(self.gpu.gpu(), &raw const params) };
    }

    /// Takes a texture back in `layout`; the stage's semaphore reaches
    /// `self.signalled` once it is free. Whether libplacebo agreed.
    fn hold(&self, texture: ffi::pl_tex, layout: vk::ImageLayout) -> bool {
        let value = self.signalled.get() + 1;
        let params = ffi::pl_vulkan_hold_params {
            tex: texture,
            layout: ffi::VkImageLayout(layout.as_raw().cast_unsigned()),
            qf: vk::QUEUE_FAMILY_IGNORED,
            semaphore: ffi::pl_vulkan_sem {
                sem: non_dispatchable(self.semaphore.handle().as_raw()),
                value,
            },
            ..Default::default()
        };
        // SAFETY: the texture was released to libplacebo; the semaphore is
        // a timeline semaphore of the device, signalled in increasing order.
        let held = unsafe { ffi::pl_vulkan_hold_ex(self.gpu.gpu(), &raw const params) };
        if held {
            self.signalled.set(value);
            self.semaphore.promise(value);
        }
        held
    }

    pub(crate) fn device(&self) -> &'device VideoDevice {
        self.device
    }

    pub(crate) fn gpu(&self) -> ffi::pl_gpu {
        self.gpu.gpu()
    }
}

impl Drop for PlaceboStage<'_> {
    fn drop(&mut self) {
        // SAFETY: the GPU is live; finishing lets nothing of libplacebo's
        // run past the semaphore.
        unsafe { ffi::pl_gpu_finish(self.gpu.gpu()) };
    }
}

/// The target side of a render.
struct TargetRender<'frame, 'stage, 'overlay> {
    frame: &'frame mut ScaledFrame<'stage>,
    colour: VideoColour,
    overlays: &'overlay [Overlay<'overlay>],
}

/// The NV12 target, all of its visible part.
fn target_frame(target: &ScaledFrame<'_>, colour: VideoColour) -> ffi::pl_frame {
    let extent = target.visible();
    frame(
        target.texture(),
        PictureFormat::Nv12,
        PictureColour::from(colour),
        ffi::pl_rect2df {
            x0: 0.0,
            y0: 0.0,
            x1: as_float(extent.width),
            y1: as_float(extent.height),
        },
    )
}

/// One part per overlay: all of its image onto its rectangle.
fn overlay_parts(overlays: &[Overlay<'_>]) -> Vec<ffi::pl_overlay_part> {
    let mut parts = Vec::with_capacity(overlays.len());
    for overlay in overlays {
        parts.push(ffi::pl_overlay_part {
            src: ffi::pl_rect2df {
                x0: 0.0,
                y0: 0.0,
                x1: as_float(overlay.image.width()),
                y1: as_float(overlay.image.height()),
            },
            dst: ffi::pl_rect2df {
                x0: overlay.left,
                y0: overlay.top,
                x1: overlay.left + overlay.width,
                y1: overlay.top + overlay.height,
            },
            color: [0.0; 4],
        });
    }
    parts
}

/// The overlays as libplacebo takes them: full range RGB with straight
/// alpha in the target frame's coordinates and colour space.
fn placebo_overlays(
    overlays: &[Overlay<'_>],
    parts: &[ffi::pl_overlay_part],
    colour: ffi::pl_color_space,
) -> Vec<ffi::pl_overlay> {
    // SAFETY: reading libplacebo's constant.
    let rgb = unsafe { ffi::pl_color_repr_rgb };
    let mut list = Vec::with_capacity(overlays.len());
    for (overlay, part) in overlays.iter().zip(parts) {
        list.push(ffi::pl_overlay {
            tex: overlay.image.texture(),
            mode: ffi::pl_overlay_mode::PL_OVERLAY_NORMAL,
            coords: ffi::pl_overlay_coords::PL_OVERLAY_COORDS_DST_FRAME,
            repr: ffi::pl_color_repr {
                alpha: ffi::pl_alpha_mode::PL_ALPHA_INDEPENDENT,
                ..rgb
            },
            color: colour,
            parts: part,
            num_parts: 1,
        });
    }
    list
}

/// libplacebo's default rendering, without peak detection and with
/// `colour_map`.
fn render_params(colour_map: &ffi::pl_color_map_params) -> ffi::pl_render_params {
    // SAFETY: reading libplacebo's constant.
    let defaults = unsafe { ffi::pl_render_default_params };
    ffi::pl_render_params {
        peak_detect_params: std::ptr::null(),
        color_map_params: colour_map,
        ..defaults
    }
}

/// libplacebo's default colour mapping with `algorithm`'s tone curve.
fn colour_map_params(algorithm: ToneMapAlgorithm) -> ffi::pl_color_map_params {
    // libplacebo's tone curve descriptors are statics, valid for the
    // program's life.
    let function = match algorithm {
        ToneMapAlgorithm::Clip => &raw const ffi::pl_tone_map_clip,
        ToneMapAlgorithm::Linear => &raw const ffi::pl_tone_map_linear,
        ToneMapAlgorithm::Gamma => &raw const ffi::pl_tone_map_gamma,
        ToneMapAlgorithm::Reinhard => &raw const ffi::pl_tone_map_reinhard,
        ToneMapAlgorithm::Hable => &raw const ffi::pl_tone_map_hable,
        ToneMapAlgorithm::Mobius => &raw const ffi::pl_tone_map_mobius,
        ToneMapAlgorithm::Bt2390 => &raw const ffi::pl_tone_map_bt2390,
    };
    // SAFETY: reading libplacebo's constant.
    let defaults = unsafe { ffi::pl_color_map_default_params };
    ffi::pl_color_map_params {
        tone_mapping_function: function,
        ..defaults
    }
}

/// A two-plane picture of an NV12 or P010 texture: luma, then Cb and Cr.
fn frame(
    texture: ffi::pl_tex,
    format: PictureFormat,
    colour: PictureColour,
    crop: ffi::pl_rect2df,
) -> ffi::pl_frame {
    // SAFETY: a wrapped two-plane texture has its two plane textures.
    let planes = unsafe { (*texture).planes };
    let mut frame = ffi::pl_frame {
        num_planes: 2,
        repr: placebo_colour::repr(colour.description, format),
        color: placebo_colour::space(&colour),
        crop,
        ..Default::default()
    };
    frame.planes[0] = ffi::pl_plane {
        texture: planes[0],
        components: 1,
        component_mapping: [0, -1, -1, -1],
        ..Default::default()
    };
    frame.planes[1] = ffi::pl_plane {
        texture: planes[1],
        components: 2,
        component_mapping: [1, 2, -1, -1],
        ..Default::default()
    };
    // SAFETY: `frame` is a complete local value.
    unsafe {
        ffi::pl_frame_set_chroma_location(&raw mut frame, ffi::pl_chroma_location::PL_CHROMA_LEFT)
    };
    frame
}

fn rect(visible: VisibleRect) -> ffi::pl_rect2df {
    ffi::pl_rect2df {
        x0: as_float(visible.left),
        y0: as_float(visible.top),
        x1: as_float(visible.left + visible.width),
        y1: as_float(visible.top + visible.height),
    }
}

/// A picture coordinate as a float; coded sizes fit 16 bits (H.264 and
/// the drivers stop far below), which a larger value breaks (a panic).
fn as_float(value: u32) -> f32 {
    let value = u16::try_from(value).expect("a coded size fits 16 bits");
    f32::from(value)
}

fn dispatchable<T>(raw: usize) -> *mut T {
    std::ptr::with_exposed_provenance_mut(raw)
}

fn non_dispatchable<T>(raw: u64) -> *mut T {
    dispatchable(usize::try_from(raw).expect("a 64-bit target"))
}

/// libplacebo's queue lock: the device's queue lock, taken and left
/// locked until `unlock_queue`.
unsafe extern "C" fn lock_queue(context: *mut c_void, _family: u32, _index: u32) {
    use parking_lot::lock_api::RawMutex;

    // SAFETY: `context` is the device's queue lock (`new`), alive while
    // libplacebo is.
    let lock = unsafe { &*context.cast::<Mutex<()>>() };
    // SAFETY: locking the raw mutex directly pairs with `unlock_queue`.
    unsafe { lock.raw() }.lock();
}

unsafe extern "C" fn unlock_queue(context: *mut c_void, _family: u32, _index: u32) {
    use parking_lot::lock_api::RawMutex;

    // SAFETY: as `lock_queue`.
    let lock = unsafe { &*context.cast::<Mutex<()>>() };
    // SAFETY: libplacebo unlocks only what it locked in `lock_queue`.
    unsafe { lock.raw().unlock() };
}
