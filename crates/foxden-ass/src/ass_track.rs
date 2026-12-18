//! `AssTrack`: a script's events as they show over time: which are
//! active at a moment, resolved for it, laid out and moved out of each
//! other's way, as libass composes a frame (ADR 0036). Drawing is the
//! caller's: the browser's canvas, or the raster backend for burn-in.

use std::collections::HashMap;

use crate::ass_collisions;
use crate::ass_collisions::Candidate;
use crate::ass_collisions::Direction;
use crate::ass_layout::EventLayout;
use crate::ass_layout::Scale;
use crate::ass_layout::TextMeasure;
use crate::ass_script::AssScript;
use crate::ass_text::Placement;
use crate::ass_text::StyledEvent;

/// A script's events and where showing events were placed.
#[derive(Debug, Clone)]
pub struct AssTrack {
    events: Vec<StyledEvent>,
    play_res_x: f64,
    play_res_y: f64,
    scaled_border: bool,
    /// The vertical shift each showing event got to avoid others (script
    /// pixels), kept while it shows.
    shifts: HashMap<usize, f64>,
}

/// An event showing at a moment: resolved for it and laid out.
#[derive(Debug, Clone)]
pub struct ShownEvent {
    pub event: StyledEvent,
    pub layout: EventLayout,
}

impl AssTrack {
    pub fn new(script: &AssScript) -> Self {
        let mut events = Vec::with_capacity(script.events.len());
        for event in &script.events {
            events.push(StyledEvent::new(event, script));
        }
        Self {
            events,
            play_res_x: script.play_res_x,
            play_res_y: script.play_res_y,
            scaled_border: script.scaled_border_and_shadow,
            shifts: HashMap::new(),
        }
    }

    /// The events showing at `time` (seconds), by index in file order.
    pub fn active(&self, time: f64) -> Vec<usize> {
        let mut active = Vec::new();
        for (index, event) in self.events.iter().enumerate() {
            if event.start <= time && time < event.end {
                active.push(index);
            }
        }
        active
    }

    /// Whether any of `active` changes while it shows (moves, fades,
    /// transforms, karaoke), so that each moment needs drawing.
    pub fn is_animated(&self, active: &[usize]) -> bool {
        active.iter().any(|index| {
            self.events
                .get(*index)
                .is_some_and(StyledEvent::is_animated)
        })
    }

    /// How script pixels map onto a picture `width` by `height` pixels
    /// on the screen, of a video `video_height` pixels high (0 when
    /// unknown).
    pub fn scale(&self, width: f64, height: f64, video_height: f64) -> Scale {
        let scale_y = height / self.play_res_y;
        let border = if !self.scaled_border && video_height > 0.0 {
            height / video_height
        } else {
            scale_y
        };
        Scale {
            x: width / self.play_res_x,
            y: scale_y,
            border,
            width,
            height,
        }
    }

    /// The events showing at `time`, layer by layer (file order within
    /// a layer), laid out at `scale` and moved out of each other's way;
    /// an event keeps the place it first got while it shows.
    pub fn shown(
        &mut self,
        time: f64,
        scale: &Scale,
        measure: &mut dyn TextMeasure,
    ) -> Vec<ShownEvent> {
        let mut active = self.active(time);
        // Events that no longer show forget their place.
        self.shifts.retain(|index, _| active.contains(index));
        active.sort_by_key(|index| self.events[*index].layer);
        let mut shown = Vec::with_capacity(active.len());
        for index in &active {
            let event = self.events[*index].at(time);
            let layout = EventLayout::new(
                &event,
                (self.play_res_x, self.play_res_y),
                scale,
                time,
                measure,
            );
            shown.push(ShownEvent { event, layout });
        }
        self.avoid_collisions(&active, &mut shown, scale.y);
        shown
    }

    /// Moves events placed by their margins out of each other's way,
    /// layer by layer.
    fn avoid_collisions(&mut self, active: &[usize], shown: &mut [ShownEvent], scale_y: f64) {
        let mut start = 0;
        while start < shown.len() {
            let layer = shown[start].event.layer;
            let mut end = start;
            while end < shown.len() && shown[end].event.layer == layer {
                end += 1;
            }
            let mut members = Vec::new();
            let mut candidates = Vec::new();
            for member in start..end {
                let event = &shown[member].event;
                let Some(bounds) = shown[member].layout.bounds() else {
                    continue;
                };
                if !matches!(event.placement, Placement::Margins) {
                    continue;
                }
                let direction = if event.alignment >= 7 {
                    Direction::Down
                } else {
                    Direction::Up
                };
                let kept = self
                    .shifts
                    .get(&active[member])
                    .map(|shift| shift * scale_y);
                candidates.push(Candidate {
                    bounds,
                    direction,
                    kept,
                });
                members.push(member);
            }
            let shifts = ass_collisions::place(&candidates);
            for (member, shift) in members.into_iter().zip(shifts) {
                shown[member].layout.shift(shift);
                self.shifts.insert(active[member], shift / scale_y);
            }
            start = end;
        }
    }
}

