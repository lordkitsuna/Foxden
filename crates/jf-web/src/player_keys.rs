//! `KeyAction`: what a key does in the video player, as jellyfin-web
//! 10.11.11's video OSD maps them (`controllers/playback/video`), with a
//! few of ours (frame steps, track cycling), and the small calculations
//! behind them (ADR 0034's P15.11c note).

/// Seconds the rewind key and button go back (jellyfin-web's
/// `skipBackLength` default).
pub const BACK_SECONDS: f64 = 10.0;

/// Seconds the fast-forward key and button go ahead (`skipForwardLength`).
pub const FORWARD_SECONDS: f64 = 30.0;

/// jellyfin-web's playback rates.
pub const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// The volume step of the arrow keys (jellyfin-web: 2 of 100).
pub const VOLUME_STEP: f64 = 0.02;

/// One frame at 24 frames per second (the frame rate is not known here).
pub const FRAME_SECONDS: f64 = 1.0 / 24.0;

/// What a key asks of the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    TogglePlay,
    Rewind,
    FastForward,
    VolumeUp,
    VolumeDown,
    Fullscreen,
    Mute,
    NextEpisode,
    /// Tenths of the duration (`0`-`9`, `Home`), or the end (10).
    SeekTenths(u8),
    Faster,
    Slower,
    NextChapter,
    PreviousChapter,
    SubtitlesEarlier,
    SubtitlesLater,
    FrameBack,
    FrameForward,
    NextSubtitleTrack,
    NextAudioTrack,
    Close,
}

/// The action of `key` (the event's `key`) with Shift held or not; keys
/// with Ctrl, Alt or Meta are the browser's.
pub fn action(key: &str, shift: bool) -> Option<KeyAction> {
    let plain = |action: KeyAction| (!shift).then_some(action);
    match key {
        " " => Some(KeyAction::TogglePlay),
        "k" | "K" => plain(KeyAction::TogglePlay),
        "ArrowLeft" | "j" | "J" => plain(KeyAction::Rewind),
        "ArrowRight" | "l" | "L" => plain(KeyAction::FastForward),
        "ArrowUp" => plain(KeyAction::VolumeUp),
        "ArrowDown" => plain(KeyAction::VolumeDown),
        "f" | "F" => plain(KeyAction::Fullscreen),
        "m" | "M" => plain(KeyAction::Mute),
        "N" if shift => Some(KeyAction::NextEpisode),
        "Home" => plain(KeyAction::SeekTenths(0)),
        "End" => plain(KeyAction::SeekTenths(10)),
        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
            key.parse::<u8>().ok().map(KeyAction::SeekTenths)
        }
        ">" => Some(KeyAction::Faster),
        "<" => Some(KeyAction::Slower),
        "PageUp" => plain(KeyAction::NextChapter),
        "PageDown" => plain(KeyAction::PreviousChapter),
        "g" | "G" => plain(KeyAction::SubtitlesEarlier),
        "h" | "H" => plain(KeyAction::SubtitlesLater),
        "," => Some(KeyAction::FrameBack),
        "." => Some(KeyAction::FrameForward),
        "c" | "C" => plain(KeyAction::NextSubtitleTrack),
        "a" | "A" => plain(KeyAction::NextAudioTrack),
        "Escape" => Some(KeyAction::Close),
        _ => None,
    }
}

/// The next playback rate up (`faster`) or down from `current`.
pub fn step_speed(current: f64, faster: bool) -> f64 {
    let index = SPEEDS
        .iter()
        .position(|speed| (speed - current).abs() < 0.01)
        .unwrap_or(2);
    let index = if faster {
        (index + 1).min(SPEEDS.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    SPEEDS[index]
}

/// Where the next (or previous) chapter starts from `position`: the
/// previous one is the start of the current chapter unless within its
/// first three seconds, as players do; none past the last chapter.
pub fn chapter_target(starts: &[f64], position: f64, next: bool) -> Option<f64> {
    if next {
        return starts.iter().copied().find(|start| *start > position + 0.5);
    }
    let earlier: Vec<f64> = starts
        .iter()
        .copied()
        .filter(|start| *start < position - 3.0)
        .collect();
    Some(earlier.last().copied().unwrap_or(0.0))
}

/// The stream after `current` among `indexes`; with `can_be_none`, the
/// last one is followed by none (subtitles off) and none by the first.
pub fn next_in_cycle(indexes: &[i32], current: Option<i32>, can_be_none: bool) -> Option<i32> {
    let position = current.and_then(|current| indexes.iter().position(|index| *index == current));
    match position {
        Some(position) if position + 1 < indexes.len() => Some(indexes[position + 1]),
        Some(_) if can_be_none => None,
        _ => indexes.first().copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_follow_jellyfin_web() {
        assert_eq!(action(" ", false), Some(KeyAction::TogglePlay));
        assert_eq!(action("k", false), Some(KeyAction::TogglePlay));
        assert_eq!(
            action("K", true),
            None,
            "Shift+K is not a key of the player"
        );
        assert_eq!(action("ArrowLeft", false), Some(KeyAction::Rewind));
        assert_eq!(action("l", false), Some(KeyAction::FastForward));
        assert_eq!(action("N", true), Some(KeyAction::NextEpisode));
        assert_eq!(action("n", false), None);
        assert_eq!(action("7", false), Some(KeyAction::SeekTenths(7)));
        assert_eq!(action("End", false), Some(KeyAction::SeekTenths(10)));
        assert_eq!(action(">", true), Some(KeyAction::Faster));
        assert_eq!(action("PageDown", false), Some(KeyAction::PreviousChapter));
        assert_eq!(action("g", false), Some(KeyAction::SubtitlesEarlier));
        assert_eq!(action("x", false), None);
    }

    #[test]
    fn speeds_step_through_jellyfin_web_rates() {
        assert_eq!(step_speed(1.0, true), 1.25);
        assert_eq!(step_speed(2.0, true), 2.0, "stays at the fastest");
        assert_eq!(step_speed(0.5, false), 0.5, "and the slowest");
        assert_eq!(step_speed(1.75, false), 1.5);
        assert_eq!(step_speed(1.1, true), 1.25, "unknown rates count as normal");
    }

    #[test]
    fn chapters() {
        let starts = [0.0, 60.0, 120.0];
        assert_eq!(chapter_target(&starts, 30.0, true), Some(60.0));
        assert_eq!(chapter_target(&starts, 130.0, true), None, "past the last");
        assert_eq!(
            chapter_target(&starts, 90.0, false),
            Some(60.0),
            "this one's start"
        );
        assert_eq!(
            chapter_target(&starts, 61.0, false),
            Some(0.0),
            "just begun: the one before"
        );
    }

    #[test]
    fn tracks_cycle() {
        let subtitles = [3, 4];
        assert_eq!(next_in_cycle(&subtitles, None, true), Some(3));
        assert_eq!(next_in_cycle(&subtitles, Some(3), true), Some(4));
        assert_eq!(next_in_cycle(&subtitles, Some(4), true), None, "then off");
        let audio = [1, 2];
        assert_eq!(
            next_in_cycle(&audio, Some(2), false),
            Some(1),
            "audio wraps"
        );
        assert_eq!(next_in_cycle(&[], None, true), None);
    }
}
