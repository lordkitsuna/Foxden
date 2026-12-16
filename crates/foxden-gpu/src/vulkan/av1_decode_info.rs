//! `Av1DecodeInfo`: what `vkCmdBeginVideoCodingKHR` and
//! `vkCmdDecodeVideoKHR` need for one AV1 frame, with every structure
//! they point to.

use cros_codecs::codec::av1::parser::FrameHeaderObu;
use cros_codecs::codec::av1::parser::TileInfo;
use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::av1::Av1Picture;
use crate::av1::Av1Reference;
use crate::vulkan::decode_images::DecodeImages;
use crate::vulkan::std_av1_sequence::narrow;
use crate::vulkan::std_zeroed::StdZeroedExt;

/// `MAX_TILE_COLS` and `MAX_TILE_ROWS`.
const MAX_TILES_PER_SIDE: usize = 64;
/// The largest coded secondary CDEF strength: the specification (and
/// cros-codecs) keeps a coded 3 as 4 (5.9.19), Vulkan wants it as coded.
const MAX_CODED_SECONDARY_STRENGTH: u8 = 3;

/// The std structures the std picture info points to.
struct PictureParts {
    mi_col_starts: [u16; MAX_TILES_PER_SIDE + 1],
    mi_row_starts: [u16; MAX_TILES_PER_SIDE + 1],
    width_in_superblocks_minus_1: [u16; MAX_TILES_PER_SIDE],
    height_in_superblocks_minus_1: [u16; MAX_TILES_PER_SIDE],
    tile_info: video::StdVideoAV1TileInfo,
    quantization: video::StdVideoAV1Quantization,
    segmentation: video::StdVideoAV1Segmentation,
    loop_filter: video::StdVideoAV1LoopFilter,
    cdef: video::StdVideoAV1CDEF,
    loop_restoration: video::StdVideoAV1LoopRestoration,
    global_motion: video::StdVideoAV1GlobalMotion,
    film_grain: video::StdVideoAV1FilmGrain,
}

/// The structures of one decode. The vectors are filled once and never
/// grow, and the boxes never move their contents, so the pointers between
/// them stay valid when this moves.
pub(crate) struct Av1DecodeInfo {
    slots: ReferenceSlots,
    _tile_offsets: Vec<u32>,
    _tile_sizes: Vec<u32>,
    _parts: Box<PictureParts>,
    _std_picture: Box<video::StdVideoDecodeAV1PictureInfo>,
    av1_picture: Box<vk::VideoDecodeAV1PictureInfoKHR>,
    output: vk::VideoPictureResourceInfoKHR,
}

impl Av1DecodeInfo {
    pub(crate) fn new(
        picture: &Av1Picture,
        images: &DecodeImages<'_>,
        extent: vk::Extent2D,
    ) -> Self {
        let slots = ReferenceSlots::new(picture, images, extent);
        let header = picture.header();
        let mut parts = Box::new(picture_parts(header));
        let tile_info = &mut parts.tile_info;
        tile_info.pMiColStarts = parts.mi_col_starts.as_ptr();
        tile_info.pMiRowStarts = parts.mi_row_starts.as_ptr();
        tile_info.pWidthInSbsMinus1 = parts.width_in_superblocks_minus_1.as_ptr();
        tile_info.pHeightInSbsMinus1 = parts.height_in_superblocks_minus_1.as_ptr();
        let mut std_picture = Box::new(std_picture_info(header));
        std_picture.pTileInfo = &raw const parts.tile_info;
        std_picture.pQuantization = &raw const parts.quantization;
        std_picture.pSegmentation = &raw const parts.segmentation;
        std_picture.pLoopFilter = &raw const parts.loop_filter;
        std_picture.pCDEF = &raw const parts.cdef;
        std_picture.pLoopRestoration = &raw const parts.loop_restoration;
        std_picture.pGlobalMotion = &raw const parts.global_motion;
        std_picture.pFilmGrain = &raw const parts.film_grain;

        let tile_offsets: Vec<u32> = picture.tiles.iter().map(|tile| tile.offset).collect();
        let tile_sizes: Vec<u32> = picture.tiles.iter().map(|tile| tile.size).collect();
        let mut reference_name_slot_indices = [-1; 7];
        for (index, slot) in reference_name_slot_indices
            .iter_mut()
            .zip(&picture.reference_slots)
        {
            if let Some(slot) = slot {
                *index = i32::from(slot.0);
            }
        }
        let av1_picture = Box::new(vk::VideoDecodeAV1PictureInfoKHR {
            std_picture_info: &raw const *std_picture,
            reference_name_slot_indices,
            frame_header_offset: picture.frame_header_offset,
            tile_count: u32::try_from(tile_offsets.len()).expect("at most 4096 tiles"),
            tile_offsets: tile_offsets.as_ptr(),
            tile_sizes: tile_sizes.as_ptr(),
            ..Default::default()
        });
        Self {
            output: picture_resource(extent, images.output(picture.slot).0.view()),
            slots,
            _tile_offsets: tile_offsets,
            _tile_sizes: tile_sizes,
            _parts: parts,
            _std_picture: std_picture,
            av1_picture,
        }
    }

