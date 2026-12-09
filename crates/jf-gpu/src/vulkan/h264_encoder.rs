//! `H264Encoder`: H.264 encoding with Vulkan Video (PLAN P16.5a, ADR
//! 0046).

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::h264_encode_settings::H264EncodeSettings;
use crate::h264_encode_settings::MAX_KEYFRAME_INTERVAL;
use crate::h264_encode_settings::RateControl;
use crate::vulkan::encode_feedback;
use crate::vulkan::encode_feedback::EncodeFeedback;
use crate::vulkan::encode_limits::EncodeLimits;
use crate::vulkan::encode_parameter_sets;
use crate::vulkan::encode_parameter_sets::EncodeParameterSets;
use crate::vulkan::encode_rate_control::EncodeRateControl;
use crate::vulkan::encode_session_parameters::EncodeSessionParameters;
use crate::vulkan::gpu_buffer::GpuBuffer;
use crate::vulkan::gpu_image;
use crate::vulkan::gpu_image::GpuImage;
use crate::vulkan::gpu_image::ImageSpec;
use crate::vulkan::h264_encode_info::EncodedReference;
use crate::vulkan::h264_encode_info::H264EncodeInfo;
use crate::vulkan::h264_encode_info::PictureSetup;
use crate::vulkan::one_time_commands::OneTimeCommands;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::scaled_frame::EncodeUse;
use crate::vulkan::scaled_frame::FrameSpec;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::std_level;
use crate::vulkan::video_device::Queue;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;
use crate::vulkan::video_session::VideoSession;
use crate::vulkan::vulkan_barrier;
use crate::vulkan::vulkan_barrier::LayoutChange;
use crate::vulkan::vulkan_barrier::Scope;

/// Two DPB slots: the picture being encoded and the one it refers to.
const DPB_SLOTS: u8 = 2;

/// One encoded picture.
#[derive(Debug)]
pub struct EncodedFrame {
    /// Annex B NAL units; an IDR picture starts with the SPS and PPS.
    pub data: Vec<u8>,
    /// An IDR picture: decoding can start here.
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

/// Where the stream stands: the picture order and numbers the next
/// picture continues from.
#[derive(Debug, Clone, Copy, Default)]
struct StreamPosition {
    /// The last picture written, which the next refers to.
    last: Option<EncodedReference>,
    frames_since_idr: u32,
    idr_pic_id: u16,
}

/// Encodes `ScaledFrame`s made for it (`PlaceboStage::new_encoder_frame`)
/// into an H.264 stream as `settings` describe.
pub struct H264Encoder<'device> {
    device: &'device VideoDevice,
    settings: H264EncodeSettings,
    extent: vk::Extent2D,
    queue: Queue,
    /// Fields drop in order: everything using the session goes first.
    parameters: EncodeSessionParameters<'device>,
    feedback: EncodeFeedback<'device>,
    commands: OneTimeCommands<'device>,
    dpb: GpuImage<'device>,
    bitstream: GpuBuffer<'device>,
    session: VideoSession<'device>,
    rate_control: EncodeRateControl,
    profile: VideoProfile<vk::VideoEncodeH264ProfileInfoKHR>,
    header: Vec<u8>,
    position: StreamPosition,
    /// Whether the session was reset and its rate control set.
    started: bool,
}