impl ShownEvent {
    /// Moves the events placed by bottom margins (alignments 1 to 3, no
    /// `\pos` or `\move`) up together, just enough that none reaches
    /// below `limit` (screen pixels, as their layout): a player's
    /// controls showing over the bottom of the picture. Signs placed by
    /// position and other alignments stay where the script puts them.
    pub fn lift_bottom(shown: &mut [ShownEvent], limit: f64) {
        let is_bottom = |shown: &ShownEvent| {
            shown.event.alignment <= 3 && matches!(shown.event.placement, Placement::Margins)
        };
        let mut lift: f64 = 0.0;
        for event in shown.iter().filter(|event| is_bottom(event)) {
            if let Some(bounds) = event.layout.bounds() {
                lift = lift.max(bounds.bottom - limit);
            }
        }
        if lift <= 0.0 {
            return;
        }
        for event in shown.iter_mut().filter(|event| is_bottom(event)) {
            event.layout.shift(-lift);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ass_text::RunStyle;

    /// Every character is as wide as the font size (screen pixels).
    struct Fixed;

    impl TextMeasure for Fixed {
        fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64 {
            #[expect(clippy::cast_precision_loss, reason = "short test strings")]
            let count = text.chars().count() as f64;
            count * style.font_size * scale.y
        }

        fn ascent_ratio(&mut self, _style: &RunStyle) -> f64 {
            0.75
        }
    }

    /// Two bottom events overlapping from 1 s to 3 s, a layer-1 event
    /// from 0 s and one placed by `\pos`.
    fn track() -> AssTrack {
        AssTrack::new(&AssScript::parse(
            "[Script Info]\nPlayResX: 200\nPlayResY: 100\nScaledBorderAndShadow: no\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, Alignment, MarginL, MarginR, MarginV\nStyle: Default,Sans,10,2,20,20,10\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 1,0:00:00.00,0:00:05.00,Default,top layer\nDialogue: 0,0:00:01.00,0:00:04.00,Default,first\nDialogue: 0,0:00:02.00,0:00:03.00,Default,second\nDialogue: 0,0:00:02.00,0:00:03.00,Default,{\\pos(100,50)}placed\n",
        ))
    }

    #[test]
    fn bottom_events_lift_together_above_a_limit() {
        let mut track = track();
        let scale = track.scale(400.0, 200.0, 0.0);
        let bottoms = |shown: &[ShownEvent]| -> Vec<(bool, f64)> {
            shown
                .iter()
                .map(|event| {
                    let placed = !matches!(event.event.placement, Placement::Margins);
                    (placed, event.layout.bounds().expect("text").bottom)
                })
                .collect()
        };
        let mut shown = track.shown(2.5, &scale, &mut Fixed);
        let before = bottoms(&shown);
        // MarginV 10 at a scale of 2: the lowest line ends 20 px above
        // the picture's bottom (200).
        let lowest = before
            .iter()
            .filter(|(placed, _)| !placed)
            .map(|(_, bottom)| *bottom)
            .fold(f64::MIN, f64::max);
        assert!((lowest - 180.0).abs() < 1e-9, "{before:?}");

        ShownEvent::lift_bottom(&mut shown, 200.0);
        assert_eq!(bottoms(&shown), before, "nothing reaches the limit");

        ShownEvent::lift_bottom(&mut shown, 150.0);
        for ((placed, was), (_, is)) in before.iter().zip(bottoms(&shown)) {
            let expected = if *placed { *was } else { was - 30.0 };
            assert!(
                (is - expected).abs() < 1e-9,
                "bottom events move up together, a placed one stays: {before:?}"
            );
        }
    }

    #[test]
    fn active_events_and_their_layers() {
        let mut track = track();
        assert_eq!(track.active(0.5), vec![0]);
        assert_eq!(track.active(2.5), vec![0, 1, 2, 3]);
        assert_eq!(track.active(4.0), vec![0], "ends are exclusive");
        assert!(!track.is_animated(&[0, 1]), "plain events are still");
        let scale = track.scale(400.0, 200.0, 0.0);
        let layers: Vec<i32> = track
            .shown(2.5, &scale, &mut Fixed)
            .iter()
            .map(|shown| shown.event.layer)
            .collect();
        assert_eq!(layers, vec![0, 0, 0, 1], "drawn layer by layer");
    }

    #[test]
    fn borders_scale_with_the_video_unless_the_script_says_so() {
        let track = track();
        let scale = track.scale(400.0, 200.0, 1000.0);
        assert!(
            (scale.x - 2.0).abs() < 1e-9 && (scale.y - 2.0).abs() < 1e-9,
            "play resolution to picture: {scale:?}"
        );
        assert!(
            (scale.border - 0.2).abs() < 1e-9,
            "ScaledBorderAndShadow: no scales by the video: {scale:?}"
        );
    }

    #[test]
    fn colliding_events_keep_the_place_they_first_got() {
        let mut track = track();
        let scale = track.scale(200.0, 100.0, 0.0);
        let top = |shown: &[ShownEvent], index: usize| shown[index].layout.lines[0].top;
        let alone = track.shown(1.5, &scale, &mut Fixed);
        let first_alone = top(&alone, 0);
        let both = track.shown(2.5, &scale, &mut Fixed);
        assert!(
            (top(&both, 0) - first_alone).abs() < 1e-9,
            "the first event stays put: {} vs {first_alone}",
            top(&both, 0)
        );
        assert!(
            top(&both, 1) < first_alone - 9.0,
            "the second moves above it: {}",
            top(&both, 1)
        );
        let anchor = both[2].layout.anchor;
        assert!(
            (anchor.x - 100.0).abs() < 1e-9 && (anchor.y - 50.0).abs() < 1e-9,
            "positioned events are not moved: {anchor:?}"
        );
    }
}
