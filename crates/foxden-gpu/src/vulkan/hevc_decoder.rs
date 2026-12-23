//! `HevcDecoder`: decodes the pictures `HevcStream` hands out on the
//! GPU's video decode queue and reads output pictures back.

use std::collections::BTreeMap;
use std::rc::Rc;

use cros_codecs::codec::h265::parser::Pps;
use cros_codecs::codec::h265::parser::Sps;
use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::decoded_frame::DecodedFrame;
use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::hevc::HevcPicture;
use crate::nv12_frame::Nv12Frame;
use crate::p010_frame::P010Frame;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::decode_session;
use crate::vulkan::decode_session::DecodeCommand;
use crate::vulkan::decode_session::DecodeSession;
use crate::vulkan::decode_session::SessionShape;
use crate::vulkan::decoded_image::DecodedImage;
use crate::vulkan::h265_decode_info::H265DecodeInfo;
use crate::vulkan::h265_session_parameters::H265ParameterSets;
use crate::vulkan::h265_session_parameters::H265SessionParameters;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::std_h265_pps::StdH265Pps;
use crate::vulkan::std_h265_sps::StdH265Sps;
use crate::vulkan::std_h265_vps::StdH265Vps;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// One HEVC sequence (a coded size, bit depth and DPB size) decoding on
/// a `VideoDevice`. Each call records, submits and waits.
pub struct HevcDecoder<'device> {
    /// Before `session`: parameters are destroyed first.
    parameters: Option<H265SessionParameters<'device>>,
    session: DecodeSession<'device, vk::VideoDecodeH265ProfileInfoKHR>,
    sequence_sets: BTreeMap<u8, Rc<Sps>>,
    picture_sets: BTreeMap<u8, Rc<Pps>>,
}

impl<'device> HevcDecoder<'device> {
    /// A decoder for the sequence `picture` starts, with `slot_count` DPB
    /// slots (`HevcStream::slot_count`).
    ///
    /// # Errors
    /// The device cannot decode this profile, size, depth or DPB, or a
    /// Vulkan call fails.
    pub fn new(
        device: &'device VideoDevice,
        picture: &HevcPicture,
        slot_count: usize,
    ) -> Result<Self, GpuError> {
        let sps = picture.sps();
        let SessionProfile {
            profile_idc,
            format,
        } = profile(sps)?;
        let profile = VideoProfile::h265_decode(profile_idc, format);
        let mut codec = vk::VideoDecodeH265CapabilitiesKHR::default();
        let limits = DecodeLimits::query(device, &profile, &mut codec, format)?;
        let shape = SessionShape {
            format,
            extent: coded_extent(sps),
            slot_count,
        };
        Ok(Self {
            parameters: None,
            session: DecodeSession::new(device, profile, limits, shape)?,
            sequence_sets: BTreeMap::new(),
            picture_sets: BTreeMap::new(),
        })
    }

    /// Whether `picture` (with the stream's `slot_count`) can be decoded
    /// by this decoder, or needs a new one.
    #[must_use]
    pub fn fits(&self, picture: &HevcPicture, slot_count: usize) -> bool {
        let sps = picture.sps();
        let shape = self.session.shape();
        coded_extent(sps) == shape.extent
            && slot_count == shape.slot_count
            && profile(sps).is_ok_and(|profile| profile.format == shape.format)
    }

    /// Decodes `picture` into its DPB slot (and output image) and waits.
    ///
    /// # Errors
    /// The picture does not fit this decoder (slots, references, slice
    /// offsets), or a Vulkan call fails.
    pub fn decode(&mut self, picture: &HevcPicture) -> Result<(), GpuError> {
        self.check(picture)?;
        let parameters = self.update_parameters(picture)?;
        let range = self.session.upload(&picture.bitstream)?;
        let info = H265DecodeInfo::new(picture, self.session.images(), self.session.shape().extent);
        let command = DecodeCommand {
            parameters,
            begin_slots: info.begin_slots(),
            decode: info.decode_info(),
            slot: picture.slot,
        };
        self.session.decode(&command, range)
    }