impl<'device> H264Encoder<'device> {
    /// A High profile encode session for `settings` on `device`'s encode
    /// queue.
    ///
    /// # Errors
    /// The device has no encoder, or cannot encode this size, level, rate
    /// control or quantiser; a Vulkan call fails.
    pub fn new(
        device: &'device VideoDevice,
        settings: &H264EncodeSettings,
    ) -> Result<Self, GpuError> {
        let queue = device
            .encode_queue()
            .ok_or_else(|| GpuError::NotSupported("video encode (no encode queue)".to_owned()))?;
        let profile = VideoProfile::h264_encode(vk::video::STD_VIDEO_H264_PROFILE_IDC_HIGH);
        let limits = EncodeLimits::query(device, &profile)?;
        let size = settings.macroblocks();
        let extent = vk::Extent2D {
            width: size.columns * 16,
            height: size.rows * 16,
        };
        limits.check_extent(extent)?;
        let level_idc = check_settings(settings, &limits)?;
        check_device(&limits)?;
        let session = new_session(device, queue, &profile, &limits, extent)?;
        let sets = EncodeParameterSets::new(settings, level_idc);
        let parameters = EncodeSessionParameters::new(device, &session, &sets)?;
        let header = parameters.header()?;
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
            settings: *settings,
            extent,
            queue,
            parameters,
            feedback: EncodeFeedback::new(device, profile.profile())?,
            commands: OneTimeCommands::new(device, queue)?,
            dpb,
            bitstream,
            session,
            rate_control: EncodeRateControl::new(settings),
            profile,
            header,
            position: StreamPosition::default(),
            started: false,
        })
    }

    /// The settings the stream follows.
    #[must_use]
    pub fn settings(&self) -> &H264EncodeSettings {
        &self.settings
    }

    /// The SPS and PPS (Annex B), as every keyframe repeats them.
    #[must_use]
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    /// The image spec of a frame this encoder takes.
    pub(crate) fn frame_spec(&self) -> FrameSpec<'_> {
        FrameSpec {
            extent: self.extent,
            visible: vk::Extent2D {
                width: self.settings.width,
                height: self.settings.height,
            },
            encode: Some(EncodeUse {
                profiles: self.profile.list(),
                family: self.queue.family,
            }),
        }
    }

    /// Encodes the picture rendered into `frame` (made for this encoder)
    /// as `kind` allows; waits for the GPU. After a failure the next
    /// picture continues from the last one written.
    ///
    /// # Errors
    /// `frame` was not made for this encoder or holds no picture, or a
    /// Vulkan call fails.
    pub fn encode(
        &mut self,
        frame: &mut ScaledFrame<'_>,
        kind: PictureKind,
    ) -> Result<EncodedFrame, GpuError> {
        use vulkanalia::vk::Handle;

        if !frame.is_ready()
            || frame.extent() != self.extent
            || frame.visible().width != self.settings.width
            || frame.visible().height != self.settings.height
            || frame.image().view().is_null()
        {
            return Err(GpuError::InvalidPicture(
                "a frame not made for this encoder, or without a picture".to_owned(),
            ));
        }
        let (setup, position) = self.next_picture(kind);
        let info = H264EncodeInfo::new(&setup);
        let command_buffer = self.commands.begin()?;
        self.record(command_buffer, frame, &info);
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
        let idr = setup.current.idr;
        let mut data = Vec::with_capacity(range.size + self.header.len());
        if idr {
            data.extend_from_slice(&self.header);
        }
        // SAFETY: the encode was waited for and its writes made visible
        // to the host (the barrier after it).
        let bytes = unsafe { self.bitstream.bytes() };
        data.extend_from_slice(&bytes[range.offset..range.offset + range.size]);
        self.position = StreamPosition {
            last: Some(setup.current),
            ..position
        };
        Ok(EncodedFrame {
            data,
            keyframe: idr,
        })
    }

    /// The next picture's numbers and slots, and the stream position
    /// once it is written.
    fn next_picture(&self, kind: PictureKind) -> (PictureSetup, StreamPosition) {
        let mut position = self.position;
        let interval_up = position.frames_since_idr >= self.settings.keyframe_interval;
        let reference = match position.last {
            Some(last) if kind == PictureKind::Any && !interval_up => Some(last),
            _ => None,
        };
        let max_frame_num = 1_u32 << (4 + encode_parameter_sets::LOG2_MAX_FRAME_NUM_MINUS4);
        let current = match reference {
            None => {
                if position.last.is_some() {
                    position.idr_pic_id = position.idr_pic_id.wrapping_add(1);
                }
                position.frames_since_idr = 0;
                EncodedReference {
                    slot: 0,
                    frame_num: 0,
                    order: 0,
                    idr: true,
                }
            }
            Some(last) => EncodedReference {
                slot: (last.slot + 1) % DPB_SLOTS,
                frame_num: (last.frame_num + 1) % max_frame_num,
                // Picture order count type 2: twice the decode order
                // (below 2^17: the interval is bounded).
                order: i32::try_from(position.frames_since_idr * 2)
                    .expect("a bounded keyframe interval"),
                idr: false,
            },
        };
        position.frames_since_idr += 1;
        let constant_qp = match self.settings.rate_control {
            RateControl::ConstantQuantiser { qp } => i32::from(qp),
            _ => 0,
        };
        let setup = PictureSetup {
            current,
            reference,
            idr_pic_id: position.idr_pic_id,
            constant_qp,
            extent: self.extent,
            dpb_view: self.dpb.view(),
        };
        (setup, position)
    }

    fn record(
        &self,
        command_buffer: vk::CommandBuffer,
        frame: &ScaledFrame<'_>,
        info: &H264EncodeInfo,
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
            video_session_parameters: self.parameters.handle(),
            reference_slot_count: u32::try_from(begin_slots.len()).expect("two slots"),
            reference_slots: begin_slots.as_ptr(),
            ..Default::default()
        };
        let reset = vk::VideoCodingControlInfoKHR {
            next: (&raw const *rate_control).cast(),
            flags: vk::VideoCodingControlFlagsKHR::RESET
                | vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL,
            ..Default::default()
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
    /// waited for on the host), and the DPB laid out on first use.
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
        if !self.started {
            barriers.push(vulkan_barrier::layout(
                self.dpb.image(),
                LayoutChange {
                    old: vk::ImageLayout::UNDEFINED,
                    new: vk::ImageLayout::VIDEO_ENCODE_DPB_KHR,
                },
                Scope::NONE,
                Scope {
                    stage: vk::PipelineStageFlags2::VIDEO_ENCODE_KHR,
                    access: vk::AccessFlags2::VIDEO_ENCODE_READ_KHR
                        | vk::AccessFlags2::VIDEO_ENCODE_WRITE_KHR,
                },
            ));
        }
        barriers
    }
}

