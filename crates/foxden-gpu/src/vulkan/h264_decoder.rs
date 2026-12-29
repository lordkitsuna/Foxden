//! `H264Decoder`: decodes the pictures `H264Stream` hands out on the
//! GPU's video decode queue and reads output pictures back.

use std::collections::BTreeMap;
use std::rc::Rc;

use cros_codecs::codec::h264::parser::Pps;
use cros_codecs::codec::h264::parser::Sps;
use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::h264::H264Picture;
use crate::nv12_frame::Nv12Frame;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::decode_session;
use crate::vulkan::decode_session::DecodeCommand;
use crate::vulkan::decode_session::DecodeSession;
use crate::vulkan::decode_session::SessionShape;
use crate::vulkan::decoded_image::DecodedImage;
use crate::vulkan::h264_decode_info::H264DecodeInfo;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::session_parameters::SessionParameters;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// One H.264 sequence (a coded size and DPB size) decoding on a
/// `VideoDevice`. Each call records, submits and waits.
pub struct H264Decoder<'device> {
    profile_idc: video::StdVideoH264ProfileIdc,
    /// Before `session`: parameters are destroyed first.
    parameters: Option<SessionParameters<'device>>,
    session: DecodeSession<'device, vk::VideoDecodeH264ProfileInfoKHR>,
    sequence_sets: BTreeMap<u8, Rc<Sps>>,
    picture_sets: BTreeMap<u8, Rc<Pps>>,
}

impl<'device> H264Decoder<'device> {
    /// A decoder for the sequence `picture` starts, with `slot_count` DPB
    /// slots (`H264Picture::slot_count`).
    ///
    /// # Errors
    /// The device cannot decode this profile, size or DPB, or a Vulkan
    /// call fails.
    pub fn new(
        device: &'device VideoDevice,
        picture: &H264Picture,
        slot_count: usize,
    ) -> Result<Self, GpuError> {
        let sps = picture.sps();
        let profile_idc = profile_idc(sps.profile_idc)?;
        let profile = VideoProfile::h264_decode(profile_idc);
        let mut codec = vk::VideoDecodeH264CapabilitiesKHR::default();
        let limits = DecodeLimits::query(device, &profile, &mut codec, PictureFormat::Nv12)?;
        let shape = SessionShape {
            format: PictureFormat::Nv12,
            extent: coded_extent(sps),
            slot_count,
        };
        Ok(Self {
            profile_idc,
            parameters: None,
            session: DecodeSession::new(device, profile, limits, shape)?,
            sequence_sets: BTreeMap::new(),
            picture_sets: BTreeMap::new(),
        })
    }

    /// Whether `picture` (with its `slot_count`) can be decoded
    /// by this decoder, or needs a new one.
    #[must_use]
    pub fn fits(&self, picture: &H264Picture, slot_count: usize) -> bool {
        let sps = picture.sps();
        let shape = self.session.shape();
        coded_extent(sps) == shape.extent
            && slot_count == shape.slot_count
            && profile_idc(sps.profile_idc).ok() == Some(self.profile_idc)
    }

    /// Decodes `picture` into its DPB slot (and output image) and waits.
    ///
    /// # Errors
    /// The picture does not fit this decoder (slots, references, slice
    /// offsets), or a Vulkan call fails.
    pub fn decode(&mut self, picture: &H264Picture) -> Result<(), GpuError> {
        use vulkanalia::vk::Handle;

        self.check(picture)?;
        self.update_parameters(picture)?;
        let range = self.session.upload(&picture.bitstream)?;
        let info = H264DecodeInfo::new(picture, self.session.images(), self.session.shape().extent);
        let command = DecodeCommand {
            parameters: self.parameters.as_ref().map_or(
                vk::VideoSessionParametersKHR::null(),
                SessionParameters::handle,
            ),
            begin_slots: info.begin_slots(),
            decode: info.decode_info(),
            slot: picture.slot,
        };
        self.session.decode(&command, range)
    }

