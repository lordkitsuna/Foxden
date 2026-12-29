//! `DecodeSession`: what a decoder needs besides its codec: the video
//! session, the DPB and output images, the bitstream buffer, submission
//! and readback.

use vulkanalia::vk;

use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::decode_limits::DecodeLimits;
use crate::vulkan::decoded_slots::DecodedSlots;
use crate::vulkan::frame_readback::FramePlanes;
use crate::vulkan::frame_readback::FrameReadback;
use crate::vulkan::gpu_buffer::GpuBuffer;
use crate::vulkan::one_time_commands::OneTimeCommands;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::placebo_stage::SourceImage;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;
use crate::vulkan::video_session::VideoSession;
use crate::vulkan::vulkan_barrier;
use crate::vulkan::vulkan_barrier::LayoutChange;
use crate::vulkan::vulkan_barrier::Scope;

/// The first bitstream buffer; it grows to the largest picture.
const FIRST_BITSTREAM_SIZE: usize = 1 << 20;

/// What a decode session is made for.
pub(crate) struct SessionShape {
    pub(crate) format: PictureFormat,
    /// The coded size.
    pub(crate) extent: vk::Extent2D,
    pub(crate) slot_count: usize,
}

/// One picture's decode as the codec describes it; the structures the
/// pointers lead to live while it does.
pub(crate) struct DecodeCommand<'info> {
    /// `VK_NULL_HANDLE` when the codec needs no parameters object.
    pub(crate) parameters: vk::VideoSessionParametersKHR,
    /// The references, then the picture's own slot (index -1).
    pub(crate) begin_slots: &'info [vk::VideoReferenceSlotInfoKHR],
    /// Everything but the source buffer, which the session fills in.
    pub(crate) decode: vk::VideoDecodeInfoKHR,
    /// The slot the picture is decoded into.
    pub(crate) slot: DpbSlot,
}

/// A video decode session with its images and buffers, for the profile
/// chain `C`. Each decode records, submits and waits.
pub(crate) struct DecodeSession<'device, C> {
    device: &'device VideoDevice,
    shape: SessionShape,
    limits: DecodeLimits,
    /// Which DPB slots a decode filled: references and outputs name only
    /// those.
    slots: DecodedSlots,
    session: VideoSession<'device>,
    images: DecodeImages<'device>,
    bitstream: GpuBuffer<'device>,
    commands: OneTimeCommands<'device>,
    /// Made on the first readback: the transcode path never reads frames
    /// back.
    readback: Option<FrameReadback<'device>>,
    /// The session was reset and the DPB images laid out.
    started: bool,
    /// Last: images and buffers were created pointing into it.
    profile: VideoProfile<C>,
}

impl<'device, C> DecodeSession<'device, C> {
    /// A session of `shape` for `profile`, whose limits are `limits`.
    pub(crate) fn new(
        device: &'device VideoDevice,
        profile: VideoProfile<C>,
        limits: DecodeLimits,
        shape: SessionShape,
    ) -> Result<Self, GpuError> {
        limits.check_extent(shape.extent)?;
        let session = new_session(device, &profile, &limits, &shape)?;
        let images = DecodeImages::new(
            device,
            shape.format,
            shape.extent,
            shape.slot_count,
            limits.output,
            profile.list(),
        )?;
        let bitstream = GpuBuffer::new_mapped(
            device,
            FIRST_BITSTREAM_SIZE,
            vk::BufferUsageFlags::VIDEO_DECODE_SRC_KHR,
            Some(profile.list()),
        )?;
        Ok(Self {
            device,
            slots: DecodedSlots::new(shape.slot_count),
            shape,
            limits,
            session,
            images,
            bitstream,
            commands: OneTimeCommands::new(device, device.decode_queue())?,
            readback: None,
            started: false,
            profile,
        })
    }

