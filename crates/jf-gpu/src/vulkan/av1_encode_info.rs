//! `Av1EncodeInfo`: the Vulkan structures for encoding one AV1 frame,
//! kept together (boxed) because they point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::vulkan::encode_session::PictureEncodeInfo;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// AV1's reference frame slots (`NUM_REF_FRAMES`).
pub(crate) const REFERENCE_SLOTS: usize = 8;

/// `primary_ref_frame` when no reference lends its probabilities.
const PRIMARY_REF_NONE: u8 = 7;

/// A frame in a DPB slot (a layer of the DPB image), as later frames
/// refer to it. AV1's reference slot of the same number holds it too.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Av1Reference {
    pub(crate) slot: u8,
    /// Frames since the last key frame, modulo 2^8.
    pub(crate) order_hint: u8,
    pub(crate) key: bool,
}

/// What one encode writes: the frame's own slot (reconstructed for the
/// next frame to refer to), its reference (none for a key frame), the
/// order hints AV1's reference slots hold before it, and the q index
/// without rate control.
pub(crate) struct Av1FrameSetup {
    pub(crate) current: Av1Reference,
    pub(crate) reference: Option<Av1Reference>,
    /// The reference name (0 for LAST_FRAME, …) the reference goes by.
    pub(crate) reference_name: usize,
    pub(crate) slot_order_hints: [u8; REFERENCE_SLOTS],
    pub(crate) constant_q_index: u32,
    /// The frame size.
    pub(crate) extent: vk::Extent2D,
    /// The DPB image's array view.
    pub(crate) dpb_view: vk::ImageView,
}

pub(crate) struct Av1EncodeInfo {
    inner: Box<Inner>,
}

struct Inner {
    setup_std: video::StdVideoEncodeAV1ReferenceInfo,
    setup_dpb: vk::VideoEncodeAV1DpbSlotInfoKHR,
    setup_resource: vk::VideoPictureResourceInfoKHR,
    setup_slot: vk::VideoReferenceSlotInfoKHR,
    reference_std: video::StdVideoEncodeAV1ReferenceInfo,
    reference_dpb: vk::VideoEncodeAV1DpbSlotInfoKHR,
    reference_resource: vk::VideoPictureResourceInfoKHR,
    /// For `vkCmdBeginVideoCodingKHR`: the setup slot as not yet active
    /// (index -1), then the reference, if any.
    begin_slots: [vk::VideoReferenceSlotInfoKHR; 2],
    reference_slots: [vk::VideoReferenceSlotInfoKHR; 1],
    has_reference: bool,
    quantization: video::StdVideoAV1Quantization,
    picture_std: video::StdVideoEncodeAV1PictureInfo,
    picture: vk::VideoEncodeAV1PictureInfoKHR,
}

impl Av1EncodeInfo {
    pub(crate) fn new(setup: &Av1FrameSetup) -> Self {
        let current = setup.current;
        let reference = setup.reference.unwrap_or(current);
        let has_reference = setup.reference.is_some();
        let (prediction_mode, rate_control_group) = modes(has_reference);
        let mut inner = Box::new(Inner {
            setup_std: std_reference(current),
            setup_dpb: vk::VideoEncodeAV1DpbSlotInfoKHR::default(),
            setup_resource: resource(setup, current.slot),
            setup_slot: vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(current.slot),
                ..Default::default()
            },
            reference_std: std_reference(reference),
            reference_dpb: vk::VideoEncodeAV1DpbSlotInfoKHR::default(),
            reference_resource: resource(setup, reference.slot),
            begin_slots: [vk::VideoReferenceSlotInfoKHR::default(); 2],
            reference_slots: [vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(reference.slot),
                ..Default::default()
            }],
            has_reference,
            quantization: video::StdVideoAV1Quantization::zeroed(),
            picture_std: picture_info(setup),
            picture: vk::VideoEncodeAV1PictureInfoKHR {
                prediction_mode,
                rate_control_group,
                constant_q_index: setup.constant_q_index,
                reference_name_slot_indices: reference_names(setup.reference, setup.reference_name),
                ..Default::default()
            },
        });
        // The box does not move its contents, so these stay valid.
        let inner_ref = &mut *inner;
        inner_ref.setup_dpb.std_reference_info = &raw const inner_ref.setup_std;
        inner_ref.setup_slot.next = (&raw const inner_ref.setup_dpb).cast();
        inner_ref.setup_slot.picture_resource = &raw const inner_ref.setup_resource;
        inner_ref.reference_dpb.std_reference_info = &raw const inner_ref.reference_std;
        inner_ref.reference_slots[0].next = (&raw const inner_ref.reference_dpb).cast();
        inner_ref.reference_slots[0].picture_resource = &raw const inner_ref.reference_resource;
        inner_ref.begin_slots[0] = vk::VideoReferenceSlotInfoKHR {
            slot_index: -1,
            picture_resource: &raw const inner_ref.setup_resource,
            ..Default::default()
        };
        inner_ref.begin_slots[1] = vk::VideoReferenceSlotInfoKHR {
            slot_index: i32::from(reference.slot),
            picture_resource: &raw const inner_ref.reference_resource,
            ..Default::default()
        };
        inner_ref.picture_std.pQuantization = &raw const inner_ref.quantization;
        inner_ref.picture.std_picture_info = &raw const inner_ref.picture_std;
        Self { inner }
    }
}