    /// Copies the picture decoded into `slot` to the host.
    ///
    /// # Errors
    /// The slot does not exist, or a Vulkan call fails.
    pub fn read_output(&mut self, slot: DpbSlot) -> Result<Nv12Frame, GpuError> {
        let planes = self.session.read_planes(slot)?;
        let extent = self.session.shape().extent;
        Ok(Nv12Frame {
            width: extent.width,
            height: extent.height,
            luma: planes.luma,
            chroma: planes.chroma,
        })
    }

    /// The image holding the picture decoded into `slot`, for the
    /// libplacebo stage.
    ///
    /// # Errors
    /// The slot does not exist.
    pub fn output_image(&self, slot: DpbSlot) -> Result<DecodedImage<'_>, GpuError> {
        Ok(DecodedImage::new(self.session.output_source(slot)?))
    }

    /// What `H264Stream` guarantees, checked because a picture's fields
    /// are public and go to the driver unchecked otherwise.
    fn check(&self, picture: &H264Picture) -> Result<(), GpuError> {
        // A picture larger than the session's images would be decoded
        // past them.
        let coded = coded_extent(picture.sps());
        let extent = self.session.shape().extent;
        if coded != extent {
            return Err(GpuError::InvalidPicture(format!(
                "a {}x{} picture in a {}x{} session",
                coded.width, coded.height, extent.width, extent.height
            )));
        }
        self.check_slot(picture.slot)?;
        for reference in &picture.references {
            self.session.check_reference(reference.slot)?;
            if reference.slot == picture.slot {
                return Err(GpuError::InvalidPicture(
                    "a reference in the picture's own slot".to_owned(),
                ));
            }
        }
        let most = self.session.max_active_references();
        if u32::try_from(picture.references.len()).map_or(true, |count| count > most) {
            return Err(GpuError::InvalidPicture(format!(
                "{} references (at most {most})",
                picture.references.len()
            )));
        }
        decode_session::check_slices(&picture.bitstream, &picture.slice_offsets)
    }

    fn check_slot(&self, slot: DpbSlot) -> Result<(), GpuError> {
        self.session.check_slot(slot)
    }

    /// Makes sure the parameters object holds the picture's SPS and PPS
    /// as they are now; a changed or new set means a new object.
    fn update_parameters(&mut self, picture: &H264Picture) -> Result<(), GpuError> {
        let sps = &picture.sps;
        let pps = &picture.pps;
        let sps_known = self
            .sequence_sets
            .get(&sps.seq_parameter_set_id)
            .is_some_and(|known| known == sps);
        let pps_known = self
            .picture_sets
            .get(&pps.pic_parameter_set_id)
            .is_some_and(|known| known == pps);
        if sps_known && pps_known && self.parameters.is_some() {
            return Ok(());
        }
        self.sequence_sets
            .insert(sps.seq_parameter_set_id, Rc::clone(sps));
        self.picture_sets
            .insert(pps.pic_parameter_set_id, Rc::clone(pps));
        // A PPS whose SPS changed under it is stale until it comes again.
        let sequence_sets = &self.sequence_sets;
        self.picture_sets.retain(|_, pps| {
            sequence_sets
                .get(&pps.seq_parameter_set_id)
                .is_some_and(|sps| **sps == *pps.sps)
        });
        // The old object goes first; no decode is pending.
        self.parameters = None;
        self.parameters = Some(SessionParameters::new(
            self.session.device(),
            self.session.session(),
            &self.sequence_sets,
            &self.picture_sets,
        )?);
        Ok(())
    }
}

/// The session profile for an SPS's profile_idc (Constrained Baseline is
/// Baseline with a constraint flag).
fn profile_idc(profile_idc: u8) -> Result<video::StdVideoH264ProfileIdc, GpuError> {
    match profile_idc {
        66 => Ok(video::STD_VIDEO_H264_PROFILE_IDC_BASELINE),
        77 => Ok(video::STD_VIDEO_H264_PROFILE_IDC_MAIN),
        100 => Ok(video::STD_VIDEO_H264_PROFILE_IDC_HIGH),
        other => Err(GpuError::NotSupported(format!("H.264 profile_idc {other}"))),
    }
}

/// The coded size: whole macroblocks.
fn coded_extent(sps: &Sps) -> vk::Extent2D {
    vk::Extent2D {
        width: sps.width(),
        height: sps.height(),
    }
}