/// Checks the settings against the device; the stream's `level_idc`.
fn check_settings(settings: &H264EncodeSettings, limits: &EncodeLimits) -> Result<u8, GpuError> {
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
    let level_idc = settings
        .level_idc()
        .ok_or_else(|| GpuError::NotSupported("a stream beyond H.264 level 5.2".to_owned()))?;
    if std_level::h264_idc(level_idc).0 > limits.h264.max_level_idc.0 {
        return Err(GpuError::NotSupported(format!(
            "H.264 level {}.{} (beyond the device's)",
            level_idc / 10,
            level_idc % 10
        )));
    }
    Ok(level_idc)
}

/// Fails unless the device takes the rate control mode, bitrate or
/// quantiser.
fn check_rate_control(
    settings: &H264EncodeSettings,
    limits: &EncodeLimits,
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
            let (min, max) = (limits.h264.min_qp, limits.h264.max_qp);
            if !(min..=max).contains(&i32::from(qp)) {
                return Err(GpuError::NotSupported(format!(
                    "quantiser {qp} (the device takes {min} to {max})"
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

/// Fails unless the device has what every encode uses: a P picture
/// reference and the feedback the encoder reads.
fn check_device(limits: &EncodeLimits) -> Result<(), GpuError> {
    if limits.h264.max_p_picture_l0_reference_count < 1 {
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

fn new_session<'device>(
    device: &'device VideoDevice,
    queue: Queue,
    profile: &VideoProfile<vk::VideoEncodeH264ProfileInfoKHR>,
    limits: &EncodeLimits,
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
