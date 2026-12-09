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
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::frame_readback::FrameReadback;
use crate::vulkan::gpu_buffer::GpuBuffer;
use crate::vulkan::gpu_image;
use crate::vulkan::h264_decode_info::H264DecodeInfo;
use crate::vulkan::one_time_commands::OneTimeCommands;
use crate::vulkan::placebo_stage::SourceImage;
use crate::vulkan::session_parameters::SessionParameters;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;
use crate::vulkan::video_session::VideoSession;
use crate::vulkan::vulkan_barrier;
use crate::vulkan::vulkan_barrier::LayoutChange;
use crate::vulkan::vulkan_barrier::Scope;

/// The first bitstream buffer; it grows to the largest picture.
const FIRST_BITSTREAM_SIZE: usize = 1 << 20;

/// One H.264 sequence (a coded size and DPB size) decoding on a
/// `VideoDevice`. Each call records, submits and waits.
pub struct H264Decoder<'device> {
    device: &'device VideoDevice,
    extent: vk::Extent2D,
    slot_count: usize,
    profile_idc: video::StdVideoH264ProfileIdc,
    limits: DecodeLimits,
    /// Before `session`: parameters are destroyed first.
    parameters: Option<SessionParameters<'device>>,
    session: VideoSession<'device>,
    sequence_sets: BTreeMap<u8, Rc<Sps>>,
    picture_sets: BTreeMap<u8, Rc<Pps>>,
    images: DecodeImages<'device>,
    bitstream: GpuBuffer<'device>,
    commands: OneTimeCommands<'device>,
    readback: FrameReadback<'device>,
    /// The session was reset and the DPB images laid out.
    started: bool,
    /// Last: images and buffers were created pointing into it.
    profile: VideoProfile<vk::VideoDecodeH264ProfileInfoKHR>,
}

