//! `Av1Encoder`: AV1 (Main, 8-bit) encoding with Vulkan Video
//! (P16.9c, ADR 0056).

use vulkanalia::vk;

use crate::av1_level;
use crate::codec_profile::VideoCodec;
use crate::encode_settings::EncodeSettings;
use crate::encode_settings::RateControl;
use crate::gpu_error::GpuError;
use crate::vulkan::av1_encode_info::Av1EncodeInfo;
use crate::vulkan::av1_encode_info::Av1FrameSetup;
use crate::vulkan::av1_encode_info::Av1Reference;
use crate::vulkan::av1_encode_info::REFERENCE_SLOTS;
use crate::vulkan::av1_sequence_header::Av1SequenceHeader;
use crate::vulkan::encode_limits::AV1_Q_INDEX_PER_QP;
use crate::vulkan::encode_limits::EncodeLimits;
use crate::vulkan::encode_rate_control::EncodeRateControl;
use crate::vulkan::encode_session;
use crate::vulkan::encode_session::DPB_SLOTS;
use crate::vulkan::encode_session::EncodeSession;
use crate::vulkan::encode_session::EncodedFrame;
use crate::vulkan::encode_session::PictureKind;
use crate::vulkan::encode_session_parameters::EncodeSessionParameters;
use crate::vulkan::encode_session_parameters::ParameterSets;
use crate::vulkan::frame_alignment;
use crate::vulkan::scaled_frame::EncodeUse;
use crate::vulkan::scaled_frame::FrameSpec;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// The AV1 encode capabilities.
type Av1Limits = EncodeLimits<vk::VideoEncodeAV1CapabilitiesKHR>;

/// Where the stream stands: the frame the next refers to, the order
/// hints AV1's reference slots hold, and how far the last key frame is.
#[derive(Debug, Clone, Copy, Default)]
struct StreamPosition {
    last: Option<Av1Reference>,
    slot_order_hints: [u8; REFERENCE_SLOTS],
    frames_since_key: u32,
}

/// Encodes `ScaledFrame`s made for it (`PlaceboStage::new_av1_frame`)
/// into an AV1 stream as `settings` describe.
pub struct Av1Encoder<'device> {
    settings: EncodeSettings,
    seq_level_idx: u8,
    /// The reference name inter frames use (0 for LAST_FRAME, …).
    reference_name: usize,
    /// Fields drop in order: the parameters before the session.
    parameters: EncodeSessionParameters<'device>,
    session: EncodeSession<'device>,
    profile: VideoProfile<vk::VideoEncodeAV1ProfileInfoKHR>,
    header: Vec<u8>,
    /// The encode quality levels the device offers (at least 1).
    quality_levels: u32,
    position: StreamPosition,
}

