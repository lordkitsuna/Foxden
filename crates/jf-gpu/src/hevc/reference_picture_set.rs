//! The reference picture set of a picture (HEVC 8.3.2): which pictures of
//! the DPB it predicts from, which it keeps for later pictures, and the
//! marking of every other one as unused.

use std::rc::Rc;

use cros_codecs::codec::h265::dpb::Dpb;
use cros_codecs::codec::h265::dpb::DpbEntry;
use cros_codecs::codec::h265::parser::ShortTermRefPicSet;
use cros_codecs::codec::h265::parser::SliceHeader;
use cros_codecs::codec::h265::parser::Sps;
use cros_codecs::codec::h265::picture::PictureData;
use cros_codecs::codec::h265::picture::Reference;

use crate::decode_error::DecodeError;

/// The sets a picture uses (the `Foll` sets only keep pictures marked).
pub struct ReferencePictureSet<T> {
    /// `RefPicSetStCurrBefore`.
    pub st_curr_before: Vec<DpbEntry<T>>,
    /// `RefPicSetStCurrAfter`.
    pub st_curr_after: Vec<DpbEntry<T>>,
    /// `RefPicSetLtCurr`.
    pub lt_curr: Vec<DpbEntry<T>>,
}

/// A long-term entry of the slice header: its picture order count (full,
/// or only the LSBs when the MSBs are not sent).
#[derive(Debug, Clone, Copy)]
struct LongTermOrder {
    order: i32,
    full: bool,
}

/// The picture order counts the slice header lists (8-5).
#[derive(Debug, Default)]
struct OrderCounts {
    st_curr_before: Vec<i32>,
    st_curr_after: Vec<i32>,
    st_foll: Vec<i32>,
    lt_curr: Vec<LongTermOrder>,
    lt_foll: Vec<LongTermOrder>,
}

/// Derives the reference picture set of `current` (decoded with `header`
/// and `sps`) from `dpb`, and marks the DPB's pictures accordingly.
///
/// # Errors
/// A reference the picture predicts from is not in the DPB.
pub fn derive<T: Clone>(
    dpb: &mut Dpb<T>,
    header: &SliceHeader,
    sps: &Sps,
    current: &PictureData,
) -> Result<ReferencePictureSet<T>, DecodeError> {
    if current.nalu_type.is_irap() && current.no_rasl_output_flag {
        dpb.mark_all_as_unused_for_ref();
    }
    let counts = if current.nalu_type.is_idr() {
        OrderCounts::default()
    } else {
        order_counts(header, sps, current.pic_order_cnt_val)
    };
    let max_lsb = 1_i32 << (u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4);
    let LongTermSets {
        current: lt_curr,
        following: lt_foll,
    } = long_terms(dpb, &counts, max_lsb)?;
    let find_short_term = |orders: &[i32]| -> Result<Vec<DpbEntry<T>>, DecodeError> {
        let mut found = Vec::with_capacity(orders.len());
        for order in orders {
            found.push(
                dpb.find_short_term_ref_by_poc(*order)
                    .ok_or_else(|| missing(*order))?,
            );
        }
        Ok(found)
    };
    let st_curr_before = find_short_term(&counts.st_curr_before)?;
    let st_curr_after = find_short_term(&counts.st_curr_after)?;
    let st_foll: Vec<DpbEntry<T>> = counts
        .st_foll
        .iter()
        .filter_map(|order| dpb.find_short_term_ref_by_poc(*order))
        .collect();
    // Every other picture is no longer a reference.
    let kept: Vec<&DpbEntry<T>> = st_curr_before
        .iter()
        .chain(&st_curr_after)
        .chain(&st_foll)
        .chain(&lt_curr)
        .chain(&lt_foll)
        .collect();
    for entry in dpb.entries() {
        if !kept.iter().any(|kept| Rc::ptr_eq(&kept.0, &entry.0)) {
            entry.0.borrow_mut().set_reference(Reference::None);
        }
    }
    Ok(ReferencePictureSet {
        st_curr_before,
        st_curr_after,
        lt_curr,
    })
}

