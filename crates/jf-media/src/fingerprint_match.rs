//! `FingerprintMatch`: the longest stretch of audio two chromaprint
//! fingerprints share (ADR 0031), as Jellyfin's Intro Skipper plugin
//! finds intros: alignments proposed by identical points, then along each
//! the points within a few differing bits matching, short gaps bridged.

use std::collections::HashMap;
use std::ops::Range;

/// Seconds covered by one chromaprint point (11 025 Hz, hop 1365).
pub const SECONDS_PER_POINT: f64 = 0.123_8;

/// How strict a match is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSettings {
    /// Points match when at most this many of their 32 bits differ.
    pub max_bit_errors: u32,
    /// Unmatched points bridged inside one run.
    pub max_gap_points: usize,
    /// The shortest and longest run accepted, in points.
    pub min_points: usize,
    pub max_points: usize,
    /// Alignments tried, the most voted first.
    pub candidate_shifts: usize,
}

impl MatchSettings {
    /// Runs between `min_seconds` and `max_seconds`, Intro Skipper's
    /// tolerances (6 bits, 3.5 s gaps).
    #[must_use]
    pub fn for_seconds(min_seconds: f64, max_seconds: f64) -> Self {
        Self {
            max_bit_errors: 6,
            max_gap_points: points_in(3.5),
            min_points: points_in(min_seconds),
            max_points: points_in(max_seconds),
            candidate_shifts: 8,
        }
    }
}

/// The number of points in `seconds`.
#[must_use]
pub fn points_in(seconds: f64) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "durations are small and positive"
    )]
    let points = (seconds.max(0.0) / SECONDS_PER_POINT).round() as usize;
    points
}

/// A stretch shared by two fingerprints, in points of each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FingerprintMatch {
    pub first: Range<usize>,
    pub second: Range<usize>,
}

impl FingerprintMatch {
    #[must_use]
    pub fn len(&self) -> usize {
        self.first.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.first.is_empty()
    }
}

/// The longest stretch `first` and `second` share within the settings'
/// bounds, if any.
#[must_use]
pub fn longest_match(
    first: &[u32],
    second: &[u32],
    settings: MatchSettings,
) -> Option<FingerprintMatch> {
    let mut best: Option<FingerprintMatch> = None;
    for shift in candidate_shifts(first, second, settings.candidate_shifts) {
        let Some(run) = longest_run(first, second, shift, settings) else {
            continue;
        };
        if best.as_ref().is_none_or(|found| run.len() > found.len()) {
            best = Some(run);
        }
    }
    best
}

/// Offsets (index in `first` minus index in `second`) where identical
/// points line up, the most frequent first.
fn candidate_shifts(first: &[u32], second: &[u32], count: usize) -> Vec<isize> {
    let mut positions: HashMap<u32, Vec<usize>> = HashMap::new();
    for (index, point) in second.iter().enumerate() {
        positions.entry(*point).or_default().push(index);
    }
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for (index, point) in first.iter().enumerate() {
        for other in positions.get(point).into_iter().flatten() {
            let shift = offset(index) - offset(*other);
            *votes.entry(shift).or_default() += 1;
        }
    }
    let mut ranked: Vec<isize> = votes
        .iter()
        .filter(|(_, count)| **count >= 2)
        .map(|(shift, _)| *shift)
        .collect();
    ranked.sort_by_key(|shift| (std::cmp::Reverse(votes[shift]), *shift));
    ranked.into_iter().take(count).collect()
}

/// The longest run of matching points with `first[i]` against
/// `second[i - shift]`, gaps bridged, within the bounds. Only points in a
/// dense stretch (most of their neighbours match too) start or continue a
/// run, so stray matches in unrelated audio do not stretch it; the run
/// then takes in the matching points right next to it.
fn longest_run(
    first: &[u32],
    second: &[u32],
    shift: isize,
    settings: MatchSettings,
) -> Option<FingerprintMatch> {
    let start = usize::try_from(shift.max(0)).unwrap_or(0);
    let end = first
        .len()
        .min(usize::try_from(offset(second.len()) + shift).unwrap_or(0));
    let mut matched = Vec::with_capacity(end.saturating_sub(start));
    for (index, point) in first.iter().enumerate().take(end).skip(start) {
        let other = usize::try_from(offset(index) - shift).unwrap_or(0);
        matched.push((point ^ second[other]).count_ones() <= settings.max_bit_errors);
    }
    let best = longest_dense_run(&matched, settings.max_gap_points)?;
    let best = best.start + start..best.end + start;
    if best.len() < settings.min_points || best.len() > settings.max_points {
        return None;
    }
    let other_start = usize::try_from(offset(best.start) - shift).unwrap_or(0);
    Some(FingerprintMatch {
        second: other_start..other_start + best.len(),
        first: best,
    })
}

