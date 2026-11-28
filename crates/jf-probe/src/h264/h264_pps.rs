//! `Pps`: the start of an H.264 picture parameter set.

use crate::bit_reader::BitReader;
use crate::bit_reader::unescape_nal;

/// The PPS fields a slice header needs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pps {
    pub id: u32,
    pub sps_id: u32,
    /// `bottom_field_pic_order_in_frame_present_flag`.
    pub pic_order_present: bool,
}

impl Pps {
    /// Parses a PPS NAL unit (header byte included).
    #[must_use]
    pub fn parse(nal: &[u8]) -> Option<Self> {
        let payload = unescape_nal(nal.get(1..)?);
        let mut bits = BitReader::new(&payload);
        let id = bits.ue()?;
        let sps_id = bits.ue()?;
        bits.skip(1)?; // entropy coding mode
        let pic_order_present = bits.flag()?;
        (id < 256 && sps_id < 32).then_some(Self {
            id,
            sps_id,
            pic_order_present,
        })
    }
}
