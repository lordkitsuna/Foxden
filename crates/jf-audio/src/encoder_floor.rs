//! `EncoderFloor`: what a native encoder must reach, its output decoded
//! by jellyfin-ffmpeg, to be used (ADR 0040).

use crate::audio_codec::AudioCodec;
use crate::signal_compare::SignalComparison;

/// How far a lossy encoder's round trip may fall below jellyfin-ffmpeg's
/// own encoder at the same bit rate.
pub const SNR_MARGIN_DB: f64 = 1.0;

/// How far the bit rate may stray from the target, as a share of it.
pub const BIT_RATE_TOLERANCE: f64 = 0.10;

/// How close an encoder must come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderFloor {
    /// The decoded round trip equals the input.
    BitExact,
    /// The worst channel within `SNR_MARGIN_DB` of jellyfin-ffmpeg's
    /// encoder, and the bit rate within `BIT_RATE_TOLERANCE` of the target.
    NearFfmpeg,
}

/// One lossy round trip: ours and jellyfin-ffmpeg's.
#[derive(Debug, Clone, PartialEq)]
pub struct LossyRoundTrip {
    pub ours: SignalComparison,
    pub ffmpeg: SignalComparison,
    /// Bits per second our packets took.
    pub bit_rate: f64,
    pub target_bit_rate: u32,
}

impl EncoderFloor {
    #[must_use]
    pub fn of(codec: AudioCodec) -> Self {
        if codec.is_lossless() {
            Self::BitExact
        } else {
            Self::NearFfmpeg
        }
    }
}

/// Why a lossless round trip falls short, or `None`.
#[must_use]
pub fn lossless_shortfall(round_trip: &SignalComparison) -> Option<String> {
    (!round_trip.bit_exact).then(|| {
        format!(
            "round trip not bit-exact: lag {}, {} frames longer, worst channel {:.1} dB",
            round_trip.lag,
            round_trip.frame_difference,
            round_trip.min_snr_db()
        )
    })
}

/// Why a lossy round trip falls short, or `None`.
#[must_use]
pub fn lossy_shortfall(round_trip: &LossyRoundTrip) -> Option<String> {
    let ours = round_trip.ours.min_snr_db();
    let theirs = round_trip.ffmpeg.min_snr_db();
    let target = f64::from(round_trip.target_bit_rate);
    if ours < theirs - SNR_MARGIN_DB {
        Some(format!(
            "worst channel {ours:.1} dB, jellyfin-ffmpeg {theirs:.1} dB"
        ))
    } else if (round_trip.bit_rate - target).abs() > target * BIT_RATE_TOLERANCE {
        Some(format!(
            "{:.0} bit/s for a target of {target:.0}",
            round_trip.bit_rate
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison(snr: f64) -> SignalComparison {
        SignalComparison {
            lag: 0,
            channel_snr_db: vec![snr],
            bit_exact: snr.is_infinite(),
            frame_difference: 0,
            compared_frames: 1000,
        }
    }

    fn lossy(ours: f64, theirs: f64, bit_rate: f64) -> LossyRoundTrip {
        LossyRoundTrip {
            ours: comparison(ours),
            ffmpeg: comparison(theirs),
            bit_rate,
            target_bit_rate: 128_000,
        }
    }

    #[test]
    fn floors_by_codec() {
        assert_eq!(EncoderFloor::of(AudioCodec::Flac), EncoderFloor::BitExact);
        assert_eq!(EncoderFloor::of(AudioCodec::Opus), EncoderFloor::NearFfmpeg);
        assert_eq!(lossless_shortfall(&comparison(f64::INFINITY)), None);
        assert!(
            lossless_shortfall(&comparison(96.0)).is_some(),
            "near is not exact"
        );
    }

    #[test]
    fn lossy_margin_and_bit_rate() {
        assert_eq!(lossy_shortfall(&lossy(19.5, 20.0, 130_000.0)), None);
        let worse = lossy_shortfall(&lossy(18.5, 20.0, 128_000.0));
        assert!(
            worse.is_some_and(|reason| reason.contains("18.5 dB")),
            "1.5 dB worse"
        );
        let fat = lossy_shortfall(&lossy(25.0, 20.0, 150_000.0));
        assert!(
            fat.is_some_and(|reason| reason.contains("150000 bit/s")),
            "17 % over"
        );
    }
}