    /// Copies the picture decoded into `slot` to the host: NV12 for an
    /// 8-bit stream, P010 for a 10-bit one.
    ///
    /// # Errors
    /// The slot does not exist, or a Vulkan call fails.
    pub fn read_output(&mut self, slot: DpbSlot) -> Result<DecodedFrame, GpuError> {
        let planes = self.session.read_planes(slot)?;
        let shape = self.session.shape();
        let (width, height) = (shape.extent.width, shape.extent.height);
        Ok(match shape.format {
            PictureFormat::Nv12 => DecodedFrame::Nv12(Nv12Frame {
                width,
                height,
                luma: planes.luma,
                chroma: planes.chroma,
            }),
            PictureFormat::P010 => DecodedFrame::P010(P010Frame::from_bytes(
                width,
                height,
                &planes.luma,
                &planes.chroma,
            )),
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

    /// What `HevcStream` guarantees, checked because a picture's fields
    /// are public and go to the driver unchecked otherwise.
    fn check(&self, picture: &HevcPicture) -> Result<(), GpuError> {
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
        self.session.check_slot(picture.slot)?;
        for reference in &picture.references {
            self.session.check_slot(reference.slot)?;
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
        let sets = [
            &picture.st_curr_before,
            &picture.st_curr_after,
            &picture.lt_curr,
        ];
        for set in sets {
            if set.len() > 8 {
                return Err(GpuError::InvalidPicture(format!(
                    "{} pictures in one reference set (at most 8)",
                    set.len()
                )));
            }
            for slot in set {
                if !picture
                    .references
                    .iter()
                    .any(|reference| reference.slot == *slot)
                {
                    return Err(GpuError::InvalidPicture(format!(
                        "slot {} in a reference set but not among the references",
                        slot.0
                    )));
                }
            }
        }
        decode_session::check_slices(&picture.bitstream, &picture.slice_offsets)
    }

    /// Makes sure the parameters object holds the picture's SPS and PPS
    /// (and the SPS's VPS) as they are now; a changed or new set means a
    /// new object. Returns the object's handle.
    fn update_parameters(
        &mut self,
        picture: &HevcPicture,
    ) -> Result<vk::VideoSessionParametersKHR, GpuError> {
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
        if sps_known
            && pps_known
            && let Some(parameters) = &self.parameters
        {
            return Ok(parameters.handle());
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
        let mut video = BTreeMap::new();
        let mut sequence = Vec::with_capacity(self.sequence_sets.len());
        for sps in self.sequence_sets.values() {
            let vps = match &sps.vps {
                Some(vps) => StdH265Vps::new(vps),
                None => StdH265Vps::from_sps(sps),
            };
            video.insert(sps.video_parameter_set_id, vps);
            sequence.push(StdH265Sps::new(sps));
        }
        let video: Vec<StdH265Vps> = video.into_values().collect();
        let picture: Vec<StdH265Pps> = self
            .picture_sets
            .values()
            .map(|pps| StdH265Pps::new(pps))
            .collect();
        // The old object goes first; no decode is pending.
        self.parameters = None;
        let parameters = H265SessionParameters::new(
            self.session.device(),
            self.session.session(),
            &H265ParameterSets {
                video: &video,
                sequence: &sequence,
                picture: &picture,
            },
        )?;
        Ok(self.parameters.insert(parameters).handle())
    }
}

/// A session's profile and picture format.
struct SessionProfile {
    profile_idc: video::StdVideoH265ProfileIdc,
    format: PictureFormat,
}

/// The session profile and picture format for an SPS: Main for 8-bit
/// pictures, Main 10 for 10-bit ones, from the Main, Main 10 and Main
/// Still Picture profiles (or streams compatible with one).
fn profile(sps: &Sps) -> Result<SessionProfile, GpuError> {
    let tier_level = &sps.profile_tier_level;
    let main_family = matches!(tier_level.general_profile_idc, 1..=3)
        || tier_level.general_profile_compatibility_flag[1..=3]
            .iter()
            .any(|compatible| *compatible);
    if !main_family {
        return Err(GpuError::NotSupported(format!(
            "HEVC general_profile_idc {}",
            tier_level.general_profile_idc
        )));
    }
    let depth = sps.bit_depth_luma_minus8 + 8;
    let format = PictureFormat::from_bit_depth(depth)
        .ok_or_else(|| GpuError::NotSupported(format!("HEVC at {depth} bits")))?;
    let profile_idc = match format {
        PictureFormat::Nv12 => video::STD_VIDEO_H265_PROFILE_IDC_MAIN,
        PictureFormat::P010 => video::STD_VIDEO_H265_PROFILE_IDC_MAIN_10,
    };
    Ok(SessionProfile {
        profile_idc,
        format,
    })
}

/// The coded size: the decoded picture before the conformance window.
fn coded_extent(sps: &Sps) -> vk::Extent2D {
    vk::Extent2D {
        width: u32::from(sps.pic_width_in_luma_samples),
        height: u32::from(sps.pic_height_in_luma_samples),
    }
}