impl<'device> H264Decoder<'device> {
    /// A decoder for the sequence `picture` starts, with `slot_count` DPB
    /// slots (`H264Stream::slot_count`).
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
        let limits = DecodeLimits::query(device, &profile)?;
        let extent = coded_extent(sps);
        limits.check_extent(extent)?;
        let session = new_session(device, &profile, &limits, extent, slot_count)?;
        let images = DecodeImages::new(device, extent, slot_count, limits.output, profile.list())?;
        let bitstream = GpuBuffer::new_mapped(
            device,
            FIRST_BITSTREAM_SIZE,
            vk::BufferUsageFlags::VIDEO_DECODE_SRC_KHR,
            Some(profile.list()),
        )?;
        Ok(Self {
            device,
            extent,
            slot_count,
            profile_idc,
            limits,
            parameters: None,
            session,
            sequence_sets: BTreeMap::new(),
            picture_sets: BTreeMap::new(),
            images,
            bitstream,
            commands: OneTimeCommands::new(device, device.decode_queue())?,
            readback: FrameReadback::new(device)?,
            started: false,
            profile,
        })
    }

    /// Whether `picture` (with the stream's `slot_count`) can be decoded
    /// by this decoder, or needs a new one.
    #[must_use]
    pub fn fits(&self, picture: &H264Picture, slot_count: usize) -> bool {
        let sps = picture.sps();
        coded_extent(sps) == self.extent
            && slot_count == self.slot_count
            && profile_idc(sps.profile_idc).ok() == Some(self.profile_idc)
    }

    /// Decodes `picture` into its DPB slot (and output image) and waits.
    ///
    /// # Errors
    /// The picture does not fit this decoder (slots, references, slice
    /// offsets), or a Vulkan call fails.
    pub fn decode(&mut self, picture: &H264Picture) -> Result<(), GpuError> {
        self.check(picture)?;
        self.update_parameters(picture)?;
        let range = self.upload(&picture.bitstream)?;
        let info = H264DecodeInfo::new(picture, &self.images, self.extent);
        let command_buffer = self.commands.begin()?;
        self.record_decode(command_buffer, picture, &info, range);
        self.commands.submit_and_wait()?;
        self.started = true;
        Ok(())
    }

    /// Copies the picture decoded into `slot` to the host.
    ///
    /// # Errors
    /// The slot does not exist, or a Vulkan call fails.
    pub fn read_output(&mut self, slot: DpbSlot) -> Result<Nv12Frame, GpuError> {
        self.check_slot(slot)?;
        let (image, layout) = self.images.output(slot);
        self.readback.read(image.image(), layout, self.extent)
    }

    /// The image holding the picture decoded into `slot`, for the
    /// libplacebo stage.
    pub(crate) fn output_source(&self, slot: DpbSlot) -> Result<SourceImage, GpuError> {
        self.check_slot(slot)?;
        let (image, layout) = self.images.output(slot);
        Ok(SourceImage {
            image: image.image(),
            layout,
            usage: self.images.output_usage(),
            extent: self.extent,
        })
    }

    /// What `H264Stream` guarantees, checked because a picture's fields
    /// are public and go to the driver unchecked otherwise.
    fn check(&self, picture: &H264Picture) -> Result<(), GpuError> {
        self.check_slot(picture.slot)?;
        for reference in &picture.references {
            self.check_slot(reference.slot)?;
            if reference.slot == picture.slot {
                return Err(GpuError::InvalidPicture(
                    "a reference in the picture's own slot".to_owned(),
                ));
            }
        }
        let most = self.limits.capabilities.max_active_reference_pictures;
        if u32::try_from(picture.references.len()).map_or(true, |count| count > most) {
            return Err(GpuError::InvalidPicture(format!(
                "{} references (at most {most})",
                picture.references.len()
            )));
        }
        if picture.slice_offsets.is_empty() {
            return Err(GpuError::InvalidPicture("no slices".to_owned()));
        }
        for offset in &picture.slice_offsets {
            if usize::try_from(*offset).map_or(true, |offset| offset >= picture.bitstream.len()) {
                return Err(GpuError::InvalidPicture(format!(
                    "slice offset {offset} past the {} bitstream bytes",
                    picture.bitstream.len()
                )));
            }
        }
        Ok(())
    }

    fn check_slot(&self, slot: DpbSlot) -> Result<(), GpuError> {
        if usize::from(slot.0) < self.slot_count {
            Ok(())
        } else {
            Err(GpuError::InvalidPicture(format!(
                "DPB slot {} of {}",
                slot.0, self.slot_count
            )))
        }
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
            self.device,
            &self.session,
            &self.sequence_sets,
            &self.picture_sets,
        )?);
        Ok(())
    }

    /// Copies the slices into the bitstream buffer (growing it when
    /// needed) and returns the range to decode, padded to the device's
    /// size alignment.
    fn upload(&mut self, data: &[u8]) -> Result<vk::DeviceSize, GpuError> {
        let alignment = self.limits.capabilities.min_bitstream_buffer_size_alignment;
        let alignment = usize::try_from(alignment).unwrap_or(1).max(1);
        let range = data.len().div_ceil(alignment) * alignment;
        if range > self.bitstream.size() {
            self.bitstream = GpuBuffer::new_mapped(
                self.device,
                range.next_power_of_two(),
                vk::BufferUsageFlags::VIDEO_DECODE_SRC_KHR,
                Some(self.profile.list()),
            )?;
        }
        // SAFETY: every decode was waited for (`OneTimeCommands` returns
        // only when nothing it submitted runs), so the GPU does not read
        // the buffer now.
        let bytes = unsafe { self.bitstream.bytes_mut() };
        bytes[..data.len()].copy_from_slice(data);
        bytes[data.len()..range].fill(0);
        Ok(range as vk::DeviceSize)
    }

    fn record_decode(
        &self,
        command_buffer: vk::CommandBuffer,
        picture: &H264Picture,
        info: &H264DecodeInfo<'_>,
        range: vk::DeviceSize,
    ) {
        use vulkanalia::vk::DeviceV1_3;
        use vulkanalia::vk::Handle;
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoDecodeQueueExtensionDeviceCommands;
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let barriers = self.decode_barriers(picture);
        let parameters = self.parameters.as_ref().map_or(
            vk::VideoSessionParametersKHR::null(),
            SessionParameters::handle,
        );
        let begin_slots = info.begin_slots();
        let begin = vk::VideoBeginCodingInfoKHR {
            video_session: self.session.session(),
            video_session_parameters: parameters,
            reference_slot_count: u32::try_from(begin_slots.len()).expect("at most 17 slots"),
            reference_slots: begin_slots.as_ptr(),
            ..Default::default()
        };
        let reset =
            vk::VideoCodingControlInfoKHR::builder().flags(vk::VideoCodingControlFlagsKHR::RESET);
        let decode = info.decode_info(self.bitstream.buffer(), range);
        let raw = self.device.device();
        // SAFETY: the buffer is recording on the decode queue; `info`
        // holds every structure the infos point to and outlives these
        // calls; slot indexes are below the session's slot count; the
        // barriers lay the images out for video decode.
        unsafe {
            if !barriers.is_empty() {
                raw.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::builder().image_memory_barriers(&barriers),
                );
            }
            raw.cmd_begin_video_coding_khr(command_buffer, &begin);
            if !self.started {
                raw.cmd_control_video_coding_khr(command_buffer, &reset);
            }
            raw.cmd_decode_video_khr(command_buffer, &decode);
            raw.cmd_end_video_coding_khr(command_buffer, &vk::VideoEndCodingInfoKHR::default());
        }
    }

    /// The DPB images laid out on first use, and the output image (whose
    /// old contents were read back or are not wanted).
    fn decode_barriers(&self, picture: &H264Picture) -> Vec<vk::ImageMemoryBarrier2> {
        let decode = Scope {
            stage: vk::PipelineStageFlags2::VIDEO_DECODE_KHR,
            access: vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR
                | vk::AccessFlags2::VIDEO_DECODE_READ_KHR,
        };
        let mut barriers = Vec::new();
        if !self.started {
            let change = LayoutChange {
                old: vk::ImageLayout::UNDEFINED,
                new: vk::ImageLayout::VIDEO_DECODE_DPB_KHR,
            };
            for image in self.images.all_dpb() {
                barriers.push(vulkan_barrier::layout(
                    image.image(),
                    change,
                    Scope::NONE,
                    decode,
                ));
            }
        }
        if self.images.has_separate_outputs() {
            let (output, layout) = self.images.output(picture.slot);
            let change = LayoutChange {
                old: vk::ImageLayout::UNDEFINED,
                new: layout,
            };
            barriers.push(vulkan_barrier::layout(
                output.image(),
                change,
                Scope::NONE,
                decode,
            ));
        }
        barriers
    }
}

