//! `EncodeSession`: what every Vulkan Video encoder (H.264, HEVC) shares:
//! the session, its DPB image, the bitstream buffer and feedback query,
//! rate control, and recording one picture's encode.

use vulkanalia::vk;

use crate::encode_settings::EncodeSettings;
use crate::encode_settings::MAX_KEYFRAME_INTERVAL;
use crate::encode_settings::RateControl;
use crate::gpu_error::GpuError;
use crate::vulkan::encode_feedback;
use crate::vulkan::encode_feedback::EncodeFeedback;
use crate::vulkan::encode_limits::CodecCapabilities;
use crate::vulkan::encode_limits::EncodeLimits;
use crate::vulkan::encode_rate_control::EncodeRateControl;
use crate::vulkan::gpu_buffer::GpuBuffer;
use crate::vulkan::gpu_image;
use crate::vulkan::gpu_image::GpuImage;
use crate::vulkan::gpu_image::ImageSpec;
use crate::vulkan::one_time_commands::OneTimeCommands;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::video_device::Queue;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;
use crate::vulkan::video_session::VideoSession;
use crate::vulkan::vulkan_barrier;
use crate::vulkan::vulkan_barrier::LayoutChange;
use crate::vulkan::vulkan_barrier::Scope;

/// Two DPB slots: the picture being encoded and the one it refers to.
pub(crate) const DPB_SLOTS: u8 = 2;

/// One encoded picture.
#[derive(Debug)]
pub struct EncodedFrame {
    /// Annex B NAL units; a keyframe starts with the parameter sets.
    pub data: Vec<u8>,
    /// A keyframe (IDR picture): decoding can start here.
    pub keyframe: bool,
}

/// What kind of picture an encode may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    /// A keyframe (IDR picture), as at the start of a segment.
    Keyframe,
    /// A P picture, or a keyframe when the interval is up.
    Any,
}

/// A codec's structures for encoding one picture.
pub(crate) trait PictureEncodeInfo {
    /// The slots `vkCmdBeginVideoCodingKHR` names: the setup slot (not
    /// yet active), then the reference, if any.
    fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR];

    /// The encode command's info, writing into `buffer` (up to `range`
    /// bytes) from the picture `source`; valid while `self` lives.
    fn encode_info(
        &self,
        buffer: vk::Buffer,
        range: vk::DeviceSize,
        source: vk::VideoPictureResourceInfoKHR,
    ) -> vk::VideoEncodeInfoKHR;
}

/// An encode session of a fixed coded size on the device's encode queue.
pub(crate) struct EncodeSession<'device> {
    device: &'device VideoDevice,
    queue: Queue,
    extent: vk::Extent2D,
    /// Fields drop in order: everything using the session goes first.
    feedback: EncodeFeedback<'device>,
    commands: OneTimeCommands<'device>,
    dpb: GpuImage<'device>,
    bitstream: GpuBuffer<'device>,
    session: VideoSession<'device>,
    rate_control: EncodeRateControl,
    /// Set with the rate control on the first encode (0: the default).
    quality_level: u32,
    /// Whether the session was reset and its rate control set.
    started: bool,
}

impl<'device> EncodeSession<'device> {
    /// A session for `profile` (NV12) of the coded size `extent`, rate
    /// controlled as `rate_control` says, at `quality_level`.
    pub(crate) fn new<P, C: CodecCapabilities>(
        device: &'device VideoDevice,
        profile: &VideoProfile<P>,
        limits: &EncodeLimits<C>,
        extent: vk::Extent2D,
        rate_control: EncodeRateControl,
        quality_level: u32,
    ) -> Result<Self, GpuError> {
        let queue = encode_queue(device)?;
        let session = new_session(device, queue, profile, limits, extent)?;
        let dpb = GpuImage::new(
            device,
            &ImageSpec {
                format: PictureFormat::Nv12,
                extent,
                layers: u32::from(DPB_SLOTS),
                usage: vk::ImageUsageFlags::VIDEO_ENCODE_DPB_KHR,
                flags: vk::ImageCreateFlags::empty(),
                families: &[queue.family],
                profiles: Some(profile.list()),
                view_usage: Some(vk::ImageUsageFlags::VIDEO_ENCODE_DPB_KHR),
            },
        )?;
        // Generous: three bytes per luma sample holds even a nearly
        // lossless picture. The whole buffer is the encode's range, which
        // must be a multiple of the device's size alignment.
        let alignment = usize::try_from(limits.capabilities.min_bitstream_buffer_size_alignment)
            .unwrap_or(1)
            .max(1);
        let size = (extent.width as usize * extent.height as usize * 3)
            .next_multiple_of(4096)
            .next_multiple_of(alignment);
        let bitstream = GpuBuffer::new_mapped(
            device,
            size,
            vk::BufferUsageFlags::VIDEO_ENCODE_DST_KHR,
            Some(profile.list()),
        )?;
        Ok(Self {
            device,
            queue,
            extent,
            feedback: EncodeFeedback::new(device, profile.profile())?,
            commands: OneTimeCommands::new(device, queue)?,
            dpb,
            bitstream,
            session,
            rate_control,
            quality_level,
            started: false,
        })
    }

