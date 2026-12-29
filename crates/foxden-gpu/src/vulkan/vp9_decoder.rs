//! `Vp9Decoder`: decodes the frames `Vp9Stream` hands out on the GPU's
//! video decode queue and reads output frames back.

use vulkanalia::vk;

use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;
use crate::decoded_frame::DecodedFrame;
use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::nv12_frame::Nv12Frame;
use crate::p010_frame::P010Frame;
use crate::vp9::FrameHeader;
use crate::vp9::FrameKind;
use crate::vp9::Vp9Picture;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::decode_session;
use crate::vulkan::decode_session::DecodeCommand;
use crate::vulkan::decode_session::DecodeSession;
use crate::vulkan::decode_session::SessionShape;
use crate::vulkan::decoded_image::DecodedImage;
use crate::vulkan::driver_quirks;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;
use crate::vulkan::vp9_decode_info::Vp9DecodeInfo;

/// VP9 frames of one size and bit depth (from a key frame on) decoding
/// on a `VideoDevice`. Each call records, submits and waits. The session
/// keeps the probability contexts, segment map and motion vectors frames
/// pass on, so frames go through one decoder in decode order.
pub struct Vp9Decoder<'device> {
    session: DecodeSession<'device, vk::VideoDecodeVP9ProfileInfoKHR>,
}

impl<'device> Vp9Decoder<'device> {
    /// A decoder for frames of the key frame `picture`'s size and depth, with
    /// `slot_count` DPB slots (`Vp9Stream::slot_count`).
    ///
    /// # Errors
    /// The device cannot decode this profile, size, depth or DPB (or its
    /// driver is known to decode it wrong), or a Vulkan call fails.
    pub fn new(
        device: &'device VideoDevice,
        picture: &Vp9Picture,
        slot_count: usize,
    ) -> Result<Self, GpuError> {
        if picture.header.kind != FrameKind::Key {
            // A new decoder holds no references; a frame of a new size
            // after a key frame predicts from scaled ones.
            return Err(GpuError::NotSupported(
                "a VP9 decoder starting at a frame other than a key frame".to_owned(),
            ));
        }
        let format = format(&picture.header)?;
        let codec_profile = match format {
            PictureFormat::Nv12 => CodecProfile::Vp9Profile0,
            PictureFormat::P010 => CodecProfile::Vp9Profile2,
        };
        if let Some(fault) =
            driver_quirks::fault(device.driver_id(), CodecDirection::Decode, codec_profile)
        {
            return Err(GpuError::NotSupported(fault.to_owned()));
        }
        let profile = VideoProfile::vp9_decode(format);
        let mut codec = vk::VideoDecodeVP9CapabilitiesKHR::default();
        let limits = DecodeLimits::query(device, &profile, &mut codec, format)?;
        let shape = SessionShape {
            format,
            extent: decode_session::even_extent(extent(&picture.header), "VP9")?,
            slot_count,
        };
        Ok(Self {
            session: DecodeSession::new(device, profile, limits, shape)?,
        })
    }

    /// Whether `picture` (with the stream's `slot_count`) can be decoded
    /// by this decoder, or needs a new one (made at a key frame).
    #[must_use]
    pub fn fits(&self, picture: &Vp9Picture, slot_count: usize) -> bool {
        let shape = self.session.shape();
        extent(&picture.header) == shape.extent
            && slot_count == shape.slot_count
            && format(&picture.header).is_ok_and(|format| format == shape.format)
    }

    /// Decodes `picture` into its DPB slot (and output image) and waits.
    ///
    /// # Errors
    /// The frame does not fit this decoder (slots, references, headers,
    /// size), or a Vulkan call fails.
    pub fn decode(&mut self, picture: &Vp9Picture) -> Result<(), GpuError> {
        use vulkanalia::vk::Handle;

        self.check(picture)?;
        let range = self.session.upload(&picture.bitstream)?;
        let info = Vp9DecodeInfo::new(picture, self.session.images(), self.session.shape().extent);
        let command = DecodeCommand {
            // VP9 has no parameters object.
            parameters: vk::VideoSessionParametersKHR::null(),
            begin_slots: info.begin_slots(),
            decode: info.decode_info(),
            slot: picture.slot,
        };
        self.session.decode(&command, range)
    }

    /// Copies the frame decoded into `slot` to the host: NV12 for 8-bit
    /// frames, P010 for 10-bit ones.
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

    /// What `Vp9Stream` guarantees, checked because a frame's fields are
    /// public and go to the driver unchecked otherwise, and what this
    /// decoder does not do yet.
    fn check(&self, picture: &Vp9Picture) -> Result<(), GpuError> {
        let invalid = |message: String| Err(GpuError::InvalidPicture(message));
        self.session.check_slot(picture.slot)?;
        for slot in &picture.references {
            self.session.check_reference(*slot)?;
            if *slot == picture.slot {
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
            if !picture.references.contains(slot) {
                return invalid(format!("slot {} named but not a reference", slot.0));
            }
        }
        let header = &picture.header;
        let headers =
            u64::from(header.uncompressed_header_size) + u64::from(header.compressed_header_size);
        if headers >= u64::try_from(picture.bitstream.len()).unwrap_or(u64::MAX) {
            return invalid(format!("headers of {headers} bytes leave no tiles"));
        }
        if extent(header) != self.session.shape().extent {
            // Inter frames of another size predict from scaled references.
            return Err(GpuError::NotSupported(format!(
                "a VP9 frame of {}x{} in a {}x{} decoder",
                header.width,
                header.height,
                self.session.shape().extent.width,
                self.session.shape().extent.height
            )));
        }
        Ok(())
    }
}

/// The picture format of a 4:2:0 frame.
fn format(header: &FrameHeader) -> Result<PictureFormat, GpuError> {
    let colour = &header.colour;
    if !(colour.subsampling_x && colour.subsampling_y) {
        return Err(GpuError::NotSupported(
            "VP9 chroma other than 4:2:0".to_owned(),
        ));
    }
    PictureFormat::from_bit_depth(colour.bit_depth)
        .ok_or_else(|| GpuError::NotSupported(format!("VP9 at {} bits", colour.bit_depth)))
}

/// The frame's size.
fn extent(header: &FrameHeader) -> vk::Extent2D {
    vk::Extent2D {
        width: header.width,
        height: header.height,
    }
}
