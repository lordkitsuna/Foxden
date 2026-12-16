//! `SeasonSegments`: intros and credits found by comparing the
//! fingerprints of a season's episodes (ADR 0031): each episode takes the
//! longest stretch it shares with any other episode of the season.

use std::ops::Range;

use crate::fingerprint_match;
use crate::fingerprint_match::MatchSettings;

/// Intros last 15 s to 150 s; credits 15 s to 300 s.
const MIN_SECONDS: f64 = 15.0;
const MAX_INTRO_SECONDS: f64 = 150.0;
const MAX_CREDITS_SECONDS: f64 = 300.0;
/// Boundaries move to a keyframe this close.
const KEYFRAME_TOLERANCE_TICKS: i64 = 15_000_000;
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// An episode's fingerprints: its opening part and its closing part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeAudio {
    pub start: Vec<u32>,
    pub end: Vec<u32>,
    /// Where the closing part starts, in ticks from the start.
    pub end_offset_ticks: i64,
}

/// A detected span, in ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// What one episode got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EpisodeSegments {
    pub intro: Option<Span>,
    pub credits: Option<Span>,
}

/// The intro and credits of each episode, in order.
#[must_use]
pub fn detect(episodes: &[EpisodeAudio]) -> Vec<EpisodeSegments> {
    let intro = MatchSettings::for_seconds(MIN_SECONDS, MAX_INTRO_SECONDS);
    let credits = MatchSettings::for_seconds(MIN_SECONDS, MAX_CREDITS_SECONDS);
    let mut found = Vec::with_capacity(episodes.len());
    for (index, episode) in episodes.iter().enumerate() {
        let others = || {
            episodes
                .iter()
                .enumerate()
                .filter(move |(other, _)| *other != index)
        };
        let intro_span = best(
            &episode.start,
            others().map(|(_, other)| &other.start),
            intro,
            0,
        );
        let credits_span = best(
            &episode.end,
            others().map(|(_, other)| &other.end),
            credits,
            episode.end_offset_ticks,
        );
        found.push(EpisodeSegments {
            intro: intro_span,
            credits: credits_span,
        });
    }
    found
}

/// A point is computed from its own frame and the next 15 (the widest
/// chromaprint classifier), so a shared stretch stops matching shortly
/// before its end: 12 points (1.5 s) on generated clips. Runs are
/// lengthened by that much.
const TRAILING_POINTS: usize = 12;

/// The longest match of `own` with any of `others`, as ticks after
/// `offset_ticks`.
fn best<'a>(
    own: &[u32],
    others: impl Iterator<Item = &'a Vec<u32>>,
    settings: MatchSettings,
    offset_ticks: i64,
) -> Option<Span> {
    let mut longest: Option<Range<usize>> = None;
    for other in others {
        if let Some(found) = fingerprint_match::longest_match(own, other, settings)
            && longest
                .as_ref()
                .is_none_or(|range| found.len() > range.len())
        {
            longest = Some(found.first);
        }
    }
    let range = longest?;
    let end = own.len().min(range.end + TRAILING_POINTS);
    Some(Span {
        start_ticks: offset_ticks + point_ticks(range.start),
        end_ticks: offset_ticks + point_ticks(end),
    })
}

fn point_ticks(points: usize) -> i64 {
    let seconds =
        f64::from(u32::try_from(points).unwrap_or(u32::MAX)) * fingerprint_match::SECONDS_PER_POINT;
    #[expect(clippy::cast_possible_truncation, reason = "a few minutes of ticks")]
    let ticks = (seconds * TICKS_PER_SECOND).round() as i64;
    ticks
}

/// `ticks` moved to the nearest of `keyframes` (sorted) within 1.5 s.
#[must_use]
pub fn snap_to_keyframe(ticks: i64, keyframes: &[i64]) -> i64 {
    let index = keyframes.partition_point(|keyframe| *keyframe < ticks);
    let candidates = [index.checked_sub(1), Some(index)];
    candidates
        .into_iter()
        .flatten()
        .filter_map(|index| keyframes.get(index))
        .min_by_key(|keyframe| (*keyframe - ticks).abs())
        .filter(|keyframe| (*keyframe - ticks).abs() <= KEYFRAME_TOLERANCE_TICKS)
        .copied()
        .unwrap_or(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32, length: usize) -> Vec<u32> {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state
            })
            .collect()
    }

    fn joined(parts: &[Vec<u32>]) -> Vec<u32> {
        parts.concat()
    }

    #[test]
    fn a_season_shares_its_opening_and_ending() {
        let opening = noise(100, 400);
        let ending = noise(200, 600);
        let episodes: Vec<EpisodeAudio> = (0..3_u32)
            .map(|number| {
                let lead = 50 + 30 * usize::try_from(number).expect("small");
                EpisodeAudio {
                    start: joined(&[
                        noise(number + 1, lead),
                        opening.clone(),
                        noise(number + 11, 300),
                    ]),
                    end: joined(&[
                        noise(number + 21, 100),
                        ending.clone(),
                        noise(number + 31, 40),
                    ]),
                    end_offset_ticks: 10_000_000_000,
                }
            })
            .collect();
        let found = detect(&episodes);
        for (number, segments) in found.iter().enumerate() {
            let lead = 50 + 30 * number;
            let intro = segments.intro.expect("an intro");
            assert_eq!(intro.start_ticks, point_ticks(lead), "episode {number}");
            assert_eq!(
                intro.end_ticks,
                point_ticks(lead + 400 + TRAILING_POINTS),
                "episode {number}"
            );
            let credits = segments.credits.expect("credits");
            assert_eq!(credits.start_ticks, 10_000_000_000 + point_ticks(100));
        }
        let single = detect(&episodes[..1]);
        assert_eq!(
            single,
            [EpisodeSegments::default()],
            "nothing to compare with"
        );
    }

    #[test]
    fn boundaries_snap_to_close_keyframes() {
        let keyframes = [0, 20_000_000, 50_000_000, 90_000_000];
        assert_eq!(snap_to_keyframe(21_000_000, &keyframes), 20_000_000);
        assert_eq!(snap_to_keyframe(45_000_000, &keyframes), 50_000_000);
        assert_eq!(
            snap_to_keyframe(70_000_000, &keyframes),
            70_000_000,
            "too far from both"
        );
        assert_eq!(snap_to_keyframe(70_000_000, &[]), 70_000_000);
    }
}
