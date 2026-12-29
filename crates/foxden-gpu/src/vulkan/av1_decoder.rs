//! `Av1Decoder`: decodes the frames `Av1Stream` hands out on the GPU's
//! video decode queue and reads output frames back.

use std::rc::Rc;

use cros_codecs::codec::av1::parser::SequenceHeaderObu;
use vulkanalia::vk;

use crate::av1::Av1Picture;
use crate::decoded_frame::DecodedFrame;
use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::nv12_frame::Nv12Frame;
use crate::p010_frame::P010Frame;
use crate::vulkan::av1_decode_info::Av1DecodeInfo;
use crate::vulkan::av1_session_parameters::Av1SessionParameters;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::decode_session;
use crate::vulkan::decode_session::DecodeCommand;
use crate::vulkan::decode_session::DecodeSession;
use crate::vulkan::decode_session::SessionShape;
use crate::vulkan::decoded_image::DecodedImage;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::std_av1_sequence;
use crate::vulkan::std_av1_sequence::StdAv1Sequence;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// One AV1 sequence (a maximum frame size and bit depth) decoding on a
/// `VideoDevice`. Each call records, submits and waits.
pub struct Av1Decoder<'device> {
    /// Before `session`: parameters are destroyed first.
    parameters: Option<Av1SessionParameters<'device>>,
    session: DecodeSession<'device, vk::VideoDecodeAV1ProfileInfoKHR>,
    /// The sequence header `parameters` holds.
    sequence: Option<Rc<SequenceHeaderObu>>,
}

impl<'device> Av1Decoder<'device> {
    /// A decoder for the sequence of `picture`, with `slot_count` DPB
    /// slots (`Av1Stream::slot_count`).
    ///
    /// # Errors
    /// The device cannot decode this size, depth or DPB, or a Vulkan call
    /// fails.
    pub fn new(
        device: &'device VideoDevice,
        picture: &Av1Picture,
        slot_count: usize,
    ) -> Result<Self, GpuError> {
        let sequence = picture.sequence();
        let format = format(sequence)?;
        let profile = VideoProfile::av1_decode(format);
        let mut codec = vk::VideoDecodeAV1CapabilitiesKHR::default();
        let limits = DecodeLimits::query(device, &profile, &mut codec, format)?;
        let shape = SessionShape {
            format,
            extent: decode_session::even_extent(maximum_extent(sequence), "AV1")?,
            slot_count,
        };
        Ok(Self {
            parameters: None,
            session: DecodeSession::new(device, profile, limits, shape)?,
            sequence: None,
        })
    }

    /// Whether `picture` (with the stream's `slot_count`) can be decoded
    /// by this decoder, or needs a new one.
    #[must_use]
    pub fn fits(&self, picture: &Av1Picture, slot_count: usize) -> bool {
        let sequence = picture.sequence();
        let shape = self.session.shape();
        maximum_extent(sequence) == shape.extent
            && slot_count == shape.slot_count
            && format(sequence).is_ok_and(|format| format == shape.format)
    }

    /// Decodes `picture` into its DPB slot (and output image) and waits.
    ///
    /// # Errors
    /// The frame does not fit this decoder (slots, references, tiles,
    /// size), or a Vulkan call fails.
    pub fn decode(&mut self, picture: &Av1Picture) -> Result<(), GpuError> {
        self.check(picture)?;
        let parameters = self.update_parameters(picture)?;
        let range = self.session.upload(&picture.bitstream)?;
        let info = Av1DecodeInfo::new(picture, self.session.images(), self.session.shape().extent);
        let command = DecodeCommand {
            parameters,
            begin_slots: info.begin_slots(),
            decode: info.decode_info(),
            slot: picture.slot,
        };
        self.session.decode(&command, range)
    }

    /// Copies the frame decoded into `slot` to the host: NV12 for an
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