/// Points either side of a point that decide whether it is in a dense
/// stretch, and how many of the window's points must match.
const DENSITY_RADIUS: usize = 4;
const DENSITY_MINIMUM: usize = 5;

/// The longest run over `matched` whose dense points are at most
/// `max_gap` apart, widened over the matching points next to it.
fn longest_dense_run(matched: &[bool], max_gap: usize) -> Option<Range<usize>> {
    let mut best: Option<Range<usize>> = None;
    let mut current: Option<Range<usize>> = None;
    for index in 0..matched.len() {
        let window = &matched
            [index.saturating_sub(DENSITY_RADIUS)..matched.len().min(index + DENSITY_RADIUS + 1)];
        let dense =
            matched[index] && window.iter().filter(|point| **point).count() >= DENSITY_MINIMUM;
        if !dense {
            continue;
        }
        current = match current {
            Some(run) if index - run.end <= max_gap => Some(run.start..index + 1),
            _ => Some(index..index + 1),
        };
        if let Some(run) = &current
            && best.as_ref().is_none_or(|found| run.len() > found.len())
        {
            best = Some(run.clone());
        }
    }
    let mut best = best?;
    while best.start > 0 && matched[best.start - 1] {
        best.start -= 1;
    }
    while best.end < matched.len() && matched[best.end] {
        best.end += 1;
    }
    Some(best)
}

fn offset(index: usize) -> isize {
    isize::try_from(index).unwrap_or(isize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic pseudo-random fingerprint.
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

    fn settings() -> MatchSettings {
        MatchSettings {
            max_bit_errors: 6,
            max_gap_points: 5,
            min_points: 20,
            max_points: 400,
            candidate_shifts: 8,
        }
    }

    #[test]
    fn a_shared_stretch_at_different_offsets() {
        let opening = noise(7, 150);
        let mut first = noise(1, 40);
        first.extend(&opening);
        first.extend(noise(2, 100));
        let mut second = noise(3, 90);
        // The same audio, re-encoded: a bit flipped here and there.
        second.extend(opening.iter().enumerate().map(|(index, point)| {
            if index % 10 == 0 {
                point ^ 0b101
            } else {
                *point
            }
        }));
        second.extend(noise(4, 60));
        let found = longest_match(&first, &second, settings()).expect("a match");
        assert_eq!(found.first, 40..190, "where it is in the first");
        assert_eq!(found.second, 90..240, "and in the second");
    }

    #[test]
    fn gaps_are_bridged_and_bounds_hold() {
        let opening = noise(9, 100);
        let mut damaged = opening.clone();
        for point in &mut damaged[45..49] {
            *point = !*point;
        }
        let found = longest_match(&opening, &damaged, settings()).expect("a match");
        assert_eq!(found.first, 0..100, "a 4-point gap is bridged");
        let strict = MatchSettings {
            max_gap_points: 2,
            ..settings()
        };
        let found = longest_match(&opening, &damaged, strict).expect("a match");
        assert_eq!(found.first, 49..100, "without bridging, the longer part");
        let short = MatchSettings {
            max_points: 50,
            ..settings()
        };
        assert!(
            longest_match(&opening, &opening, short).is_none(),
            "too long to be an intro"
        );
        assert!(
            longest_match(&noise(1, 200), &noise(2, 200), settings()).is_none(),
            "unrelated audio"
        );
    }

    #[test]
    fn stray_matches_do_not_stretch_a_run() {
        let opening = noise(9, 100);
        let lead = noise(5, 40);
        let mut other_lead = noise(6, 40);
        for index in [10, 15, 20, 25, 30, 35] {
            other_lead[index] = lead[index];
        }
        let first = [lead, opening.clone()].concat();
        let second = [other_lead, opening].concat();
        let found = longest_match(&first, &second, settings()).expect("a match");
        assert_eq!(
            found.first,
            40..140,
            "the lead-in's stray matches are left out"
        );
    }
}
