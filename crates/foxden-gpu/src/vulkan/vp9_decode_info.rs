//! `Vp9DecodeInfo`: what `vkCmdBeginVideoCodingKHR` and
//! `vkCmdDecodeVideoKHR` need for one VP9 frame, with every structure
//! they point to.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::vp9::FrameHeader;
use crate::vp9::FrameKind;
use crate::vp9::Vp9Picture;
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// The std structures the std picture info points to.
struct PictureParts {
    colour: video::StdVideoVP9ColorConfig,
    loop_filter: video::StdVideoVP9LoopFilter,
    segmentation: video::StdVideoVP9Segmentation,
}

/// The structures of one decode. The vectors are filled once and never
/// grow, and the boxes never move their contents, so the pointers between
/// them stay valid when this moves.
pub(crate) struct Vp9DecodeInfo {
    _resources: Vec<vk::VideoPictureResourceInfoKHR>,
    /// The references, then the frame's own (setup) slot.
    slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    /// As `slots`, with the setup slot not yet active (index -1).
    begin_slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    _parts: Box<PictureParts>,
    _std_picture: Box<video::StdVideoDecodeVP9PictureInfo>,
    vp9_picture: Box<vk::VideoDecodeVP9PictureInfoKHR>,
    output: vk::VideoPictureResourceInfoKHR,
}

impl Vp9DecodeInfo {
    pub(crate) fn new(
        picture: &Vp9Picture,
        images: &DecodeImages<'_>,
        extent: vk::Extent2D,
    ) -> Self {
        let mut resources = Vec::with_capacity(picture.references.len() + 1);
        let mut slot_indices = Vec::with_capacity(picture.references.len() + 1);
        for slot in picture.references.iter().chain([&picture.slot]) {
            resources.push(picture_resource(extent, images.dpb(*slot).view()));
            slot_indices.push(i32::from(slot.0));
        }
        let mut slots = Vec::with_capacity(resources.len());
        for (resource, slot_index) in resources.iter().zip(&slot_indices) {
            slots.push(vk::VideoReferenceSlotInfoKHR {
                slot_index: *slot_index,
                picture_resource: resource,
                ..Default::default()
            });
        }
        let mut begin_slots = slots.clone();
        if let Some(setup) = begin_slots.last_mut() {
            setup.slot_index = -1;
        }

        let header = &picture.header;
        let parts = Box::new(PictureParts {
            colour: colour_config(header),
            loop_filter: loop_filter(header),
            segmentation: segmentation(header),
        });
        let mut std_picture = Box::new(std_picture_info(picture));
        std_picture.pColorConfig = &raw const parts.colour;
        std_picture.pLoopFilter = &raw const parts.loop_filter;
        std_picture.pSegmentation = &raw const parts.segmentation;

        let mut reference_name_slot_indices = [-1; 3];
        for (index, slot) in reference_name_slot_indices
            .iter_mut()
            .zip(&picture.reference_slots)
        {
            if let Some(slot) = slot {
                *index = i32::from(slot.0);
            }
        }
        // The bitstream is the frame alone: its uncompressed header, its
        // compressed header, then its tiles.
        let compressed_header_offset = header.uncompressed_header_size;
        let vp9_picture = Box::new(vk::VideoDecodeVP9PictureInfoKHR {
            std_picture_info: &raw const *std_picture,
            reference_name_slot_indices,
            uncompressed_header_offset: 0,
            compressed_header_offset,
            tiles_offset: compressed_header_offset + header.compressed_header_size,
            ..Default::default()
        });
        Self {
            _resources: resources,
            slots,
            begin_slots,
            _parts: parts,
            _std_picture: std_picture,
            vp9_picture,
            output: picture_resource(extent, images.output(picture.slot).0.view()),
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
            next: (&raw const *self.vp9_picture).cast(),
            dst_picture_resource: self.output,
            setup_reference_slot: setup.as_ptr(),
            reference_slot_count: u32::try_from(references.len()).expect("at most 3 slots"),
            reference_slots: references.as_ptr(),
            ..Default::default()
        }
    }
}

fn picture_resource(extent: vk::Extent2D, view: vk::ImageView) -> vk::VideoPictureResourceInfoKHR {
    vk::VideoPictureResourceInfoKHR {
        coded_offset: vk::Offset2D::default(),
        coded_extent: extent,
        base_array_layer: 0,
        image_view_binding: view,
        ..Default::default()
    }
}

