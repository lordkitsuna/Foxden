//! `H264EncodeInfo`: the Vulkan structures for encoding one picture, kept
//! together (boxed) because they point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::vulkan::encode_session::PictureEncodeInfo;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `STD_VIDEO_H264_NO_REFERENCE_PICTURE` (bound as a `u32`): an empty
/// list entry.
const NO_REFERENCE: u8 = 0xFF;

/// A picture in a DPB slot (a layer of the DPB image), as later pictures
/// refer to it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EncodedReference {
    pub(crate) slot: u8,
    pub(crate) frame_num: u32,
    pub(crate) order: i32,
    pub(crate) idr: bool,
}

/// What one encode writes: the picture's own slot (reconstructed for the
/// next picture to refer to), its reference (none for an IDR picture),
/// its IDR id when it is one, and the quantiser without rate control.
pub(crate) struct PictureSetup {
    pub(crate) current: EncodedReference,
    pub(crate) reference: Option<EncodedReference>,
    pub(crate) idr_pic_id: u16,
    pub(crate) constant_qp: i32,
    pub(crate) extent: vk::Extent2D,
    /// The DPB image's array view.
    pub(crate) dpb_view: vk::ImageView,
}

pub(crate) struct H264EncodeInfo {
    inner: Box<Inner>,
}

struct Inner {
    setup_std: video::StdVideoEncodeH264ReferenceInfo,
    setup_dpb: vk::VideoEncodeH264DpbSlotInfoKHR,
    setup_resource: vk::VideoPictureResourceInfoKHR,
    setup_slot: vk::VideoReferenceSlotInfoKHR,
    reference_std: video::StdVideoEncodeH264ReferenceInfo,
    reference_dpb: vk::VideoEncodeH264DpbSlotInfoKHR,
    reference_resource: vk::VideoPictureResourceInfoKHR,
    /// For `vkCmdBeginVideoCodingKHR`: the setup slot as not yet active
    /// (index -1), then the reference, if any.
    begin_slots: [vk::VideoReferenceSlotInfoKHR; 2],
    reference_slots: [vk::VideoReferenceSlotInfoKHR; 1],
    has_reference: bool,
    lists: video::StdVideoEncodeH264ReferenceListsInfo,
    slice_header: video::StdVideoEncodeH264SliceHeader,
    slice: vk::VideoEncodeH264NaluSliceInfoKHR,
    picture_std: video::StdVideoEncodeH264PictureInfo,
    picture: vk::VideoEncodeH264PictureInfoKHR,
}

fn std_reference(reference: EncodedReference) -> video::StdVideoEncodeH264ReferenceInfo {
    let mut std = video::StdVideoEncodeH264ReferenceInfo::zeroed();
    std.primary_pic_type = picture_type(&reference);
    std.FrameNum = reference.frame_num;
    std.PicOrderCnt = reference.order;
    std
}

fn picture_type(picture: &EncodedReference) -> video::StdVideoH264PictureType {
    if picture.idr {
        video::STD_VIDEO_H264_PICTURE_TYPE_IDR
    } else {
        video::STD_VIDEO_H264_PICTURE_TYPE_P
    }
}

fn resource(setup: &PictureSetup, slot: u8) -> vk::VideoPictureResourceInfoKHR {
    vk::VideoPictureResourceInfoKHR {
        coded_extent: setup.extent,
        base_array_layer: u32::from(slot),
        image_view_binding: setup.dpb_view,
        ..Default::default()
    }
}

