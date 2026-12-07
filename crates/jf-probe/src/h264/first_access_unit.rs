//! The first access unit's field order, as ffmpeg's H.264 parser derives
//! it from the first slice: SEI `pic_struct` when the SPS says it is
//! present, else the order of the two fields' picture order counts.

use crate::bit_reader;
use crate::bit_reader::BitReader;
use crate::h264::h264_pps::Pps;
use crate::h264::h264_sps::Sps;
use crate::video_params::FieldOrder;

/// The field order of the first slice in `units`, given the parameter
/// sets known so far (in-band ones are added). `None` when it is unknown
/// (a field picture, or no slice).
pub fn field_order(
    units: &[&[u8]],
    sps_list: &mut Vec<Sps>,
    pps_list: &mut Vec<Pps>,
) -> Option<FieldOrder> {
    let mut timing = None;
    for unit in units {
        match unit.first().map(|header| header & 0x1F) {
            Some(7) => {
                if let Some(sps) = Sps::parse(unit) {
                    sps_list.retain(|known| known.id != sps.id);
                    sps_list.push(sps);
                }
            }
            Some(8) => {
                if let Some(pps) = Pps::parse(unit) {
                    pps_list.retain(|known| known.id != pps.id);
                    pps_list.push(pps);
                }
            }
            Some(6) => timing = picture_timing(unit).or(timing),
            Some(kind @ (1 | 5)) => {
                return slice_field_order(unit, kind == 5, timing.as_deref(), sps_list, pps_list);
            }
            _ => {}
        }
    }
    None
}

/// The raw `pic_timing` SEI payload (type 1), parsed later with the
/// slice's SPS.
fn picture_timing(unit: &[u8]) -> Option<Vec<u8>> {
    let payload = bit_reader::unescape_nal(unit.get(1..)?);
    let mut at = 0;
    while at < payload.len() && payload[at] != 0x80 {
        let mut kind = 0_usize;
        while *payload.get(at)? == 0xFF {
            kind += 255;
            at += 1;
        }
        kind += usize::from(payload[at]);
        at += 1;
        let mut size = 0_usize;
        while *payload.get(at)? == 0xFF {
            size += 255;
            at += 1;
        }
        size += usize::from(payload[at]);
        at += 1;
        if kind == 1 {
            return payload.get(at..at + size).map(<[u8]>::to_vec);
        }
        at += size;
    }
    None
}

fn slice_field_order(
    unit: &[u8],
    is_idr: bool,
    timing: Option<&[u8]>,
    sps_list: &[Sps],
    pps_list: &[Pps],
) -> Option<FieldOrder> {
    let payload = bit_reader::unescape_nal(unit.get(1..)?);
    let mut bits = BitReader::new(&payload);
    bits.ue()?; // first macroblock
    bits.ue()?; // slice type
    let pps_id = bits.ue()?;
    let pps = pps_list.iter().find(|pps| pps.id == pps_id)?;
    let sps = sps_list.iter().find(|sps| sps.id == pps.sps_id)?;
    bits.skip(sps.log2_max_frame_num)?;
    if !sps.frame_mbs_only && bits.flag()? {
        // A field picture: ffmpeg only learns the order from the next
        // field, which arrives in the same packet and is not parsed.
        return None;
    }
    if sps.vui.pic_struct_present
        && let Some(timing) = timing
        && let Some(order) = pic_struct_order(timing, sps)
    {
        return Some(order);
    }
    if is_idr {
        bits.ue()?;
    }
    // The bottom field's POC less the top field's.
    let bottom_offset = match sps.poc_type {
        0 => {
            bits.skip(sps.log2_max_poc_lsb)?;
            if pps.pic_order_present { bits.se()? } else { 0 }
        }
        1 if !sps.delta_pic_order_always_zero => {
            bits.se()?;
            let delta = if pps.pic_order_present { bits.se()? } else { 0 };
            sps.offset_for_top_to_bottom_field.saturating_add(delta)
        }
        1 => sps.offset_for_top_to_bottom_field,
        _ => 0,
    };
    Some(match bottom_offset {
        offset if offset > 0 => FieldOrder::TopFirst,
        offset if offset < 0 => FieldOrder::BottomFirst,
        _ => FieldOrder::Progressive,
    })
}

/// `pic_struct` from a picture timing SEI.
fn pic_struct_order(timing: &[u8], sps: &Sps) -> Option<FieldOrder> {
    let mut bits = BitReader::new(timing);
    if sps.vui.cpb_dpb_delays {
        bits.skip(sps.vui.cpb_removal_delay_length + sps.vui.dpb_output_delay_length)?;
    }
    // Values past frame tripling make ffmpeg drop the SEI.
    match bits.read(4)? {
        3 | 5 => Some(FieldOrder::TopFirst),
        4 | 6 => Some(FieldOrder::BottomFirst),
        0..=8 => Some(FieldOrder::Progressive),
        _ => None,
    }
}
