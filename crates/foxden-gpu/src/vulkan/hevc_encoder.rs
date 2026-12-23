//! `HevcEncoder`: HEVC (Main) encoding with Vulkan Video (P16.9a,
//! ADR 0055).

use vulkanalia::vk;

use crate::codec_profile::VideoCodec;
use crate::encode_settings::EncodeSettings;
use crate::encode_settings::RateControl;
use crate::gpu_error::GpuError;
use crate::hevc_level;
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
use crate::vulkan::hevc_encode_info::HevcEncodeInfo;
use crate::vulkan::hevc_encode_info::HevcPictureSetup;
use crate::vulkan::hevc_encode_info::HevcReference;
use crate::vulkan::hevc_parameter_sets::BlockSizes;
use crate::vulkan::hevc_parameter_sets::HevcParameterSets;
use crate::vulkan::scaled_frame::EncodeUse;
use crate::vulkan::scaled_frame::FrameSpec;
use crate::vulkan::scaled_frame::ScaledFrame;
use crate::vulkan::std_level;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// The HEVC encode capabilities.
type HevcLimits = EncodeLimits<vk::VideoEncodeH265CapabilitiesKHR>;

/// Where the stream stands: the picture the next refers to, and how far
/// the last IDR picture is.
#[derive(Debug, Clone, Copy, Default)]
struct StreamPosition {
    last: Option<HevcReference>,
    frames_since_idr: u32,
}

/// Encodes `ScaledFrame`s made for it (`PlaceboStage::new_hevc_frame`)
/// into an HEVC stream as `settings` describe.
pub struct HevcEncoder<'device> {
    settings: EncodeSettings,
    level_idc: u8,
    /// Fields drop in order: the parameters before the session.
    parameters: EncodeSessionParameters<'device>,
    session: EncodeSession<'device>,
    profile: VideoProfile<vk::VideoEncodeH265ProfileInfoKHR>,
    header: Vec<u8>,
    /// The encode quality levels the device offers (at least 1).
    quality_levels: u32,
    position: StreamPosition,
}