    pub(crate) fn session(&self) -> &VideoSession<'device> {
        &self.session
    }

    pub(crate) fn queue(&self) -> Queue {
        self.queue
    }

    /// The coded size.
    pub(crate) fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    /// The DPB image's array view.
    pub(crate) fn dpb_view(&self) -> vk::ImageView {
        self.dpb.view()
    }

    /// Encodes the picture in `frame` as `info` describes, with the
    /// session `parameters`; waits for the GPU and returns the bytes
    /// written.
    pub(crate) fn encode(
        &mut self,
        frame: &mut ScaledFrame<'_>,
        parameters: vk::VideoSessionParametersKHR,
        info: &impl PictureEncodeInfo,
    ) -> Result<Vec<u8>, GpuError> {
        let command_buffer = self.commands.begin()?;
        self.record(command_buffer, frame, parameters, info);
        // After a failed submit the layout is unknown: the frame is lost.
        let submitted = self.commands.submit_and_wait();
        frame.set_held(
            submitted
                .is_ok()
                .then_some(vk::ImageLayout::VIDEO_ENCODE_SRC_KHR),
        );
        submitted?;
        self.started = true;
        let range = self.feedback.result()?;
        if range.offset + range.size > self.bitstream.size() {
            return Err(GpuError::Vulkan {
                call: "vkCmdEncodeVideoKHR",
                code: format!("{} bytes at {} past the buffer", range.size, range.offset),
            });
        }
        // SAFETY: the encode was waited for and its writes made visible
        // to the host (the barrier after it).
        let bytes = unsafe { self.bitstream.bytes() };
        Ok(bytes[range.offset..range.offset + range.size].to_vec())
    }

    fn record(
        &self,
        command_buffer: vk::CommandBuffer,
        frame: &ScaledFrame<'_>,
        parameters: vk::VideoSessionParametersKHR,
        info: &impl PictureEncodeInfo,
    ) {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::DeviceV1_3;
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoEncodeQueueExtensionDeviceCommands;
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let barriers = self.barriers(frame);
        let rate_control = self.rate_control.info();
        let begin_slots = info.begin_slots();
        let begin = vk::VideoBeginCodingInfoKHR {
            next: if self.started {
                (&raw const *rate_control).cast()
            } else {
                std::ptr::null()
            },
            video_session: self.session.session(),
            video_session_parameters: parameters,
            reference_slot_count: u32::try_from(begin_slots.len()).expect("two slots"),
            reference_slots: begin_slots.as_ptr(),
            ..Default::default()
        };
        let quality = vk::VideoEncodeQualityLevelInfoKHR {
            next: (&raw const *rate_control).cast(),
            quality_level: self.quality_level,
            ..Default::default()
        };
        // The level is set with the reset, as the session's parameters
        // were made for it; level 0 is what a reset leaves.
        let reset = if self.quality_level == 0 {
            vk::VideoCodingControlInfoKHR {
                next: (&raw const *rate_control).cast(),
                flags: vk::VideoCodingControlFlagsKHR::RESET
                    | vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL,
                ..Default::default()
            }
        } else {
            vk::VideoCodingControlInfoKHR {
                next: (&raw const quality).cast(),
                flags: vk::VideoCodingControlFlagsKHR::RESET
                    | vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL
                    | vk::VideoCodingControlFlagsKHR::ENCODE_QUALITY_LEVEL,
                ..Default::default()
            }
        };
        let source = vk::VideoPictureResourceInfoKHR {
            coded_extent: self.extent,
            base_array_layer: 0,
            image_view_binding: frame.image().view(),
            ..Default::default()
        };
        let range = self.bitstream.size() as vk::DeviceSize;
        let encode = info.encode_info(self.bitstream.buffer(), range, source);
        let to_host = [vk::MemoryBarrier2::builder()
            .src_stage_mask(vk::PipelineStageFlags2::VIDEO_ENCODE_KHR)
            .src_access_mask(vk::AccessFlags2::VIDEO_ENCODE_WRITE_KHR)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)];
        let pool = self.feedback.pool();
        let raw = self.device.device();
        // SAFETY: the buffer is recording on the encode queue; `info`,
        // the rate control chain and `frame` outlive the recording and
        // the wait after it; slot indexes are below the session's two;
        // the barriers lay the images out for video encode.
        unsafe {
            raw.cmd_reset_query_pool(command_buffer, pool, 0, 1);
            raw.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::builder().image_memory_barriers(&barriers),
            );
            raw.cmd_begin_video_coding_khr(command_buffer, &begin);
            if !self.started {
                raw.cmd_control_video_coding_khr(command_buffer, &reset);
            }
            raw.cmd_begin_query(command_buffer, pool, 0, vk::QueryControlFlags::empty());
            raw.cmd_encode_video_khr(command_buffer, &encode);
            raw.cmd_end_query(command_buffer, pool, 0);
            raw.cmd_end_video_coding_khr(command_buffer, &vk::VideoEndCodingInfoKHR::default());
            raw.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::builder().memory_barriers(&to_host),
            );
        }
    }

    /// The source picture into the encode layout (libplacebo's work was
    /// waited for on the host), and the DPB laid out on first use and
    /// its last writes made visible after.
    fn barriers(&self, frame: &ScaledFrame<'_>) -> Vec<vk::ImageMemoryBarrier2> {
        let read = Scope {
            stage: vk::PipelineStageFlags2::VIDEO_ENCODE_KHR,
            access: vk::AccessFlags2::VIDEO_ENCODE_READ_KHR,
        };
        let mut barriers = vec![vulkan_barrier::layout(
            frame.image().image(),
            LayoutChange {
                old: frame.layout(),
                new: vk::ImageLayout::VIDEO_ENCODE_SRC_KHR,
            },
            Scope::NONE,
            read,
        )];
        let dpb_access = Scope {
            stage: vk::PipelineStageFlags2::VIDEO_ENCODE_KHR,
            access: vk::AccessFlags2::VIDEO_ENCODE_READ_KHR
                | vk::AccessFlags2::VIDEO_ENCODE_WRITE_KHR,
        };
        // The last encode's reconstruction made visible to this one: a
        // host wait between submissions orders them but makes no device
        // write visible to the next device read.
        let (old, previous) = if self.started {
            (vk::ImageLayout::VIDEO_ENCODE_DPB_KHR, dpb_access)
        } else {
            (vk::ImageLayout::UNDEFINED, Scope::NONE)
        };
        barriers.push(vulkan_barrier::layout(
            self.dpb.image(),
            LayoutChange {
                old,
                new: vk::ImageLayout::VIDEO_ENCODE_DPB_KHR,
            },
            previous,
            dpb_access,
        ));
        barriers
    }
}