    /// The image holding the frame decoded into `slot`, for the
    /// libplacebo stage.
    ///
    /// # Errors
    /// The slot does not exist.
    pub fn output_image(&self, slot: DpbSlot) -> Result<DecodedImage<'_>, GpuError> {
        Ok(DecodedImage::new(self.session.output_source(slot)?))
    }

    /// What `Av1Stream` guarantees, checked because a frame's fields are
    /// public and go to the driver unchecked otherwise, and what this
    /// decoder does not do yet.
    fn check(&self, picture: &Av1Picture) -> Result<(), GpuError> {
        let invalid = |message: String| Err(GpuError::InvalidPicture(message));
        self.session.check_slot(picture.slot)?;
        for reference in &picture.references {
            self.session.check_reference(reference.slot)?;
            if reference.slot == picture.slot {
                return invalid("a reference in the frame's own slot".to_owned());
            }
        }
        let most = self.session.max_active_references();
        if u32::try_from(picture.references.len()).map_or(true, |count| count > most) {
            return invalid(format!(
                "{} references (at most {most})",
                picture.references.len()
            ));
        }
        for slot in picture.reference_slots.iter().flatten() {
            if !picture
                .references
                .iter()
                .any(|reference| reference.slot == *slot)
            {
                return invalid(format!("slot {} named but not a reference", slot.0));
            }
        }
        if picture.tiles.is_empty() {
            return invalid("a frame without tiles".to_owned());
        }
        let length = u64::try_from(picture.bitstream.len()).unwrap_or(u64::MAX);
        for tile in &picture.tiles {
            if u64::from(tile.offset) + u64::from(tile.size) > length {
                return invalid(format!("a tile at {} past the data", tile.offset));
            }
        }
        if picture.sequence().frame_id_numbers_present_flag {
            // `expectedFrameId` is not followed.
            return Err(GpuError::NotSupported("AV1 frame id numbers".to_owned()));
        }
        let header = picture.header();
        if header.use_superres {
            return Err(GpuError::NotSupported("AV1 superres".to_owned()));
        }
        let extent = self.session.shape().extent;
        if (header.frame_width, header.frame_height) != (extent.width, extent.height) {
            return Err(GpuError::NotSupported(format!(
                "an AV1 frame of {}x{} in a {}x{} sequence",
                header.frame_width, header.frame_height, extent.width, extent.height
            )));
        }
        Ok(())
    }

    /// Makes sure the parameters object holds the frame's sequence header;
    /// a new header means a new object. Returns the object's handle.
    fn update_parameters(
        &mut self,
        picture: &Av1Picture,
    ) -> Result<vk::VideoSessionParametersKHR, GpuError> {
        let known = self
            .sequence
            .as_ref()
            .is_some_and(|known| **known == *picture.sequence);
        if known && let Some(parameters) = &self.parameters {
            return Ok(parameters.handle());
        }
        // The old object goes first; no decode is pending.
        self.parameters = None;
        let parameters = Av1SessionParameters::new(
            self.session.device(),
            self.session.session(),
            &StdAv1Sequence::new(&picture.sequence),
        )?;
        self.sequence = Some(Rc::clone(&picture.sequence));
        Ok(self.parameters.insert(parameters).handle())
    }
}

/// The picture format of a Main profile sequence.
fn format(sequence: &SequenceHeaderObu) -> Result<PictureFormat, GpuError> {
    let depth = std_av1_sequence::bit_depth(sequence);
    PictureFormat::from_bit_depth(depth)
        .ok_or_else(|| GpuError::NotSupported(format!("AV1 at {depth} bits")))
}

/// The sequence's largest frame size, which the session is made for.
fn maximum_extent(sequence: &SequenceHeaderObu) -> vk::Extent2D {
    vk::Extent2D {
        width: u32::from(sequence.max_frame_width_minus_1) + 1,
        height: u32::from(sequence.max_frame_height_minus_1) + 1,
    }
}