impl<'device> Av1Encoder<'device> {
    /// A temporal delimiter OBU (type 2, with an empty size field): each
    /// temporal unit of a low overhead stream starts with one.
    pub const TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];

    /// A Main profile encode session for `settings` on `device`'s encode
    /// queue.
    ///
    /// # Errors
    /// The device has no AV1 encoder, or cannot encode this size, level,
    /// rate control or quantiser; a Vulkan call fails.
    pub fn new(device: &'device VideoDevice, settings: &EncodeSettings) -> Result<Self, GpuError> {
        encode_session::encode_queue(device)?;
        let profile = VideoProfile::av1_encode();
        let limits = Av1Limits::query(device, &profile)?;
        let extent = check_alignment(settings, &limits)?;
        limits.check_extent(extent)?;
        encode_session::check_settings(settings, &limits)?;
        let seq_level_idx = check_level(settings, &limits)?;
        let reference_name = reference_name(&limits)?;
        let rate_control = EncodeRateControl::new(settings, VideoCodec::Av1);
        let session = EncodeSession::new(
            device,
            &profile,
            &limits,
            extent,
            rate_control,
            settings.quality_level,
        )?;
        let header = Av1SequenceHeader::new(settings, seq_level_idx);
        let parameters = EncodeSessionParameters::new(
            device,
            session.session(),
            ParameterSets::Av1(&header),
            settings.quality_level,
        )?;
        let header = parameters.header()?;
        Ok(Self {
            settings: *settings,
            seq_level_idx,
            reference_name,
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

    /// The stream's `seq_level_idx`, for codec strings
    /// (`av01.0.08M.08`).
    #[must_use]
    pub fn seq_level_idx(&self) -> u8 {
        self.seq_level_idx
    }

    /// The sequence header OBU, as every key frame repeats it.
    #[must_use]
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    /// The image spec of a frame this encoder takes.
    pub(crate) fn frame_spec(&self) -> FrameSpec<'_> {
        FrameSpec {
            extent: self.session.extent(),
            visible: self.session.extent(),
            encode: Some(EncodeUse {
                profiles: self.profile.list(),
                family: self.session.queue().family,
            }),
        }
    }

    /// Encodes the picture rendered into `frame` (made for this encoder)
    /// as `kind` allows, as one temporal unit (a temporal delimiter, the
    /// sequence header before a key frame, the frame's OBUs); waits for
    /// the GPU. After a failure the next frame continues from the last
    /// one written.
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
            || frame.visible() != self.session.extent()
            || frame.image().view().is_null()
        {
            return Err(GpuError::InvalidPicture(
                "a frame not made for this encoder, or without a picture".to_owned(),
            ));
        }
        let (setup, position) = self.next_frame(kind);
        let info = Av1EncodeInfo::new(&setup);
        let written = self
            .session
            .encode(frame, self.parameters.handle(), &info)?;
        let key = setup.current.key;
        let mut data =
            Vec::with_capacity(Self::TEMPORAL_DELIMITER.len() + self.header.len() + written.len());
        data.extend_from_slice(&Self::TEMPORAL_DELIMITER);
        if key {
            data.extend_from_slice(&self.header);
        }
        data.extend_from_slice(&written);
        self.position = position;
        Ok(EncodedFrame {
            data,
            keyframe: key,
        })
    }

    /// The next frame's slots and order hints, and the stream position
    /// once it is written.
    fn next_frame(&self, kind: PictureKind) -> (Av1FrameSetup, StreamPosition) {
        let mut position = self.position;
        let interval_up = position.frames_since_key >= self.settings.keyframe_interval;
        let reference = match position.last {
            Some(last) if kind == PictureKind::Any && !interval_up => Some(last),
            _ => None,
        };
        if reference.is_none() {
            position.frames_since_key = 0;
        }
        let order_hint = u8::try_from(position.frames_since_key % 256).expect("below 256");
        let current = match reference {
            None => Av1Reference {
                slot: 0,
                order_hint,
                key: true,
            },
            Some(last) => Av1Reference {
                slot: (last.slot + 1) % DPB_SLOTS,
                order_hint,
                key: false,
            },
        };
        let constant_q_index = match self.settings.rate_control {
            RateControl::ConstantQuantiser { qp } => u32::from(qp) * AV1_Q_INDEX_PER_QP,
            _ => 0,
        };
        let setup = Av1FrameSetup {
            current,
            reference,
            reference_name: self.reference_name,
            slot_order_hints: position.slot_order_hints,
            constant_q_index,
            extent: self.session.extent(),
            dpb_view: self.session.dpb_view(),
        };
        // What the frame's refresh leaves in AV1's reference slots.
        if current.key {
            position.slot_order_hints = [order_hint; REFERENCE_SLOTS];
        } else {
            position.slot_order_hints[usize::from(current.slot)] = order_hint;
        }
        position.frames_since_key += 1;
        position.last = Some(current);
        (setup, position)
    }
}

/// The picture size as the frame size, if the device codes frames of
/// it: devices code whole blocks of their alignment (RADV: 64x16), and
/// AV1 has no window to crop the rest (its render size is a display
/// hint decoders do not crop to).
fn check_alignment(
    settings: &EncodeSettings,
    limits: &Av1Limits,
) -> Result<vk::Extent2D, GpuError> {
    let alignment = limits.codec.coded_picture_alignment;
    let granularity = limits.encode.encode_input_picture_granularity;
    let step = frame_alignment::av1(alignment, granularity);
    if !settings.width.is_multiple_of(step.width) || !settings.height.is_multiple_of(step.height) {
        return Err(GpuError::NotSupported(format!(
            "AV1 frames of {}x{} (the device codes whole {}x{} blocks from input in {}x{} \
             steps)",
            settings.width,
            settings.height,
            alignment.width,
            alignment.height,
            granularity.width,
            granularity.height
        )));
    }
    Ok(vk::Extent2D {
        width: settings.width,
        height: settings.height,
    })
}

/// The lowest reference name the device takes for single reference
/// prediction (0 for LAST_FRAME).
fn reference_name(limits: &Av1Limits) -> Result<usize, GpuError> {
    let mask = limits.codec.single_reference_name_mask;
    let name = usize::try_from(mask.trailing_zeros()).unwrap_or(usize::MAX);
    if name >= vk::MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR {
        return Err(GpuError::NotSupported(
            "an AV1 encoder without single reference prediction".to_owned(),
        ));
    }
    Ok(name)
}

/// The stream's `seq_level_idx`, if the device encodes it.
fn check_level(settings: &EncodeSettings, limits: &Av1Limits) -> Result<u8, GpuError> {
    let seq_level_idx = av1_level::seq_level_idx(settings)
        .ok_or_else(|| GpuError::NotSupported("a stream beyond AV1 level 6.3".to_owned()))?;
    if i32::from(seq_level_idx) > limits.codec.max_level.0 {
        return Err(GpuError::NotSupported(format!(
            "AV1 level {}.{} (beyond the device's)",
            seq_level_idx / 4 + 2,
            seq_level_idx % 4
        )));
    }
    Ok(seq_level_idx)
}