    pub(crate) fn device(&self) -> &'device VideoDevice {
        self.device
    }

    pub(crate) fn session(&self) -> &VideoSession<'device> {
        &self.session
    }

    pub(crate) fn shape(&self) -> &SessionShape {
        &self.shape
    }

    pub(crate) fn images(&self) -> &DecodeImages<'device> {
        &self.images
    }

    /// How many references a picture may use.
    pub(crate) fn max_active_references(&self) -> u32 {
        self.limits.capabilities.max_active_reference_pictures
    }

    /// Fails unless the session has `slot` (a picture's own slot).
    pub(crate) fn check_slot(&self, slot: DpbSlot) -> Result<(), GpuError> {
        self.slots.check_slot(slot)
    }

    /// Fails unless this session decoded a picture into `slot` (a
    /// reference).
    pub(crate) fn check_reference(&self, slot: DpbSlot) -> Result<(), GpuError> {
        self.slots.check_decoded(slot)
    }

    /// Copies the slices into the bitstream buffer (growing it when
    /// needed) and returns the range to decode, padded to the device's
    /// size alignment.
    pub(crate) fn upload(&mut self, data: &[u8]) -> Result<vk::DeviceSize, GpuError> {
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

    /// Decodes the uploaded bitstream (`range` bytes) as `command` says
    /// and waits.
    pub(crate) fn decode(
        &mut self,
        command: &DecodeCommand<'_>,
        range: vk::DeviceSize,
    ) -> Result<(), GpuError> {
        let command_buffer = self.commands.begin()?;
        self.record_decode(command_buffer, command, range);
        self.commands.submit_and_wait()?;
        self.started = true;
        self.slots.mark_decoded(command.slot);
        Ok(())
    }

    /// Copies the picture decoded into `slot` to the host.
    pub(crate) fn read_planes(&mut self, slot: DpbSlot) -> Result<FramePlanes, GpuError> {
        self.slots.check_decoded(slot)?;
        let (image, layout) = self.images.output(slot);
        let readback = match &mut self.readback {
            Some(readback) => readback,
            None => self.readback.insert(FrameReadback::new(self.device)?),
        };
        readback.read_planes(image.image(), layout, self.shape.extent, self.shape.format)
    }

    /// The image holding the picture decoded into `slot`, for the
    /// libplacebo stage.
    pub(crate) fn output_source(&self, slot: DpbSlot) -> Result<SourceImage, GpuError> {
        self.slots.check_decoded(slot)?;
        let (image, layout) = self.images.output(slot);
        Ok(SourceImage {
            image: image.image(),
            format: self.shape.format,
            layout,
            usage: self.images.output_usage(),
            extent: self.shape.extent,
        })
    }

    fn record_decode(
        &self,
        command_buffer: vk::CommandBuffer,
        command: &DecodeCommand<'_>,
        range: vk::DeviceSize,
    ) {
        use vulkanalia::vk::DeviceV1_3;
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoDecodeQueueExtensionDeviceCommands;
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let barriers = self.decode_barriers(command.slot);
        let begin = vk::VideoBeginCodingInfoKHR {
            video_session: self.session.session(),
            video_session_parameters: command.parameters,
            reference_slot_count: u32::try_from(command.begin_slots.len())
                .expect("at most 17 slots"),
            reference_slots: command.begin_slots.as_ptr(),
            ..Default::default()
        };
        let reset =
            vk::VideoCodingControlInfoKHR::builder().flags(vk::VideoCodingControlFlagsKHR::RESET);
        let decode = vk::VideoDecodeInfoKHR {
            src_buffer: self.bitstream.buffer(),
            src_buffer_offset: 0,
            src_buffer_range: range,
            ..command.decode
        };
        let raw = self.device.device();
        // SAFETY: the buffer is recording on the decode queue; the
        // structures `command` points to outlive these calls; slot indexes
        // are below the session's slot count; the barriers lay the images
        // out for video decode.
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

    /// The DPB images laid out on first use, and the output image of
    /// `slot` (whose old contents were read back or are not wanted).
    fn decode_barriers(&self, slot: DpbSlot) -> Vec<vk::ImageMemoryBarrier2> {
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
            let (output, layout) = self.images.output(slot);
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

/// `extent`, unless it is odd: Vulkan's 4:2:0 images have even sizes
/// (VUID-VkImageCreateInfo-format-04712), and AV1 and VP9 allow odd ones.
/// Such video is left to ffmpeg.
pub(crate) fn even_extent(extent: vk::Extent2D, codec: &str) -> Result<vk::Extent2D, GpuError> {
    if extent.width % 2 == 1 || extent.height % 2 == 1 {
        return Err(GpuError::NotSupported(format!(
            "{codec} at the odd size {}x{}",
            extent.width, extent.height
        )));
    }
    Ok(extent)
}

/// Fails unless there are slices and each offset lies inside
/// `bitstream`.
pub(crate) fn check_slices(bitstream: &[u8], offsets: &[u32]) -> Result<(), GpuError> {
    if offsets.is_empty() {
        return Err(GpuError::InvalidPicture("no slices".to_owned()));
    }
    for offset in offsets {
        if usize::try_from(*offset).map_or(true, |offset| offset >= bitstream.len()) {
            return Err(GpuError::InvalidPicture(format!(
                "slice offset {offset} past the {} bitstream bytes",
                bitstream.len()
            )));
        }
    }
    Ok(())
}

/// A session of `shape`, if the profile allows.
fn new_session<'device, C>(
    device: &'device VideoDevice,
    profile: &VideoProfile<C>,
    limits: &DecodeLimits,
    shape: &SessionShape,
) -> Result<VideoSession<'device>, GpuError> {
    use vulkanalia::vk::HasBuilder;

    let capabilities = &limits.capabilities;
    let slots = u32::try_from(shape.slot_count).unwrap_or(u32::MAX);
    if slots > capabilities.max_dpb_slots {
        return Err(GpuError::NotSupported(format!(
            "{} DPB slots (the device has {})",
            shape.slot_count, capabilities.max_dpb_slots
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
    let format = shape.format.format();
    let info = vk::VideoSessionCreateInfoKHR::builder()
        .queue_family_index(device.decode_queue().family)
        .video_profile(profile.profile())
        .picture_format(format)
        .max_coded_extent(shape.extent)
        .reference_picture_format(format)
        .max_dpb_slots(slots)
        .max_active_reference_pictures(active_references)
        .std_header_version(&capabilities.std_header_version);
    VideoSession::new(device, &info)
}
