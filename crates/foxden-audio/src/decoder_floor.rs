//! `DecoderFloor`: what a native decoder must reach against
//! jellyfin-ffmpeg's decode of the same stream to be used (ADR 0040).

use crate::audio_codec::AudioCodec;
use crate::signal_compare::SignalComparison;

/// SNR a lossy decoder needs unless its codec has a lower floor.
pub const LOSSY_SNR_DB: f64 = 60.0;

/// How close a decoder must come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DecoderFloor {
    /// Every sample equal, same length, no shift.
    BitExact,
    /// Every channel at least `db` after the best lag, and the lengths
    /// within one frame.
    Snr {
        db: f64,
        /// Why the floor is below `LOSSY_SNR_DB`, when it is.
        reason: Option<&'static str>,
    },
}

impl DecoderFloor {
    /// The floor for `codec`.
    #[must_use]
    pub fn of(codec: AudioCodec) -> Self {
        match codec {
            _ if codec.is_lossless() => Self::BitExact,
            AudioCodec::Ac3 | AudioCodec::Eac3 => Self::Snr {
                db: 30.0,
                reason: Some(
                    "decoders fill zero-bit mantissas with their own random dither (dithflag), so two correct decoders differ by flat noise",
                ),
            },
            _ => Self::Snr {
                db: LOSSY_SNR_DB,
                reason: None,
            },
        }
    }

    /// Why `comparison` falls short, or `None` when it passes; `codec`
    /// gives the frame length the length check allows.
    #[must_use]
    pub fn shortfall(&self, codec: AudioCodec, comparison: &SignalComparison) -> Option<String> {
        match self {
            Self::BitExact => (!comparison.bit_exact).then(|| {
                format!(
                    "not bit-exact: lag {}, {} frames longer, worst channel {:.1} dB",
                    comparison.lag,
                    comparison.frame_difference,
                    comparison.min_snr_db()
                )
            }),
            Self::Snr { db, .. } => {
                let frame = i64::try_from(max_frame_length(codec)).unwrap_or(i64::MAX);
                if comparison.min_snr_db() < *db {
                    Some(format!(
                        "worst channel {:.1} dB, below {db} dB (lag {})",
                        comparison.min_snr_db(),
                        comparison.lag
                    ))
                } else if comparison.frame_difference.abs() >= frame {
                    Some(format!(
                        "{} frames longer, a frame is up to {frame}",
                        comparison.frame_difference
                    ))
                } else {
                    None
                }
            }
        }
    }
}

/// The jellyfin-ffmpeg decoder the harness compares `codec` with, when
/// not ffmpeg's default. For Opus that is libopus, the RFC 6716 reference
/// decoder: ffmpeg's own Opus decoder runs up to two samples off it on
/// mono, SILK and surround streams (about 20 dB), where two independent
/// ports of libopus agree with libopus at 80 to 88 dB.
#[must_use]
pub fn reference_decoder(codec: AudioCodec) -> Option<&'static str> {
    (codec == AudioCodec::Opus).then_some("libopus")
}

/// The lag the harness searches for `codec`: two frames for lossy codecs
/// (decoders differ in delay); a little for lossless ones, which must not
/// be shifted at all, so a shift is only reported.
#[must_use]
pub fn max_lag(codec: AudioCodec) -> usize {
    if codec.is_lossless() {
        64
    } else {
        2 * max_frame_length(codec)
    }
}

/// The most frames one packet of `codec` decodes to: the length tolerance.
#[must_use]
pub fn max_frame_length(codec: AudioCodec) -> usize {
    match codec {
        AudioCodec::Pcm(_) => 1,
        AudioCodec::TrueHd | AudioCodec::Mlp => 40,
        AudioCodec::Mp2 | AudioCodec::Mp3 => 1152,
        AudioCodec::Ac3 | AudioCodec::Eac3 => 1536,
        // SBR doubles the 1024 frames of the core.
        AudioCodec::Aac => 2048,
        AudioCodec::Dts | AudioCodec::Alac => 4096,
        // 120 ms at 48 kHz.
        AudioCodec::Opus => 5760,
        AudioCodec::Vorbis => 8192,
        AudioCodec::Flac => 65535,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison(snr: f64, lag: i64, frame_difference: i64) -> SignalComparison {
        SignalComparison {
            lag,
            channel_snr_db: vec![snr, 90.0],
            worst_block_snr_db: snr,
            bit_exact: snr.is_infinite() && lag == 0 && frame_difference == 0,
            frame_difference,
            compared_frames: 48000,
        }
    }

    #[test]
    fn lossless_needs_bit_exact() {
        let floor = DecoderFloor::of(AudioCodec::Flac);
        assert_eq!(floor, DecoderFloor::BitExact);
        assert_eq!(
            floor.shortfall(AudioCodec::Flac, &comparison(f64::INFINITY, 0, 0)),
            None
        );
        let off = floor.shortfall(AudioCodec::Flac, &comparison(140.0, 0, 0));
        assert!(
            off.is_some_and(|reason| reason.contains("not bit-exact")),
            "near is not exact"
        );
    }

    #[test]
    fn lossy_needs_its_snr_and_length() {
        let floor = DecoderFloor::of(AudioCodec::Mp3);
        assert_eq!(
            floor.shortfall(AudioCodec::Mp3, &comparison(75.0, -529, 1151)),
            None
        );
        let quiet = floor.shortfall(AudioCodec::Mp3, &comparison(59.0, 0, 0));
        assert!(
            quiet.is_some_and(|reason| reason.contains("59.0 dB")),
            "below 60 dB"
        );
        let long = floor.shortfall(AudioCodec::Mp3, &comparison(75.0, 0, 1152));
        assert!(
            long.is_some_and(|reason| reason.contains("1152 frames longer")),
            "a whole frame"
        );
    }

    #[test]
    fn ac3_has_a_lower_floor_with_its_reason() {
        let DecoderFloor::Snr { db, reason } = DecoderFloor::of(AudioCodec::Eac3) else {
            panic!("E-AC-3 is lossy");
        };
        assert!((db - 30.0).abs() < f64::EPSILON, "{db}");
        assert!(reason.is_some(), "a lower floor says why");
    }
}