impl PictureEncodeInfo for Av1EncodeInfo {
    fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR] {
        let count = if self.inner.has_reference { 2 } else { 1 };
        &self.inner.begin_slots[..count]
    }

    fn encode_info(
        &self,
        buffer: vk::Buffer,
        range: vk::DeviceSize,
        source: vk::VideoPictureResourceInfoKHR,
    ) -> vk::VideoEncodeInfoKHR {
        let inner = &*self.inner;
        vk::VideoEncodeInfoKHR {
            next: (&raw const inner.picture).cast(),
            dst_buffer: buffer,
            dst_buffer_offset: 0,
            dst_buffer_range: range,
            src_picture_resource: source,
            setup_reference_slot: &raw const inner.setup_slot,
            reference_slot_count: u32::from(inner.has_reference),
            reference_slots: inner.reference_slots.as_ptr(),
            ..Default::default()
        }
    }
}

/// The DPB slot of each reference name: the reference under `name` (one
/// the device takes for single reference prediction), none for others.
fn reference_names(
    reference: Option<Av1Reference>,
    name: usize,
) -> [i32; vk::MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR] {
    let mut slots = [-1; vk::MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR];
    if let Some(reference) = reference {
        slots[name] = i32::from(reference.slot);
    }
    slots
}

/// How a frame predicts and which rate control group it belongs to.
fn modes(
    has_reference: bool,
) -> (
    vk::VideoEncodeAV1PredictionModeKHR,
    vk::VideoEncodeAV1RateControlGroupKHR,
) {
    if has_reference {
        (
            vk::VideoEncodeAV1PredictionModeKHR::VIDEO_ENCODE_AV1_PREDICTION_MODE_SINGLE_REFERENCE,
            vk::VideoEncodeAV1RateControlGroupKHR::VIDEO_ENCODE_AV1_RATE_CONTROL_GROUP_PREDICTIVE,
        )
    } else {
        (
            vk::VideoEncodeAV1PredictionModeKHR::VIDEO_ENCODE_AV1_PREDICTION_MODE_INTRA_ONLY,
            vk::VideoEncodeAV1RateControlGroupKHR::VIDEO_ENCODE_AV1_RATE_CONTROL_GROUP_INTRA,
        )
    }
}

fn frame_type(frame: Av1Reference) -> video::StdVideoAV1FrameType {
    if frame.key {
        video::STD_VIDEO_AV1_FRAME_TYPE_KEY
    } else {
        video::STD_VIDEO_AV1_FRAME_TYPE_INTER
    }
}

fn std_reference(reference: Av1Reference) -> video::StdVideoEncodeAV1ReferenceInfo {
    let mut std = video::StdVideoEncodeAV1ReferenceInfo::zeroed();
    std.frame_type = frame_type(reference);
    std.OrderHint = reference.order_hint;
    std
}

fn resource(setup: &Av1FrameSetup, slot: u8) -> vk::VideoPictureResourceInfoKHR {
    vk::VideoPictureResourceInfoKHR {
        coded_extent: setup.extent,
        base_array_layer: u32::from(slot),
        image_view_binding: setup.dpb_view,
        ..Default::default()
    }
}

/// A shown frame of the coded size: a key frame refreshes every
/// reference slot, an inter frame its own, referring to every name
/// through its reference's slot. No probabilities are inherited.
fn picture_info(setup: &Av1FrameSetup) -> video::StdVideoEncodeAV1PictureInfo {
    let current = setup.current;
    let mut flags = video::StdVideoEncodeAV1PictureInfoFlags::zeroed();
    flags.set_show_frame(1);
    // Implied for a shown key frame (5.9.2).
    flags.set_error_resilient_mode(u32::from(current.key));
    let mut std = video::StdVideoEncodeAV1PictureInfo::zeroed();
    std.flags = flags;
    std.frame_type = frame_type(current);
    std.order_hint = current.order_hint;
    std.primary_ref_frame = PRIMARY_REF_NONE;
    std.refresh_frame_flags = if current.key { 0xFF } else { 1 << current.slot };
    std.render_width_minus_1 =
        u16::try_from(setup.extent.width - 1).expect("the level limits sides to 16384");
    std.render_height_minus_1 =
        u16::try_from(setup.extent.height - 1).expect("the level limits sides to 16384");
    std.interpolation_filter = video::STD_VIDEO_AV1_INTERPOLATION_FILTER_EIGHTTAP;
    std.TxMode = video::STD_VIDEO_AV1_TX_MODE_SELECT;
    std.ref_order_hint = setup.slot_order_hints;
    if let Some(reference) = setup.reference {
        std.ref_frame_idx = [i8::try_from(reference.slot).expect("two DPB slots"); 7];
    }
    std
}