    /// The reference slots to bind at the start of video coding.
    pub(crate) fn begin_slots(&self) -> &[vk::VideoReferenceSlotInfoKHR] {
        &self.slots.begin_slots
    }

    /// The decode command's info but its source; it points into `self`.
    pub(crate) fn decode_info(&self) -> vk::VideoDecodeInfoKHR {
        let slots = &self.slots.slots;
        let (references, setup) = slots.split_at(slots.len() - 1);
        vk::VideoDecodeInfoKHR {
            next: (&raw const *self.av1_picture).cast(),
            dst_picture_resource: self.output,
            setup_reference_slot: setup.as_ptr(),
            reference_slot_count: u32::try_from(references.len()).expect("at most 8 slots"),
            reference_slots: references.as_ptr(),
            ..Default::default()
        }
    }
}

/// The reference slots of one decode and the structures they point to,
/// in vectors filled once that never grow.
struct ReferenceSlots {
    _std_references: Vec<video::StdVideoDecodeAV1ReferenceInfo>,
    _slot_infos: Vec<vk::VideoDecodeAV1DpbSlotInfoKHR>,
    _resources: Vec<vk::VideoPictureResourceInfoKHR>,
    /// The references, then the frame's own (setup) slot.
    slots: Vec<vk::VideoReferenceSlotInfoKHR>,
    /// As `slots`, with the setup slot not yet active (index -1).
    begin_slots: Vec<vk::VideoReferenceSlotInfoKHR>,
}

