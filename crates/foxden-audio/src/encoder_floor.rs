//! `EncoderFloor`: what a native encoder must reach, its output decoded
//! by jellyfin-ffmpeg, to be used (ADR 0040).

use crate::audio_codec::AudioCodec;
use crate::signal_compare::SignalComparison;

/// How far a lossy encoder's worst channel may fall below jellyfin-ffmpeg's
/// own encoder at the same bit rate: a sanity check, not a likeness test.
pub const SNR_MARGIN_DB: f64 = 3.0;

/// How far its worst block may fall below jellyfin-ffmpeg's worst block:
/// one damaged frame falls further.
pub const BLOCK_MARGIN_DB: f64 = 6.0;

/// How far the bit rate may exceed the target or jellyfin-ffmpeg's own,
/// whichever is higher, as a share of it. Spending less is allowed.
pub const BIT_RATE_TOLERANCE: f64 = 0.10;

/// The least seconds of signal it must encode per second.
pub const MIN_REAL_TIME_FACTOR: f64 = 4.0;

/// What an encoder must reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderFloor {
    /// The decoded round trip equals the input.
    BitExact,
    /// Undamaged: the timing of jellyfin-ffmpeg's encoder (same lag,
    /// length within a frame), every channel and every block near its
    /// quality, the bit rate not above its own, and fast enough to
    /// stream (ADR 0040).
    Undamaged,
}

/// One lossy round trip: ours and jellyfin-ffmpeg's.
#[derive(Debug, Clone, PartialEq)]
pub struct LossyRoundTrip {
    pub codec: AudioCodec,
    pub ours: SignalComparison,
    pub ffmpeg: SignalComparison,
    /// Bits per second our packets took.
    pub bit_rate: f64,
    /// Bits per second jellyfin-ffmpeg's packets took.
    pub ffmpeg_bit_rate: f64,
    pub target_bit_rate: u32,
    /// Seconds of signal encoded per second of encoding.
    pub real_time_factor: f64,
}

impl EncoderFloor {
    #[must_use]
    pub fn of(codec: AudioCodec) -> Self {
        if codec.is_lossless() {
            Self::BitExact
        } else {
            Self::Undamaged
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
    let ours = &round_trip.ours;
    let theirs = &round_trip.ffmpeg;
    let frame =
        i64::try_from(crate::decoder_floor::max_frame_length(round_trip.codec)).unwrap_or(i64::MAX);
    let allowed_bit_rate = f64::from(round_trip.target_bit_rate).max(round_trip.ffmpeg_bit_rate)
        * (1.0 + BIT_RATE_TOLERANCE);
    if ours.lag != theirs.lag {
        Some(format!("lag {}, jellyfin-ffmpeg {}", ours.lag, theirs.lag))
    } else if (ours.frame_difference - theirs.frame_difference).abs() >= frame {
        Some(format!(
            "{} frames longer than the input, jellyfin-ffmpeg {}",
            ours.frame_difference, theirs.frame_difference
        ))
    } else if ours.min_snr_db() < theirs.min_snr_db() - SNR_MARGIN_DB {
        Some(format!(
            "worst channel {:.1} dB, jellyfin-ffmpeg {:.1} dB",
            ours.min_snr_db(),
            theirs.min_snr_db()
        ))
    } else if ours.worst_block_snr_db < theirs.worst_block_snr_db - BLOCK_MARGIN_DB {
        Some(format!(
            "worst block {:.1} dB, jellyfin-ffmpeg {:.1} dB",
            ours.worst_block_snr_db, theirs.worst_block_snr_db
        ))
    } else if round_trip.bit_rate > allowed_bit_rate {
        Some(format!(
            "{:.0} bit/s, target {}, jellyfin-ffmpeg {:.0}",
            round_trip.bit_rate, round_trip.target_bit_rate, round_trip.ffmpeg_bit_rate
        ))
    } else if round_trip.real_time_factor < MIN_REAL_TIME_FACTOR {
        Some(format!("{:.1}x real time", round_trip.real_time_factor))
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
            worst_block_snr_db: snr,
            bit_exact: snr.is_infinite(),
            frame_difference: 0,
            compared_frames: 1000,
        }
    }

    fn lossy(ours: f64, theirs: f64, bit_rate: f64) -> LossyRoundTrip {
        LossyRoundTrip {
            codec: AudioCodec::Aac,
            ours: comparison(ours),
            ffmpeg: comparison(theirs),
            bit_rate,
            ffmpeg_bit_rate: 128_000.0,
            target_bit_rate: 128_000,
            real_time_factor: 50.0,
        }
    }

    #[test]
    fn floors_by_codec() {
        assert_eq!(EncoderFloor::of(AudioCodec::Flac), EncoderFloor::BitExact);
        assert_eq!(EncoderFloor::of(AudioCodec::Opus), EncoderFloor::Undamaged);
        assert_eq!(lossless_shortfall(&comparison(f64::INFINITY)), None);
        assert!(
            lossless_shortfall(&comparison(96.0)).is_some(),
            "near is not exact"
        );
    }

    #[test]
    fn lossy_damage_checks() {
        assert_eq!(lossy_shortfall(&lossy(17.5, 20.0, 130_000.0)), None);
        let worse = lossy_shortfall(&lossy(16.5, 20.0, 128_000.0));
        assert!(
            worse.is_some_and(|reason| reason.contains("16.5 dB")),
            "3.5 dB worse"
        );
        let mut damaged = lossy(20.0, 20.0, 128_000.0);
        damaged.ours.worst_block_snr_db = 3.0;
        damaged.ffmpeg.worst_block_snr_db = 10.0;
        assert!(lossy_shortfall(&damaged).is_some_and(|reason| reason.contains("block")));
        let mut late = lossy(20.0, 20.0, 128_000.0);
        late.ours.lag = 1024;
        assert!(lossy_shortfall(&late).is_some_and(|reason| reason.contains("lag")));
        let fat = lossy_shortfall(&lossy(25.0, 20.0, 150_000.0));
        assert!(
            fat.is_some_and(|reason| reason.contains("150000 bit/s")),
            "17 % over"
        );
        let mut generous = lossy(25.0, 20.0, 150_000.0);
        generous.ffmpeg_bit_rate = 140_000.0;
        assert_eq!(lossy_shortfall(&generous), None, "within 10 % of ffmpeg's");
        let mut slow = lossy(20.0, 20.0, 128_000.0);
        slow.real_time_factor = 2.0;
        assert!(lossy_shortfall(&slow).is_some_and(|reason| reason.contains("real time")));
    }
}