fn std_picture_info(picture: &Vp9Picture) -> video::StdVideoDecodeVP9PictureInfo {
    let header = &picture.header;
    let mut info = video::StdVideoDecodeVP9PictureInfo::zeroed();
    let flags = &mut info.flags;
    flags.set_error_resilient_mode(header.error_resilient_mode.into());
    flags.set_intra_only((header.kind == FrameKind::IntraOnly).into());
    flags.set_allow_high_precision_mv(header.allow_high_precision_mv.into());
    flags.set_refresh_frame_context(header.refresh_frame_context.into());
    flags.set_frame_parallel_decoding_mode(header.frame_parallel_decoding_mode.into());
    flags.set_segmentation_enabled(header.segmentation.enabled.into());
    flags.set_show_frame(header.show_frame.into());
    flags.set_UsePrevFrameMvs(picture.use_previous_motion_vectors.into());
    info.profile = video::StdVideoVP9Profile(i32::from(header.profile));
    info.frame_type = video::StdVideoVP9FrameType(i32::from(header.kind != FrameKind::Key));
    info.frame_context_idx = header.frame_context_idx;
    info.reset_frame_context = header.reset_frame_context;
    info.refresh_frame_flags = header.refresh_frame_flags;
    // Bit 1 for `LAST_FRAME`.
    for (index, biased) in header.ref_frame_sign_bias.iter().enumerate() {
        if *biased {
            info.ref_frame_sign_bias_mask |= 1 << (index + 1);
        }
    }
    info.interpolation_filter =
        video::StdVideoVP9InterpolationFilter(header.interpolation_filter as i32);
    let quantization = &header.quantization;
    info.base_q_idx = quantization.base_q_idx;
    info.delta_q_y_dc = quantization.delta_q_y_dc;
    info.delta_q_uv_dc = quantization.delta_q_uv_dc;
    info.delta_q_uv_ac = quantization.delta_q_uv_ac;
    info.tile_cols_log2 = header.tile_cols_log2;
    info.tile_rows_log2 = header.tile_rows_log2;
    info
}

fn colour_config(header: &FrameHeader) -> video::StdVideoVP9ColorConfig {
    let colour = &header.colour;
    let mut info = video::StdVideoVP9ColorConfig::zeroed();
    info.flags.set_color_range(colour.full_range.into());
    info.BitDepth = colour.bit_depth;
    info.subsampling_x = colour.subsampling_x.into();
    info.subsampling_y = colour.subsampling_y.into();
    info.color_space = video::StdVideoVP9ColorSpace(i32::from(colour.colour_space));
    info
}

fn loop_filter(header: &FrameHeader) -> video::StdVideoVP9LoopFilter {
    let filter = &header.loop_filter;
    let mut info = video::StdVideoVP9LoopFilter::zeroed();
    info.flags
        .set_loop_filter_delta_enabled(filter.delta_enabled.into());
    info.flags
        .set_loop_filter_delta_update(filter.delta_update.into());
    info.loop_filter_level = filter.level;
    info.loop_filter_sharpness = filter.sharpness;
    // The deltas in effect are given, so every one counts as sent.
    if filter.delta_update {
        info.update_ref_delta = 0x0F;
        info.update_mode_delta = 0x03;
    }
    info.loop_filter_ref_deltas = filter.ref_deltas;
    info.loop_filter_mode_deltas = filter.mode_deltas;
    info
}

fn segmentation(header: &FrameHeader) -> video::StdVideoVP9Segmentation {
    let segmentation = &header.segmentation;
    let mut info = video::StdVideoVP9Segmentation::zeroed();
    info.flags
        .set_segmentation_update_map(segmentation.update_map.into());
    info.flags
        .set_segmentation_temporal_update(segmentation.temporal_update.into());
    info.flags
        .set_segmentation_update_data(segmentation.update_data.into());
    info.flags
        .set_segmentation_abs_or_delta_update(segmentation.abs_or_delta_update.into());
    info.segmentation_tree_probs = segmentation.tree_probs;
    info.segmentation_pred_prob = segmentation.pred_probs;
    for (enabled, features) in info
        .FeatureEnabled
        .iter_mut()
        .zip(&segmentation.feature_enabled)
    {
        for (feature, on) in features.iter().enumerate() {
            if *on {
                *enabled |= 1 << feature;
            }
        }
    }
    info.FeatureData = segmentation.feature_data;
    info
}
