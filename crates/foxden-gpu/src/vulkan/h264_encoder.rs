//! `H264Encoder`: H.264 encoding with Vulkan Video (P16.5a, ADR
//! 0046).

use vulkanalia::vk;

use crate::codec_profile::VideoCodec;
use crate::encode_settings::EncodeSettings;
use crate::encode_settings::RateControl;
use crate::gpu_error::GpuError;
use crate::h264_level;
use crate::vulkan::encode_limits::EncodeLimits;
use crate::vulkan::encode_rate_control::EncodeRateControl;
use crate::vulkan::encode_session;
use crate::vulkan::encode_session::DPB_SLOTS;
use crate::vulkan::encode_session::EncodeSession;
use crate::vulkan::encode_session::EncodedFrame;
use crate::vulkan::encode_session::PictureKind;
use crate::vulkan::encode_session_parameters::EncodeSessionParameters;
use crate::vulkan::encode_session_parameters::ParameterSets;
use crate::vulkan::h264_encode_info::EncodedReference;
use crate::vulkan::h264_encode_info::H264EncodeInfo;
use crate::vulkan::h264_encode_info::PictureSetup;
use crate::vulkan::h264_parameter_sets;
use crate::vulkan::h264_parameter_sets::H264ParameterSets;
use crate::vulkan::scaled_frame::EncodeUse;
use crate::vulkan::scaled_frame::FrameSpec;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::std_level;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// The H.264 encode capabilities.
type H264Limits = EncodeLimits<vk::VideoEncodeH264CapabilitiesKHR>;

/// Where the stream stands: the picture order and numbers the next
/// picture continues from.
#[derive(Debug, Clone, Copy, Default)]
struct StreamPosition {
    /// The last picture written, which the next refers to.
    last: Option<EncodedReference>,
    frames_since_idr: u32,
    idr_pic_id: u16,
}

/// Encodes `ScaledFrame`s made for it (`PlaceboStage::new_h264_frame`)
/// into an H.264 stream as `settings` describe.
pub struct H264Encoder<'device> {
    settings: EncodeSettings,
    /// Fields drop in order: the parameters before the session.
    parameters: EncodeSessionParameters<'device>,
    session: EncodeSession<'device>,
    profile: VideoProfile<vk::VideoEncodeH264ProfileInfoKHR>,
    header: Vec<u8>,
    /// The encode quality levels the device offers (at least 1).
    quality_levels: u32,
    position: StreamPosition,
}

impl<'device> H264Encoder<'device> {
    /// A High profile encode session for `settings` on `device`'s encode
    /// queue.
    ///
    /// # Errors
    /// The device has no encoder, or cannot encode this size, level, rate
    /// control or quantiser; a Vulkan call fails.
    pub fn new(device: &'device VideoDevice, settings: &EncodeSettings) -> Result<Self, GpuError> {
        encode_session::encode_queue(device)?;
        let profile = VideoProfile::h264_encode(vk::video::STD_VIDEO_H264_PROFILE_IDC_HIGH);
        let limits = H264Limits::query(device, &profile)?;
        let size = settings.macroblocks();
        let extent = vk::Extent2D {
            width: size.columns * 16,
            height: size.rows * 16,
        };
        limits.check_extent(extent)?;
        encode_session::check_settings(settings, &limits)?;
        let level_idc = check_level(settings, &limits)?;
        let rate_control = EncodeRateControl::new(settings, VideoCodec::H264);
        let session = EncodeSession::new(
            device,
            &profile,
            &limits,
            extent,
            rate_control,
            settings.quality_level,
        )?;
        let sets = H264ParameterSets::new(settings, level_idc);
        let parameters = EncodeSessionParameters::new(
            device,
            session.session(),
            ParameterSets::H264(&sets),
            settings.quality_level,
        )?;
        let header = parameters.header()?;
        Ok(Self {
            settings: *settings,
            parameters,
            session,
            profile,
            header,
            quality_levels: limits.encode.max_quality_levels.max(1),
            position: StreamPosition::default(),
        })
    }

    /// The encode quality levels the device offers: settings may ask
    /// for 0 up to one below this.
    #[must_use]
    pub fn quality_levels(&self) -> u32 {
        self.quality_levels
    }

    /// The settings the stream follows.
    #[must_use]
    pub fn settings(&self) -> &EncodeSettings {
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
            extent: self.session.extent(),
            visible: vk::Extent2D {
                width: self.settings.width,
                height: self.settings.height,
            },
            encode: Some(EncodeUse {
                profiles: self.profile.list(),
                family: self.session.queue().family,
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
            || frame.extent() != self.session.extent()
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
        let written = self
            .session
            .encode(frame, self.parameters.handle(), &info)?;
        let idr = setup.current.idr;
        let mut data = Vec::with_capacity(written.len() + self.header.len());
        if idr {
            data.extend_from_slice(&self.header);
        }
        data.extend_from_slice(&written);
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
        let max_frame_num = 1_u32 << (4 + h264_parameter_sets::LOG2_MAX_FRAME_NUM_MINUS4);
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
            extent: self.session.extent(),
            dpb_view: self.session.dpb_view(),
        };
        (setup, position)
    }
}

/// The stream's `level_idc`, if the device encodes it.
fn check_level(settings: &EncodeSettings, limits: &H264Limits) -> Result<u8, GpuError> {
    let level_idc = h264_level::level_idc(settings)
        .ok_or_else(|| GpuError::NotSupported("a stream beyond H.264 level 5.2".to_owned()))?;
    if std_level::h264_idc(level_idc).0 > limits.codec.max_level_idc.0 {
        return Err(GpuError::NotSupported(format!(
            "H.264 level {}.{} (beyond the device's)",
            level_idc / 10,
            level_idc % 10
        )));
    }
    Ok(level_idc)
}
