//! `H264DecodeInfo`: what `vkCmdBeginVideoCodingKHR` and
//! `vkCmdDecodeVideoKHR` need for one picture, with every structure they
//! point to.

use std::marker::PhantomData;

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::h264::H264Picture;
use crate::h264::OrderCounts;
use crate::h264::ReferenceKind;
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// The structures of one decode. The vectors are filled once and never
/// grow, and the boxes never move their contents, so the pointers between
/// them stay valid when this moves; `'picture` covers the slice offsets.
pub(crate) struct H264DecodeInfo<'picture> {
    _std_references: Vec<video::StdVideoDecodeH264ReferenceInfo>,
    _slot_infos: Vec<vk::VideoDecodeH264DpbSlotInfoKHR>,
    _resources: Vec<vk::VideoPictureResourceInfoKHR>,
    /// The references, then the picture's own (setup) slot.
    slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    /// As `slots`, with the setup slot not yet active (index -1).
    begin_slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    _std_picture: Box<video::StdVideoDecodeH264PictureInfo>,
    h264_picture: Box<vk::VideoDecodeH264PictureInfoKHR>,
    output: vk::VideoPictureResourceInfoKHR,
    _picture: PhantomData<&'picture H264Picture>,
}

impl<'picture> H264DecodeInfo<'picture> {
    pub(crate) fn new(
        picture: &'picture H264Picture,
        images: &DecodeImages<'_>,
        extent: vk::Extent2D,
    ) -> Self {
        let resource = |view| vk::VideoPictureResourceInfoKHR {
            coded_offset: vk::Offset2D::default(),
            coded_extent: extent,
            base_array_layer: 0,
            image_view_binding: view,
            ..Default::default()
        };
        let count = picture.references.len() + 1;
        let mut std_references = Vec::with_capacity(count);
        let mut resources = Vec::with_capacity(count);
        let mut slot_indexes = Vec::with_capacity(count);
        for reference in &picture.references {
            std_references.push(std_reference(reference.kind, reference.order));
            resources.push(resource(images.dpb(reference.slot).view()));
            slot_indexes.push(i32::from(reference.slot.0));
        }
        // The picture's own slot, set up by the decode.
        let own = ReferenceKind::ShortTerm {
            frame_num: picture.frame_num,
        };
        std_references.push(std_reference(own, picture.order));
        resources.push(resource(images.dpb(picture.slot).view()));
        slot_indexes.push(i32::from(picture.slot.0));

        let mut slot_infos = Vec::with_capacity(std_references.len());
        for info in &std_references {
            slot_infos.push(vk::VideoDecodeH264DpbSlotInfoKHR {
                std_reference_info: info,
                ..Default::default()
            });
        }
        let slots = reference_slots(&slot_infos, &resources, &slot_indexes);
        let mut begin_slots = slots.clone();
        if let Some(setup) = begin_slots.last_mut() {
            setup.slot_index = -1;
        }

        let std_picture = Box::new(std_picture_info(picture));
        let h264_picture = Box::new(vk::VideoDecodeH264PictureInfoKHR {
            std_picture_info: &raw const *std_picture,
            slice_count: u32::try_from(picture.slice_offsets.len()).expect("slices fit in u32"),
            slice_offsets: picture.slice_offsets.as_ptr(),
            ..Default::default()
        });
        Self {
            _std_references: std_references,
            _slot_infos: slot_infos,
            _resources: resources,
            slots,
            begin_slots,
            _std_picture: std_picture,
            h264_picture,
            output: resource(images.output(picture.slot).0.view()),
            _picture: PhantomData,
        }
    }

    /// The reference slots to bind at the start of video coding.
    pub(crate) fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR] {
        &self.begin_slots
    }

    /// The decode command's info; it points into `self`.
    pub(crate) fn decode_info(
        &self,
        source: vk::Buffer,
        range: vk::DeviceSize,
    ) -> vk::VideoDecodeInfoKHR {
        let (references, setup) = self.slots.split_at(self.slots.len() - 1);
        vk::VideoDecodeInfoKHR {
            next: (&raw const *self.h264_picture).cast(),
            src_buffer: source,
            src_buffer_offset: 0,
            src_buffer_range: range,
            dst_picture_resource: self.output,
            setup_reference_slot: setup.as_ptr(),
            reference_slot_count: u32::try_from(references.len()).expect("at most 17 slots"),
            reference_slots: references.as_ptr(),
            ..Default::default()
        }
    }
}

/// The reference slot infos, each pointing at its DPB slot info and
/// picture resource (which must outlive them).
fn reference_slots(
    slot_infos: &[vk::VideoDecodeH264DpbSlotInfoKHR],
    resources: &[vk::VideoPictureResourceInfoKHR],
    slot_indexes: &[i32],
) -> Vec<vk::VideoReferenceSlotInfoKHR> {
    let mut slots = Vec::with_capacity(slot_infos.len());
    for index in 0..slot_infos.len() {
        slots.push(vk::VideoReferenceSlotInfoKHR {
            next: (&raw const slot_infos[index]).cast(),
            slot_index: slot_indexes[index],
            picture_resource: &resources[index],
            ..Default::default()
        });
    }
    slots
}

/// A reference picture's std info; FrameNum is LongTermFrameIdx for a
/// long-term reference.
fn std_reference(
    kind: ReferenceKind,
    order: OrderCounts,
) -> video::StdVideoDecodeH264ReferenceInfo {
    let mut info = video::StdVideoDecodeH264ReferenceInfo::zeroed();
    let frame_num = match kind {
        ReferenceKind::ShortTerm { frame_num } => frame_num,
        ReferenceKind::LongTerm {
            long_term_frame_idx,
        } => {
            info.flags.set_used_for_long_term_reference(1);
            long_term_frame_idx
        }
    };
    info.FrameNum = u16::try_from(frame_num).unwrap_or(u16::MAX);
    info.PicOrderCnt = [order.top, order.bottom];
    info
}

fn std_picture_info(picture: &H264Picture) -> video::StdVideoDecodeH264PictureInfo {
    let mut info = video::StdVideoDecodeH264PictureInfo::zeroed();
    info.flags.set_is_intra(picture.is_intra.into());
    info.flags
        .set_IdrPicFlag(picture.idr_pic_id.is_some().into());
    info.flags.set_is_reference(picture.is_reference.into());
    info.seq_parameter_set_id = picture.sps.seq_parameter_set_id;
    info.pic_parameter_set_id = picture.pps.pic_parameter_set_id;
    info.frame_num = u16::try_from(picture.frame_num).unwrap_or(u16::MAX);
    info.idr_pic_id = picture.idr_pic_id.unwrap_or(0);
    info.PicOrderCnt = [picture.order.top, picture.order.bottom];
    info
}
