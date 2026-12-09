//! `H265DecodeInfo`: what `vkCmdBeginVideoCodingKHR` and
//! `vkCmdDecodeVideoKHR` need for one HEVC picture, with every structure
//! they point to.

use std::marker::PhantomData;

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::dpb_slot::DpbSlot;
use crate::hevc::HevcPicture;
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// An unused entry of the std picture info's reference sets.
const NO_SLOT: u8 = 0xFF;

/// The structures of one decode. The vectors are filled once and never
/// grow, and the boxes never move their contents, so the pointers between
/// them stay valid when this moves; `'picture` covers the slice offsets.
pub(crate) struct H265DecodeInfo<'picture> {
    _std_references: Vec<video::StdVideoDecodeH265ReferenceInfo>,
    _slot_infos: Vec<vk::VideoDecodeH265DpbSlotInfoKHR>,
    _resources: Vec<vk::VideoPictureResourceInfoKHR>,
    /// The references, then the picture's own (setup) slot.
    slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    /// As `slots`, with the setup slot not yet active (index -1).
    begin_slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    _std_picture: Box<video::StdVideoDecodeH265PictureInfo>,
    h265_picture: Box<vk::VideoDecodeH265PictureInfoKHR>,
    output: vk::VideoPictureResourceInfoKHR,
    _picture: PhantomData<&'picture HevcPicture>,
}

impl<'picture> H265DecodeInfo<'picture> {
    pub(crate) fn new(
        picture: &'picture HevcPicture,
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
            std_references.push(std_reference(reference.order, reference.long_term));
            resources.push(resource(images.dpb(reference.slot).view()));
            slot_indexes.push(i32::from(reference.slot.0));
        }
        // The picture's own slot, set up by the decode.
        std_references.push(std_reference(picture.order, false));
        resources.push(resource(images.dpb(picture.slot).view()));
        slot_indexes.push(i32::from(picture.slot.0));

        let mut slot_infos = Vec::with_capacity(std_references.len());
        for info in &std_references {
            slot_infos.push(vk::VideoDecodeH265DpbSlotInfoKHR {
                std_reference_info: info,
                ..Default::default()
            });
        }
        let mut slots = Vec::with_capacity(slot_infos.len());
        for index in 0..slot_infos.len() {
            slots.push(vk::VideoReferenceSlotInfoKHR {
                next: (&raw const slot_infos[index]).cast(),
                slot_index: slot_indexes[index],
                picture_resource: &resources[index],
                ..Default::default()
            });
        }
        let mut begin_slots = slots.clone();
        if let Some(setup) = begin_slots.last_mut() {
            setup.slot_index = -1;
        }

        let std_picture = Box::new(std_picture_info(picture));
        let h265_picture = Box::new(vk::VideoDecodeH265PictureInfoKHR {
            std_picture_info: &raw const *std_picture,
            slice_segment_count: u32::try_from(picture.slice_offsets.len())
                .expect("slices fit in u32"),
            slice_segment_offsets: picture.slice_offsets.as_ptr(),
            ..Default::default()
        });
        Self {
            _std_references: std_references,
            _slot_infos: slot_infos,
            _resources: resources,
            slots,
            begin_slots,
            _std_picture: std_picture,
            h265_picture,
            output: resource(images.output(picture.slot).0.view()),
            _picture: PhantomData,
        }
    }

    /// The reference slots to bind at the start of video coding.
    pub(crate) fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR] {
        &self.begin_slots
    }

    /// The decode command's info but its source; it points into `self`.
    pub(crate) fn decode_info(&self) -> vk::VideoDecodeInfoKHR {
        let (references, setup) = self.slots.split_at(self.slots.len() - 1);
        vk::VideoDecodeInfoKHR {
            next: (&raw const *self.h265_picture).cast(),
            dst_picture_resource: self.output,
            setup_reference_slot: setup.as_ptr(),
            reference_slot_count: u32::try_from(references.len()).expect("at most 17 slots"),
            reference_slots: references.as_ptr(),
            ..Default::default()
        }
    }
}

fn std_reference(order: i32, long_term: bool) -> video::StdVideoDecodeH265ReferenceInfo {
    let mut info = video::StdVideoDecodeH265ReferenceInfo::zeroed();
    info.flags
        .set_used_for_long_term_reference(long_term.into());
    info.PicOrderCntVal = order;
    info
}

fn std_picture_info(picture: &HevcPicture) -> video::StdVideoDecodeH265PictureInfo {
    let header = picture.header();
    let sps = picture.sps();
    let mut info = video::StdVideoDecodeH265PictureInfo::zeroed();
    info.flags.set_IrapPicFlag(picture.is_irap.into());
    info.flags.set_IdrPicFlag(picture.is_idr.into());
    // Every picture's slot is set up; later pictures decide whether it is
    // used.
    info.flags.set_IsReference(1);
    info.flags
        .set_short_term_ref_pic_set_sps_flag(header.short_term_ref_pic_set_sps_flag.into());
    info.sps_video_parameter_set_id = sps.video_parameter_set_id;
    info.pps_seq_parameter_set_id = sps.seq_parameter_set_id;
    info.pps_pic_parameter_set_id = picture.pps().pic_parameter_set_id;
    info.PicOrderCntVal = picture.order;
    // The slice's own set, when it is predicted from one of the SPS's:
    // how many pictures that set has (7.4.8).
    let own = &header.short_term_ref_pic_set;
    if !header.short_term_ref_pic_set_sps_flag && own.inter_ref_pic_set_prediction_flag {
        let reference = usize::from(sps.num_short_term_ref_pic_sets)
            .checked_sub(usize::from(own.delta_idx_minus1) + 1);
        let pictures = reference
            .and_then(|index| sps.short_term_ref_pic_set.get(index))
            .map_or(0, |set| set.num_delta_pocs);
        info.NumDeltaPocsOfRefRpsIdx = u8::try_from(pictures).unwrap_or(u8::MAX);
    }
    if !header.short_term_ref_pic_set_sps_flag {
        info.NumBitsForSTRefPicSetInSlice = u16::try_from(header.st_rps_bits).unwrap_or(u16::MAX);
    }
    info.RefPicSetStCurrBefore = slot_list(&picture.st_curr_before);
    info.RefPicSetStCurrAfter = slot_list(&picture.st_curr_after);
    info.RefPicSetLtCurr = slot_list(&picture.lt_curr);
    info
}

/// Up to eight slots, the rest unused.
fn slot_list(slots: &[DpbSlot]) -> [u8; 8] {
    let mut list = [NO_SLOT; 8];
    for (entry, slot) in list.iter_mut().zip(slots) {
        *entry = slot.0;
    }
    list
}
