//! `HevcEncodeInfo`: the Vulkan structures for encoding one HEVC
//! picture, kept together (boxed) because they point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::vulkan::encode_session::PictureEncodeInfo;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `STD_VIDEO_H265_NO_REFERENCE_PICTURE` (bound as a `u32`): an empty
/// list entry.
const NO_REFERENCE: u8 = 0xFF;

/// Merge candidates per prediction unit: the most the specification
/// allows.
const MAX_MERGE_CANDIDATES: u8 = 5;

/// A picture in a DPB slot (a layer of the DPB image), as later pictures
/// refer to it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HevcReference {
    pub(crate) slot: u8,
    /// `PicOrderCntVal`: pictures since the last IDR picture.
    pub(crate) order: i32,
    pub(crate) idr: bool,
}

/// What one encode writes: the picture's own slot (reconstructed for the
/// next picture to refer to), its reference (none for an IDR picture),
/// and the quantiser without rate control.
pub(crate) struct HevcPictureSetup {
    pub(crate) current: HevcReference,
    pub(crate) reference: Option<HevcReference>,
    pub(crate) constant_qp: i32,
    pub(crate) extent: vk::Extent2D,
    /// The DPB image's array view.
    pub(crate) dpb_view: vk::ImageView,
}

pub(crate) struct HevcEncodeInfo {
    inner: Box<Inner>,
}

struct Inner {
    setup_std: video::StdVideoEncodeH265ReferenceInfo,
    setup_dpb: vk::VideoEncodeH265DpbSlotInfoKHR,
    setup_resource: vk::VideoPictureResourceInfoKHR,
    setup_slot: vk::VideoReferenceSlotInfoKHR,
    reference_std: video::StdVideoEncodeH265ReferenceInfo,
    reference_dpb: vk::VideoEncodeH265DpbSlotInfoKHR,
    reference_resource: vk::VideoPictureResourceInfoKHR,
    /// For `vkCmdBeginVideoCodingKHR`: the setup slot as not yet active
    /// (index -1), then the reference, if any.
    begin_slots: [vk::VideoReferenceSlotInfoKHR; 2],
    reference_slots: [vk::VideoReferenceSlotInfoKHR; 1],
    has_reference: bool,
    lists: video::StdVideoEncodeH265ReferenceListsInfo,
    short_term: video::StdVideoH265ShortTermRefPicSet,
    slice_header: video::StdVideoEncodeH265SliceSegmentHeader,
    slice: vk::VideoEncodeH265NaluSliceSegmentInfoKHR,
    picture_std: video::StdVideoEncodeH265PictureInfo,
    picture: vk::VideoEncodeH265PictureInfoKHR,
}

