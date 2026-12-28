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
use crate::event_timeline::EventTimeline;

/// A script's events and where showing events were placed.
#[derive(Debug, Clone)]
pub struct AssTrack {
    events: Vec<StyledEvent>,
    /// Whether each event changes while it shows.
    animated: Vec<bool>,
    timeline: EventTimeline,
    play_res_x: f64,
    play_res_y: f64,
    /// The script's `LayoutResY`, when it names both `LayoutResX` and
    /// `LayoutResY` (libass's `ass_layout_res`).
    layout_res_y: Option<f64>,
    scaled_border: bool,
    /// The vertical shift each showing event got to avoid others (script
    /// pixels), kept while it shows.
    shifts: HashMap<usize, f64>,
    /// The layouts of showing events that do not change, before
    /// collisions moved them, at `layout_scale`: laying out measures
    /// text, and while one event is animated every frame is drawn.
    layouts: HashMap<usize, ShownEvent>,
    layout_scale: Option<Scale>,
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
        let animated = events.iter().map(StyledEvent::is_animated).collect();
        let timeline = EventTimeline::new(&events);
        Self {
            events,
            animated,
            timeline,
            play_res_x: script.play_res_x,
            play_res_y: script.play_res_y,
            layout_res_y: (script.layout_res_x > 0.0 && script.layout_res_y > 0.0)
                .then_some(script.layout_res_y),
            scaled_border: script.scaled_border_and_shadow,
            shifts: HashMap::new(),
            layouts: HashMap::new(),
            layout_scale: None,
        }
    }

    /// The events showing at `time` (seconds), by index in file order.
    pub fn active(&self, time: f64) -> Vec<usize> {
        self.timeline.active(&self.events, time)
    }

    /// Whether any of `active` changes while it shows (moves, fades,
    /// transforms, karaoke), so that each moment needs drawing.
    pub fn is_animated(&self, active: &[usize]) -> bool {
        active
            .iter()
            .any(|index| self.animated.get(*index).copied().unwrap_or(false))
    }

    /// How script pixels map onto a picture `width` by `height` pixels
    /// on the screen, of a video `video_height` pixels high (0 when
    /// unknown).
    pub fn scale(&self, width: f64, height: f64, video_height: f64) -> Scale {
        let scale_y = height / self.play_res_y;
        // Blur, and unscaled borders, follow libass's layout resolution:
        // the script's `LayoutRes`, else the video's storage size, else
        // the play resolution.
        let layout_height = match self.layout_res_y {
            Some(layout_res_y) => layout_res_y,
            None if video_height > 0.0 => video_height,
            None => self.play_res_y,
        };
        let blur = height / layout_height;
        let border = if self.scaled_border { scale_y } else { blur };
        Scale {
            x: width / self.play_res_x,
            y: scale_y,
            border,
            blur,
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
        if self.layout_scale != Some(*scale) {
            self.layouts.clear();
            self.layout_scale = Some(*scale);
        }
        self.layouts.retain(|index, _| active.contains(index));
        active.sort_by_key(|index| self.events[*index].layer);
        let mut shown = Vec::with_capacity(active.len());
        for index in &active {
            if let Some(kept) = self.layouts.get(index) {
                shown.push(kept.clone());
                continue;
            }
            let event = self.events[*index].at(time);
            let layout = EventLayout::new(
                &event,
                (self.play_res_x, self.play_res_y),
                scale,
                time,
                measure,
            );
            let laid_out = ShownEvent { event, layout };
            if !self.animated[*index] {
                self.layouts.insert(*index, laid_out.clone());
            }
            shown.push(laid_out);
        }
        self.avoid_collisions(&active, &mut shown, scale.y);
        shown
    }

    /// Moves events placed by their margins out of each other's way,
    /// layer by layer (not those libass leaves where they are:
    /// `StyledEvent::collides`).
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
                if !matches!(event.placement, Placement::Margins) || !event.collides {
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

    /// `Fixed`, counting the texts measured.
    #[derive(Default)]
    struct Counting {
        widths: usize,
    }

    impl TextMeasure for Counting {
        fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64 {
            self.widths += 1;
            Fixed.width(style, scale, text)
        }

        fn ascent_ratio(&mut self, style: &RunStyle) -> f64 {
            Fixed.ascent_ratio(style)
        }
    }

    /// A script of `lines` at the start, showing for five seconds.
    fn script_of(lines: &[&str]) -> AssScript {
        let mut text = "[Script Info]\nPlayResX: 200\nPlayResY: 100\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, Alignment, MarginL, MarginR, MarginV\nStyle: Default,Sans,10,2,20,20,10\n\n[Events]\nFormat: Layer, Start, End, Style, Text\n".to_owned();
        for line in lines {
            text.push_str(&format!(
                "Dialogue: 0,0:00:00.00,0:00:05.00,Default,{line}\n"
            ));
        }
        AssScript::parse(&text)
    }

    #[test]
    fn still_events_are_laid_out_once_while_others_move() {
        let moving = r"{\move(0,0,100,50)}moving";
        let script = script_of(&["still words", moving]);
        let mut track = AssTrack::new(&script);
        let scale = track.scale(400.0, 200.0, 0.0);
        // What laying out the moving event alone measures.
        let per_frame = {
            let mut alone = Counting::default();
            AssTrack::new(&script_of(&[moving])).shown(1.0, &scale, &mut alone);
            alone.widths
        };
        let mut measure = Counting::default();
        track.shown(1.0, &scale, &mut measure);
        let first = measure.widths;
        assert!(first > per_frame, "both laid out at first");
        let mut later = Vec::new();
        for frame in 1..=10 {
            later = track.shown(1.0 + f64::from(frame) / 60.0, &scale, &mut measure);
        }
        assert_eq!(
            measure.widths - first,
            10 * per_frame,
            "only the moving event is measured again"
        );
        // The kept layout is the one laying out afresh gives.
        let fresh = AssTrack::new(&script).shown(1.0 + 10.0 / 60.0, &scale, &mut Fixed);
        assert_eq!(later[0].layout.lines[0].top, fresh[0].layout.lines[0].top);
        assert_eq!(later[0].layout.anchor, fresh[0].layout.anchor);
        // A new size lays everything out again.
        let bigger = track.scale(800.0, 400.0, 0.0);
        let before = measure.widths;
        track.shown(2.0, &bigger, &mut measure);
        assert_eq!(measure.widths - before, first, "laid out at the new size");
    }

    #[test]
    fn transformed_and_rotated_events_stay_where_the_script_puts_them() {
        let script = script_of(&["first", r"{\t(\bord4)}second", r"{\org(0,0)}third"]);
        let mut track = AssTrack::new(&script);
        let scale = track.scale(200.0, 100.0, 0.0);
        let shown = track.shown(1.0, &scale, &mut Fixed);
        let tops: Vec<f64> = shown
            .iter()
            .map(|event| event.layout.lines[0].top)
            .collect();
        assert!(
            tops.iter().all(|top| (top - tops[0]).abs() < 1e-9),
            "libass moves none of them: {tops:?}"
        );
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
        let laid_out = AssTrack::new(&AssScript::parse(
            "[Script Info]\nPlayResX: 200\nPlayResY: 100\nLayoutResX: 800\nLayoutResY: 400\n\
             ScaledBorderAndShadow: no\n",
        ));
        let scale = laid_out.scale(400.0, 200.0, 1000.0);
        assert!(
            (scale.border - 0.5).abs() < 1e-9,
            "LayoutRes before the video, as in libass: {scale:?}"
        );
        let half = AssTrack::new(&AssScript::parse(
            "[Script Info]\nPlayResX: 200\nPlayResY: 100\nLayoutResY: 400\n\
             ScaledBorderAndShadow: no\n",
        ));
        assert!(
            (half.scale(400.0, 200.0, 1000.0).border - 0.2).abs() < 1e-9,
            "a LayoutRes needs both sizes"
        );
    }

    #[test]
    fn blur_scales_with_the_video_either_way() {
        let scaled = AssTrack::new(&AssScript::parse(
            "[Script Info]\nPlayResX: 384\nPlayResY: 288\nScaledBorderAndShadow: yes\n",
        ));
        let scale = scaled.scale(1920.0, 1080.0, 1080.0);
        assert!(
            (scale.border - 3.75).abs() < 1e-9,
            "borders by the play resolution: {scale:?}"
        );
        assert!(
            (scale.blur - 1.0).abs() < 1e-9,
            "blur by the video (libass's blur_scale): {scale:?}"
        );
        let overlay = scaled.scale(960.0, 540.0, 1080.0);
        assert!(
            (overlay.blur - 0.5).abs() < 1e-9,
            "a picture shown at half the video's size: {overlay:?}"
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