/// A session for `extent` and `slot_count` slots, if the profile allows.
fn new_session<'device>(
    device: &'device VideoDevice,
    profile: &VideoProfile<vk::VideoDecodeH264ProfileInfoKHR>,
    limits: &DecodeLimits,
    extent: vk::Extent2D,
    slot_count: usize,
) -> Result<VideoSession<'device>, GpuError> {
    use vulkanalia::vk::HasBuilder;

    let capabilities = &limits.capabilities;
    let slots = u32::try_from(slot_count).unwrap_or(u32::MAX);
    if slots > capabilities.max_dpb_slots {
        return Err(GpuError::NotSupported(format!(
            "{slot_count} DPB slots (the device has {})",
            capabilities.max_dpb_slots
        )));
    }
    let separate = vk::VideoCapabilityFlagsKHR::SEPARATE_REFERENCE_IMAGES;
    if !capabilities.flags.contains(separate) {
        return Err(GpuError::NotSupported(
            "a DPB in one image array (no separate reference images)".to_owned(),
        ));
    }
    let active_references = slots
        .saturating_sub(1)
        .min(capabilities.max_active_reference_pictures);
    let info = vk::VideoSessionCreateInfoKHR::builder()
        .queue_family_index(device.decode_queue().family)
        .video_profile(profile.profile())
        .picture_format(gpu_image::NV12)
        .max_coded_extent(extent)
        .reference_picture_format(gpu_image::NV12)
        .max_dpb_slots(slots)
        .max_active_reference_pictures(active_references)
        .std_header_version(&capabilities.std_header_version);
    VideoSession::new(device, &info)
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
