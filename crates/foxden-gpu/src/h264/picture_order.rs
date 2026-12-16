//! `PictureOrder`: picture order counts (H.264 8.2.1) and the state they
//! carry from one picture to the next. Frames only: the stream state
//! declines interlaced streams.

use cros_codecs::codec::h264::parser::Sps;
use cros_codecs::codec::h264::picture::IsIdr;
use cros_codecs::codec::h264::picture::PictureData;

use crate::decode_error::DecodeError;

/// What the next picture's order count depends on.
#[derive(Debug, Default)]
pub(crate) struct PictureOrder {
    /// Of the previous reference picture: `prevPicOrderCntMsb`/`Lsb`
    /// inputs, its frame_num and whether it had MMCO 5.
    reference_msb: i32,
    reference_lsb: i32,
    reference_top: i32,
    reference_mmco5: bool,
    reference_frame_num: u32,
    /// Of the previous picture: frame_num, FrameNumOffset and MMCO 5.
    frame_num: u32,
    frame_num_offset: u32,
    mmco5: bool,
}

impl PictureOrder {
    /// Sets the order counts of `picture`.
    pub(crate) fn compute(
        &mut self,
        picture: &mut PictureData,
        sps: &Sps,
    ) -> Result<(), DecodeError> {
        match sps.pic_order_cnt_type {
            0 => self.type_0(picture, sps),
            1 => self.type_1(picture, sps)?,
            2 => self.type_2(picture, sps)?,
            other => {
                return Err(DecodeError::InvalidStream(format!(
                    "pic_order_cnt_type {other}"
                )));
            }
        }
        picture.pic_order_cnt = picture
            .top_field_order_cnt
            .min(picture.bottom_field_order_cnt);
        Ok(())
    }

    /// The previous reference picture's frame_num (`PrevRefFrameNum`).
    pub(crate) fn reference_frame_num(&self) -> u32 {
        self.reference_frame_num
    }

    /// An IDR picture starts: `PrevRefFrameNum` is 0 (7.4.3).
    pub(crate) fn start_idr(&mut self) {
        self.reference_frame_num = 0;
    }

    /// Remembers a reference picture after its marking.
    pub(crate) fn after_reference(&mut self, picture: &PictureData) {
        self.reference_msb = picture.pic_order_cnt_msb;
        self.reference_lsb = picture.pic_order_cnt_lsb;
        self.reference_top = picture.top_field_order_cnt;
        self.reference_mmco5 = picture.has_mmco_5;
        self.reference_frame_num = picture.frame_num;
    }

    /// Remembers any picture after it was decoded.
    pub(crate) fn after_picture(&mut self, picture: &PictureData) {
        self.frame_num = picture.frame_num;
        self.frame_num_offset = picture.frame_num_offset;
        self.mmco5 = picture.has_mmco_5;
    }

    /// 8.2.1.1: from pic_order_cnt_lsb.
    fn type_0(&self, picture: &mut PictureData, sps: &Sps) {
        let (previous_msb, previous_lsb) = if is_idr(picture) {
            (0, 0)
        } else if self.reference_mmco5 {
            // A frame (no bottom field), so its reset TopFieldOrderCnt.
            (0, self.reference_top)
        } else {
            (self.reference_msb, self.reference_lsb)
        };
        let max_lsb = 1_i32 << (sps.log2_max_pic_order_cnt_lsb_minus4 + 4);
        let lsb = picture.pic_order_cnt_lsb;
        picture.pic_order_cnt_msb = if lsb < previous_lsb && previous_lsb - lsb >= max_lsb / 2 {
            previous_msb + max_lsb
        } else if lsb > previous_lsb && lsb - previous_lsb > max_lsb / 2 {
            previous_msb - max_lsb
        } else {
            previous_msb
        };
        picture.top_field_order_cnt = picture.pic_order_cnt_msb + lsb;
        picture.bottom_field_order_cnt =
            picture.top_field_order_cnt + picture.delta_pic_order_cnt_bottom;
    }

    /// 8.2.1.2: from frame_num and the SPS's expected deltas.
    fn type_1(&self, picture: &mut PictureData, sps: &Sps) -> Result<(), DecodeError> {
        picture.frame_num_offset = self.frame_num_offset(picture, sps);
        let cycle_length = u32::from(sps.num_ref_frames_in_pic_order_cnt_cycle);
        let mut absolute = if cycle_length == 0 {
            0
        } else {
            picture.frame_num_offset + picture.frame_num
        };
        if picture.nal_ref_idc == 0 && absolute > 0 {
            absolute -= 1;
        }
        let mut expected = 0_i32;
        if absolute > 0 {
            let cycle = i32::try_from((absolute - 1) / cycle_length)
                .map_err(|_| DecodeError::InvalidStream("frame number overflow".to_owned()))?;
            let in_cycle = (absolute - 1) % cycle_length;
            expected = cycle * sps.expected_delta_per_pic_order_cnt_cycle;
            // Equation 8-9: up to and including frameNumInPicOrderCntCycle.
            for offset in sps.offset_for_ref_frame.iter().take(in_cycle as usize + 1) {
                expected += offset;
            }
        }
        if picture.nal_ref_idc == 0 {
            expected += sps.offset_for_non_ref_pic;
        }
        picture.top_field_order_cnt = expected + picture.delta_pic_order_cnt0;
        picture.bottom_field_order_cnt = picture.top_field_order_cnt
            + sps.offset_for_top_to_bottom_field
            + picture.delta_pic_order_cnt1;
        Ok(())
    }

    /// 8.2.1.3: output order is decode order.
    fn type_2(&self, picture: &mut PictureData, sps: &Sps) -> Result<(), DecodeError> {
        picture.frame_num_offset = self.frame_num_offset(picture, sps);
        let count = if is_idr(picture) {
            0
        } else {
            let absolute = i32::try_from(picture.frame_num_offset + picture.frame_num)
                .map_err(|_| DecodeError::InvalidStream("frame number overflow".to_owned()))?;
            let doubled = 2 * absolute;
            if picture.nal_ref_idc == 0 {
                doubled - 1
            } else {
                doubled
            }
        };
        picture.top_field_order_cnt = count;
        picture.bottom_field_order_cnt = count;
        Ok(())
    }

    /// FrameNumOffset (8-6, 8-11): grows by MaxFrameNum when frame_num
    /// wraps.
    fn frame_num_offset(&self, picture: &PictureData, sps: &Sps) -> u32 {
        let previous = if self.mmco5 { 0 } else { self.frame_num_offset };
        if is_idr(picture) {
            0
        } else if self.frame_num > picture.frame_num {
            previous + sps.max_frame_num()
        } else {
            previous
        }
    }
}

fn is_idr(picture: &PictureData) -> bool {
    matches!(picture.is_idr, IsIdr::Yes { .. })
}
