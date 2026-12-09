//! Decoded reference picture marking (H.264 8.2.5) over cros-codecs' DPB
//! operations.

use cros_codecs::codec::h264::dpb::Dpb;
use cros_codecs::codec::h264::parser::MaxLongTermFrameIdx;
use cros_codecs::codec::h264::parser::RefPicMarkingInner;
use cros_codecs::codec::h264::parser::Sps;
use cros_codecs::codec::h264::picture::IsIdr;
use cros_codecs::codec::h264::picture::PictureData;
use cros_codecs::codec::h264::picture::Reference;

use crate::decode_error::DecodeError;

/// Marks the references after decoding `picture` (a reference picture):
/// an IDR picture clears the DPB's references; otherwise its MMCOs, or
/// the sliding window, decide which ones remain.
pub(crate) fn mark<T: Clone>(
    dpb: &mut Dpb<T>,
    picture: &mut PictureData,
    sps: &Sps,
    max_long_term_frame_idx: &mut MaxLongTermFrameIdx,
) -> Result<(), DecodeError> {
    if matches!(picture.is_idr, IsIdr::Yes { .. }) {
        dpb.mark_all_as_unused_for_ref();
        if picture.ref_pic_marking.long_term_reference_flag {
            picture.set_reference(Reference::LongTerm, false);
            picture.long_term_frame_idx = 0;
            *max_long_term_frame_idx = MaxLongTermFrameIdx::Idx(0);
        } else {
            picture.set_reference(Reference::ShortTerm, false);
            *max_long_term_frame_idx = MaxLongTermFrameIdx::NoLongTermFrameIndices;
        }
        return Ok(());
    }
    if !picture.ref_pic_marking.adaptive_ref_pic_marking_mode_flag {
        dpb.sliding_window_marking(picture, sps);
        return Ok(());
    }
    // The operations are taken out while they change `picture`.
    let operations = std::mem::take(&mut picture.ref_pic_marking.inner);
    let result = run_operations(dpb, picture, &operations, max_long_term_frame_idx);
    picture.ref_pic_marking.inner = operations;
    result
}

/// Runs memory_management_control_operations in order (8.2.5.4).
fn run_operations<T: Clone>(
    dpb: &mut Dpb<T>,
    picture: &mut PictureData,
    operations: &[RefPicMarkingInner],
    max_long_term_frame_idx: &mut MaxLongTermFrameIdx,
) -> Result<(), DecodeError> {
    for operation in operations {
        let result = match operation.memory_management_control_operation {
            0 => break,
            1 => dpb.mmco_op_1(picture, operation),
            2 => dpb.mmco_op_2(picture, operation),
            3 => dpb.mmco_op_3(picture, operation),
            4 => {
                *max_long_term_frame_idx = dpb.mmco_op_4(operation);
                Ok(())
            }
            5 => {
                *max_long_term_frame_idx = dpb.mmco_op_5(picture);
                Ok(())
            }
            6 => {
                dpb.mmco_op_6(picture, operation);
                Ok(())
            }
            other => {
                return Err(DecodeError::InvalidStream(format!(
                    "memory_management_control_operation {other}"
                )));
            }
        };
        result.map_err(|error| DecodeError::InvalidStream(error.to_string()))?;
    }
    Ok(())
}