/// The device's encode queue.
pub(crate) fn encode_queue(device: &VideoDevice) -> Result<Queue, GpuError> {
    device
        .encode_queue()
        .ok_or_else(|| GpuError::NotSupported("video encode (no encode queue)".to_owned()))
}

/// Fails unless the device takes `settings` (size, frame rate, keyframe
/// interval, rate control) and has what every encode uses: a P picture
/// reference and the feedback the session reads. The level is the
/// codec's to check.
pub(crate) fn check_settings<C: CodecCapabilities>(
    settings: &EncodeSettings,
    limits: &EncodeLimits<C>,
) -> Result<(), GpuError> {
    if settings.width == 0
        || settings.height == 0
        || !settings.width.is_multiple_of(2)
        || !settings.height.is_multiple_of(2)
        || settings.frame_rate.numerator == 0
        || settings.frame_rate.denominator == 0
        || !(1..=MAX_KEYFRAME_INTERVAL).contains(&settings.keyframe_interval)
    {
        return Err(GpuError::NotSupported(format!(
            "an encode of {}x{} at {}/{} frames per second, a keyframe every {}",
            settings.width,
            settings.height,
            settings.frame_rate.numerator,
            settings.frame_rate.denominator,
            settings.keyframe_interval
        )));
    }
    check_rate_control(settings, limits)?;
    if settings.quality_level >= limits.encode.max_quality_levels.max(1) {
        return Err(GpuError::NotSupported(format!(
            "encode quality level {} (the device has {})",
            settings.quality_level, limits.encode.max_quality_levels
        )));
    }
    let rate_controlled = !matches!(settings.rate_control, RateControl::ConstantQuantiser { .. });
    if rate_controlled && limits.codec.requires_gop_remaining_frames() {
        return Err(GpuError::NotSupported(
            "rate control needing the frames left in each GOP".to_owned(),
        ));
    }
    if limits.codec.p_picture_references() < 1 {
        return Err(GpuError::NotSupported(
            "an encoder without P picture references".to_owned(),
        ));
    }
    if !limits
        .encode
        .supported_encode_feedback_flags
        .contains(encode_feedback::FLAGS)
    {
        return Err(GpuError::NotSupported(
            "an encoder without bitstream offset and size feedback".to_owned(),
        ));
    }
    Ok(())
}