impl<'device> HevcEncoder<'device> {
    /// A Main profile encode session for `settings` on `device`'s encode
    /// queue.
    ///
    /// # Errors
    /// The device has no HEVC encoder, or cannot encode this size, level,
    /// rate control or quantiser; a Vulkan call fails.
    pub fn new(device: &'device VideoDevice, settings: &EncodeSettings) -> Result<Self, GpuError> {
        encode_session::encode_queue(device)?;
        let profile = VideoProfile::h265_encode();
        let limits = HevcLimits::query(device, &profile)?;
        let blocks = block_sizes(&limits.codec)?;
        // Whole smallest coding blocks, in whole input granules.
        let coding_block = 1 << blocks.min_coding;
        let granularity = limits.encode.encode_input_picture_granularity;
        let extent = vk::Extent2D {
            width: settings
                .width
                .next_multiple_of(frame_alignment::least_common_multiple(
                    granularity.width,
                    coding_block,
                )),
            height: settings
                .height
                .next_multiple_of(frame_alignment::least_common_multiple(
                    granularity.height,
                    coding_block,
                )),
        };
        limits.check_extent(extent)?;
        encode_session::check_settings(settings, &limits)?;
        let level_idc = check_level(settings, extent, &limits)?;
        let rate_control = EncodeRateControl::new(settings, VideoCodec::Hevc);
        let session = EncodeSession::new(
            device,
            &profile,
            &limits,
            extent,
            rate_control,
            settings.quality_level,
        )?;
        let sets = HevcParameterSets::new(settings, level_idc, extent, blocks);
        let parameters = EncodeSessionParameters::new(
            device,
            session.session(),
            ParameterSets::Hevc(&sets),
            settings.quality_level,
        )?;
        let header = parameters.header()?;
        Ok(Self {
            settings: *settings,
            level_idc,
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

    /// The stream's `general_level_idc` (thirty times its level), for
    /// codec strings (`hvc1.1.6.L93`).
    #[must_use]
    pub fn level_idc(&self) -> u8 {
        self.level_idc
    }

    /// The VPS, SPS and PPS (Annex B), as every keyframe repeats them.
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
        let info = HevcEncodeInfo::new(&setup);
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

    /// The next picture's order and slots, and the stream position once
    /// it is written.
    fn next_picture(&self, kind: PictureKind) -> (HevcPictureSetup, StreamPosition) {
        let mut position = self.position;
        let interval_up = position.frames_since_idr >= self.settings.keyframe_interval;
        let reference = match position.last {
            Some(last) if kind == PictureKind::Any && !interval_up => Some(last),
            _ => None,
        };
        let current = match reference {
            None => {
                position.frames_since_idr = 0;
                HevcReference {
                    slot: 0,
                    order: 0,
                    idr: true,
                }
            }
            Some(last) => HevcReference {
                slot: (last.slot + 1) % DPB_SLOTS,
                order: i32::try_from(position.frames_since_idr)
                    .expect("a bounded keyframe interval"),
                idr: false,
            },
        };
        position.frames_since_idr += 1;
        let constant_qp = match self.settings.rate_control {
            RateControl::ConstantQuantiser { qp } => i32::from(qp),
            _ => 0,
        };
        let setup = HevcPictureSetup {
            current,
            reference,
            constant_qp,
            extent: self.session.extent(),
            dpb_view: self.session.dpb_view(),
        };
        (setup, position)
    }
}

/// The stream's `general_level_idc` for pictures coded at `extent`, if
/// the device encodes it.
fn check_level(
    settings: &EncodeSettings,
    extent: vk::Extent2D,
    limits: &HevcLimits,
) -> Result<u8, GpuError> {
    let level_idc = hevc_level::level_idc(settings, extent.width, extent.height)
        .ok_or_else(|| GpuError::NotSupported("a stream beyond HEVC level 6.2".to_owned()))?;
    if std_level::hevc_idc(level_idc).0 > limits.codec.max_level_idc.0 {
        return Err(GpuError::NotSupported(format!(
            "HEVC level {}.{} (beyond the device's)",
            level_idc / 30,
            level_idc % 30 / 3
        )));
    }
    Ok(level_idc)
}

/// The largest coding tree block and the transform sizes the device
/// codes with.
fn block_sizes(codec: &vk::VideoEncodeH265CapabilitiesKHR) -> Result<BlockSizes, GpuError> {
    type Ctb = vk::VideoEncodeH265CtbSizeFlagsKHR;
    type Transform = vk::VideoEncodeH265TransformBlockSizeFlagsKHR;

    let coding_tree = [(Ctb::_64, 6), (Ctb::_32, 5), (Ctb::_16, 4)]
        .into_iter()
        .find(|(flag, _)| codec.ctb_sizes.contains(*flag))
        .map(|(_, log2)| log2);
    let transforms = [
        (Transform::_4, 2),
        (Transform::_8, 3),
        (Transform::_16, 4),
        (Transform::_32, 5),
    ];
    let mut offered = transforms
        .into_iter()
        .filter(|(flag, _)| codec.transform_block_sizes.contains(*flag))
        .map(|(_, log2)| log2);
    let min_transform = offered.next();
    let max_transform = offered.next_back().or(min_transform);
    let (Some(coding_tree), Some(min_transform), Some(max_transform)) =
        (coding_tree, min_transform, max_transform)
    else {
        return Err(GpuError::NotSupported(
            "an HEVC encoder without coding tree or transform block sizes".to_owned(),
        ));
    };
    let min_coding = (min_transform + 1).max(3);
    if min_coding > coding_tree {
        return Err(GpuError::NotSupported(format!(
            "HEVC coding tree blocks of {0}x{0} with transforms of at least {1}x{1}",
            1 << coding_tree,
            1 << min_transform
        )));
    }
    Ok(BlockSizes {
        coding_tree,
        min_coding,
        min_transform,
        max_transform: max_transform.min(coding_tree),
    })
}
