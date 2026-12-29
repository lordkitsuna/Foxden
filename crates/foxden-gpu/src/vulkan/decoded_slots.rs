//! `DecodedSlots`: the DPB slots of a decode session, and which of them
//! hold a picture it decoded.

use crate::dpb_slot::DpbSlot;
use crate::gpu_error::GpuError;

/// The DPB slots of a decode session and which ones a decode filled.
/// Vulkan Video deactivates every slot when a session is reset (before
/// its first decode) and only a decode into a slot fills it again, so a
/// reference to any other slot is invalid use, and its output image holds
/// nothing. A picture names one when a damaged stream changes what the
/// decoder is made for (an H.264 profile_idc, an AV1 sequence header)
/// without starting over, and a new decoder takes the old references.
pub(crate) struct DecodedSlots {
    decoded: Vec<bool>,
}

impl DecodedSlots {
    /// `slot_count` slots, none decoded.
    pub(crate) fn new(slot_count: usize) -> Self {
        Self {
            decoded: vec![false; slot_count],
        }
    }

    /// Fails unless the session has `slot`.
    pub(crate) fn check_slot(&self, slot: DpbSlot) -> Result<(), GpuError> {
        if usize::from(slot.0) < self.decoded.len() {
            Ok(())
        } else {
            Err(GpuError::InvalidPicture(format!(
                "DPB slot {} of {}",
                slot.0,
                self.decoded.len()
            )))
        }
    }

    /// Fails unless the session decoded a picture into `slot`.
    pub(crate) fn check_decoded(&self, slot: DpbSlot) -> Result<(), GpuError> {
        self.check_slot(slot)?;
        if self.decoded[usize::from(slot.0)] {
            Ok(())
        } else {
            Err(GpuError::InvalidPicture(format!(
                "DPB slot {} holds no picture this decoder decoded",
                slot.0
            )))
        }
    }

    /// Records that a picture was decoded into `slot`, which the session
    /// has (`check_slot`).
    pub(crate) fn mark_decoded(&mut self, slot: DpbSlot) {
        if let Some(decoded) = self.decoded.get_mut(usize::from(slot.0)) {
            *decoded = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DecodedSlots;
    use crate::dpb_slot::DpbSlot;

    #[test]
    fn a_slot_never_decoded_into_is_refused() {
        let slots = DecodedSlots::new(4);
        assert!(slots.check_slot(DpbSlot(1)).is_ok());
        assert!(slots.check_decoded(DpbSlot(1)).is_err());
    }

    #[test]
    fn a_decoded_slot_may_be_referenced() {
        let mut slots = DecodedSlots::new(4);
        slots.mark_decoded(DpbSlot(2));
        assert!(slots.check_decoded(DpbSlot(2)).is_ok());
        assert!(slots.check_decoded(DpbSlot(0)).is_err());
    }

    #[test]
    fn slots_past_the_count_are_refused() {
        let mut slots = DecodedSlots::new(4);
        slots.mark_decoded(DpbSlot(4));
        assert!(slots.check_slot(DpbSlot(4)).is_err());
        assert!(slots.check_decoded(DpbSlot(4)).is_err());
    }
}