/// Fails unless the device takes the rate control mode, bitrate or
/// quantiser.
fn check_rate_control<C: CodecCapabilities>(
    settings: &EncodeSettings,
    limits: &EncodeLimits<C>,
) -> Result<(), GpuError> {
    let (mode, bitrate) = match settings.rate_control {
        RateControl::ConstantBitrate { bits_per_second } => {
            (vk::VideoEncodeRateControlModeFlagsKHR::CBR, bits_per_second)
        }
        RateControl::VariableBitrate {
            average_bits_per_second,
            max_bits_per_second,
        } => {
            if max_bits_per_second < average_bits_per_second {
                return Err(GpuError::NotSupported(format!(
                    "a maximum bitrate ({max_bits_per_second}) below the average \
                     ({average_bits_per_second})"
                )));
            }
            (
                vk::VideoEncodeRateControlModeFlagsKHR::VBR,
                max_bits_per_second,
            )
        }
        RateControl::ConstantQuantiser { qp } => {
            let quantisers = limits.codec.quantisers();
            if !quantisers.contains(&i32::from(qp)) {
                return Err(GpuError::NotSupported(format!(
                    "quantiser {qp} (the device takes {} to {})",
                    quantisers.start(),
                    quantisers.end()
                )));
            }
            (vk::VideoEncodeRateControlModeFlagsKHR::DISABLED, 0)
        }
    };
    let average = match settings.rate_control {
        RateControl::ConstantBitrate { bits_per_second } => bits_per_second,
        RateControl::VariableBitrate {
            average_bits_per_second,
            ..
        } => average_bits_per_second,
        RateControl::ConstantQuantiser { .. } => 1,
    };
    if average == 0 {
        return Err(GpuError::NotSupported("a bitrate of 0".to_owned()));
    }
    if !limits.encode.rate_control_modes.contains(mode) {
        return Err(GpuError::NotSupported(format!("rate control {mode:?}")));
    }
    if bitrate > limits.encode.max_bitrate {
        return Err(GpuError::NotSupported(format!(
            "{bitrate} bit/s (at most {})",
            limits.encode.max_bitrate
        )));
    }
    Ok(())
}

fn new_session<'device, P, C>(
    device: &'device VideoDevice,
    queue: Queue,
    profile: &VideoProfile<P>,
    limits: &EncodeLimits<C>,
    extent: vk::Extent2D,
) -> Result<VideoSession<'device>, GpuError> {
    use vulkanalia::vk::HasBuilder;

    let capabilities = &limits.capabilities;
    if capabilities.max_dpb_slots < u32::from(DPB_SLOTS)
        || capabilities.max_active_reference_pictures < 1
    {
        return Err(GpuError::NotSupported(
            "an encoder without two DPB slots and a reference".to_owned(),
        ));
    }
    let info = vk::VideoSessionCreateInfoKHR::builder()
        .queue_family_index(queue.family)
        .video_profile(profile.profile())
        .picture_format(gpu_image::NV12)
        .max_coded_extent(extent)
        .reference_picture_format(gpu_image::NV12)
        .max_dpb_slots(u32::from(DPB_SLOTS))
        .max_active_reference_pictures(1)
        .std_header_version(&capabilities.std_header_version);
    VideoSession::new(device, &info)
}