impl ReferenceSlots {
    fn new(picture: &Av1Picture, images: &DecodeImages<'_>, extent: vk::Extent2D) -> Self {
        let resource = |view| picture_resource(extent, view);
        let own = picture.as_reference();
        let count = picture.references.len() + 1;
        let mut std_references = Vec::with_capacity(count);
        let mut resources = Vec::with_capacity(count);
        let mut slot_indexes = Vec::with_capacity(count);
        for reference in picture.references.iter().chain([&own]) {
            std_references.push(std_reference(reference));
            resources.push(resource(images.dpb(reference.slot).view()));
            slot_indexes.push(i32::from(reference.slot.0));
        }
        let mut slot_infos = Vec::with_capacity(std_references.len());
        for info in &std_references {
            slot_infos.push(vk::VideoDecodeAV1DpbSlotInfoKHR {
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
        Self {
            _std_references: std_references,
            _slot_infos: slot_infos,
            _resources: resources,
            slots,
            begin_slots,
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

fn std_reference(reference: &Av1Reference) -> video::StdVideoDecodeAV1ReferenceInfo {
    let mut info = video::StdVideoDecodeAV1ReferenceInfo::zeroed();
    info.flags
        .set_disable_frame_end_update_cdf(reference.disable_frame_end_update_cdf.into());
    info.flags
        .set_segmentation_enabled(reference.segmentation_enabled.into());
    info.frame_type = reference.frame_type as u8;
    info.RefFrameSignBias = reference.sign_bias;
    info.OrderHint = narrow(reference.order_hint);
    info.SavedOrderHints = reference.saved_order_hints.map(narrow);
    info
}

fn std_picture_info(header: &FrameHeaderObu) -> video::StdVideoDecodeAV1PictureInfo {
    let quantization = &header.quantization_params;
    let segmentation = &header.segmentation_params;
    let loop_filter = &header.loop_filter_params;
    let restoration = &header.loop_restoration_params;
    let mut info = video::StdVideoDecodeAV1PictureInfo::zeroed();
    let flags = &mut info.flags;
    flags.set_error_resilient_mode(header.error_resilient_mode.into());
    flags.set_disable_cdf_update(header.disable_cdf_update.into());
    flags.set_use_superres(header.use_superres.into());
    flags.set_render_and_frame_size_different(header.render_and_frame_size_different.into());
    flags.set_allow_screen_content_tools(u32::from(header.allow_screen_content_tools != 0));
    flags.set_is_filter_switchable(header.is_filter_switchable.into());
    flags.set_force_integer_mv(u32::from(header.force_integer_mv != 0));
    flags.set_frame_size_override_flag(header.frame_size_override_flag.into());
    flags.set_buffer_removal_time_present_flag(header.buffer_removal_time_present_flag.into());
    flags.set_allow_intrabc(header.allow_intrabc.into());
    flags.set_frame_refs_short_signaling(header.frame_refs_short_signaling.into());
    flags.set_allow_high_precision_mv(header.allow_high_precision_mv.into());
    flags.set_is_motion_mode_switchable(header.is_motion_mode_switchable.into());
    flags.set_use_ref_frame_mvs(header.use_ref_frame_mvs.into());
    flags.set_disable_frame_end_update_cdf(header.disable_frame_end_update_cdf.into());
    flags.set_allow_warped_motion(header.allow_warped_motion.into());
    flags.set_reduced_tx_set(header.reduced_tx_set.into());
    flags.set_reference_select(header.reference_select.into());
    flags.set_skip_mode_present(header.skip_mode_present.into());
    flags.set_delta_q_present(quantization.delta_q_present.into());
    flags.set_delta_lf_present(loop_filter.delta_lf_present.into());
    flags.set_delta_lf_multi(loop_filter.delta_lf_multi.into());
    flags.set_segmentation_enabled(segmentation.segmentation_enabled.into());
    flags.set_segmentation_update_map(segmentation.segmentation_update_map.into());
    flags.set_segmentation_temporal_update(segmentation.segmentation_temporal_update.into());
    flags.set_segmentation_update_data(segmentation.segmentation_update_data.into());
    flags.set_UsesLr(restoration.uses_lr.into());
    flags.set_usesChromaLr(restoration.uses_chroma_lr.into());
    // Film grain is not applied by the decoder (the profile has no film
    // grain support); the stage may apply it.
    flags.set_apply_grain(0);
    info.frame_type = video::StdVideoAV1FrameType(header.frame_type as i32);
    info.current_frame_id = header.current_frame_id;
    info.OrderHint = narrow(header.order_hint);
    info.primary_ref_frame = narrow(header.primary_ref_frame);
    info.refresh_frame_flags = narrow(header.refresh_frame_flags);
    info.interpolation_filter =
        video::StdVideoAV1InterpolationFilter(header.interpolation_filter as i32);
    info.TxMode = video::StdVideoAV1TxMode(header.tx_mode as i32);
    info.delta_q_res = narrow(quantization.delta_q_res);
    info.delta_lf_res = loop_filter.delta_lf_res;
    info.SkipModeFrame = header.skip_mode_frame.map(narrow);
    if header.use_superres {
        // `SUPERRES_DENOM_MIN`.
        info.coded_denom = narrow(header.superres_denom.saturating_sub(9));
    }
    info.OrderHints = header.order_hints.map(narrow);
    info
}

fn picture_parts(header: &FrameHeaderObu) -> PictureParts {
    let tiles = &header.tile_info;
    let mut mi_col_starts = [0; MAX_TILES_PER_SIDE + 1];
    let mut mi_row_starts = [0; MAX_TILES_PER_SIDE + 1];
    let mut width_in_superblocks_minus_1 = [0; MAX_TILES_PER_SIDE];
    let mut height_in_superblocks_minus_1 = [0; MAX_TILES_PER_SIDE];
    fill(&mut mi_col_starts, &tiles.mi_col_starts);
    fill(&mut mi_row_starts, &tiles.mi_row_starts);
    fill(
        &mut width_in_superblocks_minus_1,
        &tiles.width_in_sbs_minus_1,
    );
    fill(
        &mut height_in_superblocks_minus_1,
        &tiles.height_in_sbs_minus_1,
    );
    PictureParts {
        mi_col_starts,
        mi_row_starts,
        width_in_superblocks_minus_1,
        height_in_superblocks_minus_1,
        tile_info: tile_info(tiles),
        quantization: quantization(header),
        segmentation: segmentation(header),
        loop_filter: loop_filter(header),
        cdef: cdef(header),
        loop_restoration: loop_restoration(header),
        global_motion: global_motion(header),
        film_grain: film_grain(header),
    }
}

/// The tile info but its arrays, which `Av1DecodeInfo::new` points to.
fn tile_info(tiles: &TileInfo) -> video::StdVideoAV1TileInfo {
    let mut info = video::StdVideoAV1TileInfo::zeroed();
    info.flags
        .set_uniform_tile_spacing_flag(tiles.uniform_tile_spacing_flag.into());
    info.TileCols = narrow(tiles.tile_cols);
    info.TileRows = narrow(tiles.tile_rows);
    info.context_update_tile_id = u16::try_from(tiles.context_update_tile_id).unwrap_or(u16::MAX);
    info.tile_size_bytes_minus_1 = narrow(tiles.tile_size_bytes.saturating_sub(1));
    info
}

fn quantization(header: &FrameHeaderObu) -> video::StdVideoAV1Quantization {
    let params = &header.quantization_params;
    let mut info = video::StdVideoAV1Quantization::zeroed();
    info.flags.set_using_qmatrix(params.using_qmatrix.into());
    info.flags.set_diff_uv_delta(params.diff_uv_delta.into());
    info.base_q_idx = narrow(params.base_q_idx);
    info.DeltaQYDc = narrow_signed(params.delta_q_y_dc);
    info.DeltaQUDc = narrow_signed(params.delta_q_u_dc);
    info.DeltaQUAc = narrow_signed(params.delta_q_u_ac);
    info.DeltaQVDc = narrow_signed(params.delta_q_v_dc);
    info.DeltaQVAc = narrow_signed(params.delta_q_v_ac);
    info.qm_y = narrow(params.qm_y);
    info.qm_u = narrow(params.qm_u);
    info.qm_v = narrow(params.qm_v);
    info
}

fn segmentation(header: &FrameHeaderObu) -> video::StdVideoAV1Segmentation {
    let params = &header.segmentation_params;
    let mut info = video::StdVideoAV1Segmentation::zeroed();
    for (segment, features) in params.feature_enabled.iter().enumerate() {
        let mut enabled = 0_u8;
        for (feature, on) in features.iter().enumerate() {
            if *on {
                enabled |= 1 << feature;
            }
        }
        info.FeatureEnabled[segment] = enabled;
    }
    info.FeatureData = params.feature_data;
    info
}

fn loop_filter(header: &FrameHeaderObu) -> video::StdVideoAV1LoopFilter {
    let params = &header.loop_filter_params;
    let mut info = video::StdVideoAV1LoopFilter::zeroed();
    info.flags
        .set_loop_filter_delta_enabled(params.loop_filter_delta_enabled.into());
    info.flags
        .set_loop_filter_delta_update(params.loop_filter_delta_update.into());
    info.loop_filter_level = params.loop_filter_level;
    info.loop_filter_sharpness = params.loop_filter_sharpness;
    // cros-codecs keeps the deltas in effect, not which were updated:
    // every one is given.
    if params.loop_filter_delta_update {
        info.update_ref_delta = 0xFF;
        info.update_mode_delta = 0x03;
    }
    info.loop_filter_ref_deltas = params.loop_filter_ref_deltas;
    info.loop_filter_mode_deltas = params.loop_filter_mode_deltas;
    info
}

fn cdef(header: &FrameHeaderObu) -> video::StdVideoAV1CDEF {
    let params = &header.cdef_params;
    let secondary = |strength: u32| narrow(strength).min(MAX_CODED_SECONDARY_STRENGTH);
    let mut info = video::StdVideoAV1CDEF::zeroed();
    info.cdef_damping_minus_3 = narrow(params.cdef_damping.saturating_sub(3));
    info.cdef_bits = narrow(params.cdef_bits);
    for index in 0..info.cdef_y_pri_strength.len() {
        info.cdef_y_pri_strength[index] = narrow(params.cdef_y_pri_strength[index]);
        info.cdef_y_sec_strength[index] = secondary(params.cdef_y_sec_strength[index]);
        info.cdef_uv_pri_strength[index] = narrow(params.cdef_uv_pri_strength[index]);
        info.cdef_uv_sec_strength[index] = secondary(params.cdef_uv_sec_strength[index]);
    }
    info
}

fn loop_restoration(header: &FrameHeaderObu) -> video::StdVideoAV1LoopRestoration {
    let params = &header.loop_restoration_params;
    let mut info = video::StdVideoAV1LoopRestoration::zeroed();
    for plane in 0..info.FrameRestorationType.len() {
        info.FrameRestorationType[plane] =
            video::StdVideoAV1FrameRestorationType(params.frame_restoration_type[plane] as i32);
        // cros-codecs gives the unit size in samples (32 to 256); the
        // driver takes its log2 less 5 (checked bit-exact on the
        // av1_restoration fixture; in samples it is not).
        let size = params.loop_restoration_size[plane].max(1);
        info.LoopRestorationSize[plane] =
            u16::try_from(size.ilog2().saturating_sub(5)).unwrap_or_default();
    }
    info
}

fn global_motion(header: &FrameHeaderObu) -> video::StdVideoAV1GlobalMotion {
    let params = &header.global_motion_params;
    let mut info = video::StdVideoAV1GlobalMotion::zeroed();
    info.GmType = params.gm_type.map(|kind| kind as u8);
    info.gm_params = params.gm_params;
    info
}

fn film_grain(header: &FrameHeaderObu) -> video::StdVideoAV1FilmGrain {
    let params = &header.film_grain_params;
    let mut info = video::StdVideoAV1FilmGrain::zeroed();
    info.flags
        .set_chroma_scaling_from_luma(params.chroma_scaling_from_luma.into());
    info.flags.set_overlap_flag(params.overlap_flag.into());
    info.flags
        .set_clip_to_restricted_range(params.clip_to_restricted_range.into());
    info.flags.set_update_grain(params.update_grain.into());
    info.grain_scaling_minus_8 = params.grain_scaling_minus_8;
    info.ar_coeff_lag = narrow(params.ar_coeff_lag);
    info.ar_coeff_shift_minus_6 = params.ar_coeff_shift_minus_6;
    info.grain_scale_shift = params.grain_scale_shift;
    info.grain_seed = params.grain_seed;
    info.film_grain_params_ref_idx = params.film_grain_params_ref_idx;
    info.num_y_points = params.num_y_points;
    fill(&mut info.point_y_value, &params.point_y_value);
    fill(&mut info.point_y_scaling, &params.point_y_scaling);
    info.num_cb_points = params.num_cb_points;
    fill(&mut info.point_cb_value, &params.point_cb_value);
    fill(&mut info.point_cb_scaling, &params.point_cb_scaling);
    info.num_cr_points = params.num_cr_points;
    fill(&mut info.point_cr_value, &params.point_cr_value);
    fill(&mut info.point_cr_scaling, &params.point_cr_scaling);
    // Stored with 128 added, in a signed byte as Vulkan declares it.
    let as_signed = |value: &u8| i8::from_ne_bytes([*value]);
    for (entry, value) in info
        .ar_coeffs_y_plus_128
        .iter_mut()
        .zip(&params.ar_coeffs_y_plus_128)
    {
        *entry = as_signed(value);
    }
    for (entry, value) in info
        .ar_coeffs_cb_plus_128
        .iter_mut()
        .zip(&params.ar_coeffs_cb_plus_128)
    {
        *entry = as_signed(value);
    }
    for (entry, value) in info
        .ar_coeffs_cr_plus_128
        .iter_mut()
        .zip(&params.ar_coeffs_cr_plus_128)
    {
        *entry = as_signed(value);
    }
    info.cb_mult = params.cb_mult;
    info.cb_luma_mult = params.cb_luma_mult;
    info.cb_offset = params.cb_offset;
    info.cr_mult = params.cr_mult;
    info.cr_luma_mult = params.cr_luma_mult;
    info.cr_offset = params.cr_offset;
    info
}

/// Copies the front of `source` into `target`, converting each value.
fn fill<T, S>(target: &mut [T], source: &[S])
where
    T: Copy + TryFrom<S> + Bounded,
    S: Copy,
{
    for (entry, value) in target.iter_mut().zip(source) {
        *entry = T::try_from(*value).unwrap_or(T::MAX);
    }
}

/// The largest value of a target type, for values the syntax keeps in
/// range anyway.
trait Bounded {
    const MAX: Self;
}

impl Bounded for u8 {
    const MAX: Self = u8::MAX;
}

impl Bounded for u16 {
    const MAX: Self = u16::MAX;
}

/// A signed syntax element within a byte.
fn narrow_signed(value: i32) -> i8 {
    i8::try_from(value).unwrap_or(if value < 0 { i8::MIN } else { i8::MAX })
}