impl HevcEncodeInfo {
    pub(crate) fn new(setup: &HevcPictureSetup) -> Self {
        let current = setup.current;
        let reference = setup.reference.unwrap_or(current);
        let mut inner = Box::new(Inner {
            setup_std: std_reference(current),
            setup_dpb: vk::VideoEncodeH265DpbSlotInfoKHR::default(),
            setup_resource: resource(setup, current.slot),
            setup_slot: vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(current.slot),
                ..Default::default()
            },
            reference_std: std_reference(reference),
            reference_dpb: vk::VideoEncodeH265DpbSlotInfoKHR::default(),
            reference_resource: resource(setup, reference.slot),
            begin_slots: [vk::VideoReferenceSlotInfoKHR::default(); 2],
            reference_slots: [vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(reference.slot),
                ..Default::default()
            }],
            has_reference: setup.reference.is_some(),
            lists: reference_lists(setup.reference),
            short_term: short_term_set(setup.reference.is_some()),
            slice_header: slice_header(setup.reference.is_some()),
            slice: vk::VideoEncodeH265NaluSliceSegmentInfoKHR {
                constant_qp: setup.constant_qp,
                ..Default::default()
            },
            picture_std: picture_info(setup.current),
            picture: vk::VideoEncodeH265PictureInfoKHR {
                nalu_slice_segment_entry_count: 1,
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
        inner_ref.slice.std_slice_segment_header = &raw const inner_ref.slice_header;
        inner_ref.picture_std.pRefLists = &raw const inner_ref.lists;
        inner_ref.picture_std.pShortTermRefPicSet = &raw const inner_ref.short_term;
        inner_ref.picture.nalu_slice_segment_entries = &raw const inner_ref.slice;
        inner_ref.picture.std_picture_info = &raw const inner_ref.picture_std;
        Self { inner }
    }
}

impl PictureEncodeInfo for HevcEncodeInfo {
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

fn std_reference(reference: HevcReference) -> video::StdVideoEncodeH265ReferenceInfo {
    let mut std = video::StdVideoEncodeH265ReferenceInfo::zeroed();
    std.pic_type = picture_type(reference);
    std.PicOrderCntVal = reference.order;
    std
}

fn picture_type(picture: HevcReference) -> video::StdVideoH265PictureType {
    if picture.idr {
        video::STD_VIDEO_H265_PICTURE_TYPE_IDR
    } else {
        video::STD_VIDEO_H265_PICTURE_TYPE_P
    }
}

fn resource(setup: &HevcPictureSetup, slot: u8) -> vk::VideoPictureResourceInfoKHR {
    vk::VideoPictureResourceInfoKHR {
        coded_extent: setup.extent,
        base_array_layer: u32::from(slot),
        image_view_binding: setup.dpb_view,
        ..Default::default()
    }
}

/// List 0 holds the reference (if any); list 1 is empty.
fn reference_lists(
    reference: Option<HevcReference>,
) -> video::StdVideoEncodeH265ReferenceListsInfo {
    let mut lists = video::StdVideoEncodeH265ReferenceListsInfo::zeroed();
    lists.RefPicList0 = [NO_REFERENCE; 15];
    lists.RefPicList1 = [NO_REFERENCE; 15];
    if let Some(reference) = reference {
        lists.RefPicList0[0] = reference.slot;
    }
    lists
}

/// The slice header's short-term set: the picture one before, used by
/// this one (for a P picture); empty for an IDR picture.
fn short_term_set(has_reference: bool) -> video::StdVideoH265ShortTermRefPicSet {
    let mut set = video::StdVideoH265ShortTermRefPicSet::zeroed();
    if has_reference {
        set.num_negative_pics = 1;
        // A difference of 1.
        set.delta_poc_s0_minus1[0] = 0;
        set.used_by_curr_pic_s0_flag = 1;
    }
    set
}

/// One slice segment: P when the picture has a reference, else I.
fn slice_header(has_reference: bool) -> video::StdVideoEncodeH265SliceSegmentHeader {
    let mut flags = video::StdVideoEncodeH265SliceSegmentHeaderFlags::zeroed();
    flags.set_first_slice_segment_in_pic_flag(1);
    flags.set_slice_sao_luma_flag(1);
    flags.set_slice_sao_chroma_flag(1);
    flags.set_slice_loop_filter_across_slices_enabled_flag(1);
    let mut header = video::StdVideoEncodeH265SliceSegmentHeader::zeroed();
    header.flags = flags;
    header.slice_type = if has_reference {
        video::STD_VIDEO_H265_SLICE_TYPE_P
    } else {
        video::STD_VIDEO_H265_SLICE_TYPE_I
    };
    header.MaxNumMergeCand = MAX_MERGE_CANDIDATES;
    header
}

fn picture_info(current: HevcReference) -> video::StdVideoEncodeH265PictureInfo {
    let mut flags = video::StdVideoEncodeH265PictureInfoFlags::zeroed();
    flags.set_is_reference(1);
    flags.set_IrapPicFlag(u32::from(current.idr));
    flags.set_pic_output_flag(1);
    let mut std = video::StdVideoEncodeH265PictureInfo::zeroed();
    std.flags = flags;
    std.pic_type = picture_type(current);
    std.PicOrderCntVal = current.order;
    std
}