/// `RefPicSetLtCurr` and `RefPicSetLtFoll`.
struct LongTermSets<T> {
    current: Vec<DpbEntry<T>>,
    following: Vec<DpbEntry<T>>,
}

/// The long-term sets (`RefPicSetLtCurr`, `RefPicSetLtFoll`), found
/// among all references and marked long-term before the short-term sets
/// are looked up.
fn long_terms<T: Clone>(
    dpb: &Dpb<T>,
    counts: &OrderCounts,
    max_lsb: i32,
) -> Result<LongTermSets<T>, DecodeError> {
    let find = |long_term: LongTermOrder| {
        if long_term.full {
            dpb.find_ref_by_poc(long_term.order)
        } else {
            dpb.find_ref_by_poc_masked(long_term.order, max_lsb - 1)
        }
    };
    let mut current = Vec::with_capacity(counts.lt_curr.len());
    for long_term in &counts.lt_curr {
        current.push(find(*long_term).ok_or_else(|| missing(long_term.order))?);
    }
    let following: Vec<DpbEntry<T>> = counts
        .lt_foll
        .iter()
        .filter_map(|long_term| find(*long_term))
        .collect();
    for entry in &current {
        entry.0.borrow_mut().set_reference(Reference::LongTerm);
    }
    for entry in &following {
        entry.0.borrow_mut().set_reference(Reference::LongTerm);
    }
    Ok(LongTermSets { current, following })
}

fn missing(order: i32) -> DecodeError {
    DecodeError::InvalidStream(format!("reference picture {order} is not in the DPB"))
}

/// The short-term set the slice uses: its own (`CurrRpsIdx` past the
/// SPS's sets, 7.4.8), or one of the SPS's.
fn short_term_set<'a>(header: &'a SliceHeader, sps: &'a Sps) -> &'a ShortTermRefPicSet {
    if header.curr_rps_idx == sps.num_short_term_ref_pic_sets {
        &header.short_term_ref_pic_set
    } else {
        &sps.short_term_ref_pic_set[usize::from(header.curr_rps_idx)]
    }
}

/// The picture order counts of each set (8.3.2, equations 8-5).
fn order_counts(header: &SliceHeader, sps: &Sps, order: i32) -> OrderCounts {
    let mut counts = OrderCounts::default();
    let set = short_term_set(header, sps);
    for index in 0..usize::from(set.num_negative_pics) {
        let reference = order + set.delta_poc_s0[index];
        if set.used_by_curr_pic_s0[index] {
            counts.st_curr_before.push(reference);
        } else {
            counts.st_foll.push(reference);
        }
    }
    for index in 0..usize::from(set.num_positive_pics) {
        let reference = order + set.delta_poc_s1[index];
        if set.used_by_curr_pic_s1[index] {
            counts.st_curr_after.push(reference);
        } else {
            counts.st_foll.push(reference);
        }
    }
    let max_lsb = 1_i32 << (u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4);
    let long_terms = usize::from(header.num_long_term_sps) + usize::from(header.num_long_term_pics);
    for index in 0..long_terms {
        let lsb = i32::try_from(header.poc_lsb_lt[index]).unwrap_or(i32::MAX);
        let full = header.delta_poc_msb_present_flag[index];
        let long_term = if full {
            // The parser accumulates DeltaPocMsbCycleLt (7-52).
            let cycle = i32::try_from(header.delta_poc_msb_cycle_lt[index]).unwrap_or(0);
            LongTermOrder {
                order: order - cycle * max_lsb - (order & (max_lsb - 1)) + lsb,
                full,
            }
        } else {
            LongTermOrder { order: lsb, full }
        };
        if header.used_by_curr_pic_lt[index] {
            counts.lt_curr.push(long_term);
        } else {
            counts.lt_foll.push(long_term);
        }
    }
    counts
}