impl H264EncodeInfo {
    pub(crate) fn new(setup: &PictureSetup) -> Self {
        let current = setup.current;
        let reference = setup.reference.unwrap_or(current);
        let mut inner = Box::new(Inner {
            setup_std: std_reference(current),
            setup_dpb: vk::VideoEncodeH264DpbSlotInfoKHR::default(),
            setup_resource: resource(setup, current.slot),
            setup_slot: vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(current.slot),
                ..Default::default()
            },
            reference_std: std_reference(reference),
            reference_dpb: vk::VideoEncodeH264DpbSlotInfoKHR::default(),
            reference_resource: resource(setup, reference.slot),
            begin_slots: [vk::VideoReferenceSlotInfoKHR::default(); 2],
            reference_slots: [vk::VideoReferenceSlotInfoKHR {
                slot_index: i32::from(reference.slot),
                ..Default::default()
            }],
            has_reference: setup.reference.is_some(),
            lists: reference_lists(setup.reference),
            slice_header: slice_header(setup.reference),
            slice: vk::VideoEncodeH264NaluSliceInfoKHR {
                constant_qp: setup.constant_qp,
                ..Default::default()
            },
            picture_std: picture_info(setup),
            picture: vk::VideoEncodeH264PictureInfoKHR {
                nalu_slice_entry_count: 1,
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
        inner_ref.slice.std_slice_header = &raw const inner_ref.slice_header;
        inner_ref.picture_std.pRefLists = &raw const inner_ref.lists;
        inner_ref.picture.nalu_slice_entries = &raw const inner_ref.slice;
        inner_ref.picture.std_picture_info = &raw const inner_ref.picture_std;
        Self { inner }
    }
}

impl PictureEncodeInfo for H264EncodeInfo {
    /// The slots `vkCmdBeginVideoCodingKHR` names, valid while `self`
    /// lives.
    fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR] {
        let count = if self.inner.has_reference { 2 } else { 1 };
        &self.inner.begin_slots[..count]
    }

    /// The encode command's info, writing into `buffer` (up to `range`
    /// bytes) from the picture `source`; valid while `self` lives.
    fn encode_info(
        &self,
        buffer: vk::Buffer,
        range: vk::DeviceSize,
        source: vk::VideoPictureResourceInfoKHR,
    ) -> vk::VideoEncodeInfoKHR {
        let inner = &*self.inner;
        let reference_count = u32::from(inner.has_reference);
        vk::VideoEncodeInfoKHR {
            next: (&raw const inner.picture).cast(),
            dst_buffer: buffer,
            dst_buffer_offset: 0,
            dst_buffer_range: range,
            src_picture_resource: source,
            setup_reference_slot: &raw const inner.setup_slot,
            reference_slot_count: reference_count,
            reference_slots: inner.reference_slots.as_ptr(),
            ..Default::default()
        }
    }
}

/// List 0 holds the reference (if any); list 1 is empty.
fn reference_lists(
    reference: Option<EncodedReference>,
) -> video::StdVideoEncodeH264ReferenceListsInfo {
    let mut lists = video::StdVideoEncodeH264ReferenceListsInfo::zeroed();
    lists.RefPicList0 = [NO_REFERENCE; 32];
    lists.RefPicList1 = [NO_REFERENCE; 32];
    if let Some(reference) = reference {
        lists.RefPicList0[0] = reference.slot;
    }
    lists
}

/// A P slice when the picture has a reference, else an I slice.
fn slice_header(reference: Option<EncodedReference>) -> video::StdVideoEncodeH264SliceHeader {
    let mut header = video::StdVideoEncodeH264SliceHeader::zeroed();
    header.slice_type = if reference.is_some() {
        video::STD_VIDEO_H264_SLICE_TYPE_P
    } else {
        video::STD_VIDEO_H264_SLICE_TYPE_I
    };
    header.cabac_init_idc = video::STD_VIDEO_H264_CABAC_INIT_IDC_0;
    // "Disabling disabled": the deblocking filter runs.
    header.disable_deblocking_filter_idc =
        video::STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_DISABLED;
    header
}

fn picture_info(setup: &PictureSetup) -> video::StdVideoEncodeH264PictureInfo {
    let idr = setup.current.idr;
    let mut flags = video::StdVideoEncodeH264PictureInfoFlags::zeroed();
    flags.set_IdrPicFlag(u32::from(idr));
    flags.set_is_reference(1);
    let mut std = video::StdVideoEncodeH264PictureInfo::zeroed();
    std.flags = flags;
    std.idr_pic_id = setup.idr_pic_id;
    std.primary_pic_type = picture_type(&setup.current);
    std.frame_num = setup.current.frame_num;
    std.PicOrderCnt = setup.current.order;
    std
}
