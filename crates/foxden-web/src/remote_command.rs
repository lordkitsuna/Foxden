//! What another client asks of this browser's players (P23.7a): the
//! server's `Playstate` and `GeneralCommand` messages as a
//! `RemoteCommand`, and its `Play` message as a `RemotePlay`.
//! `navigation.js` receives them (the page's WebSocket, or the SyncPlay
//! bar's) and passes a player command on to the playing video, else to
//! the music player (`foxden-remote-video`, `foxden-remote-music`, the
//! message's text as the event's detail); a `Play` of audio waits in
//! session storage for the music player (`foxden-remote-play`), which may
//! first have to come with a page.

use leptos::serde_json;
use leptos::serde_json::Value;
use web_sys::CustomEvent;
use web_sys::Event;
use web_sys::wasm_bindgen::JsCast;

use crate::music_queue::Repeat;

/// The session storage key of a `Play` for the music player.
pub const PENDING_PLAY: &str = "foxden-remote-play";

const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// A player command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RemoteCommand {
    Pause,
    Unpause,
    PlayPause,
    Stop,
    NextTrack,
    PreviousTrack,
    /// To a position, in seconds.
    Seek(f64),
    Rewind,
    FastForward,
    /// A volume from 0 to 1.
    SetVolume(f64),
    VolumeUp,
    VolumeDown,
    Mute,
    Unmute,
    ToggleMute,
    /// A stream index of the media source.
    SetAudioStream(i32),
    /// A stream index, `-1` for none.
    SetSubtitleStream(i32),
    SetRepeat(Repeat),
    SetShuffle(bool),
}

/// How much `VolumeUp` and `VolumeDown` change the volume (jellyfin-web's
/// two percent).
pub const VOLUME_STEP: f64 = 0.02;

impl RemoteCommand {
    /// The command in a `foxden-remote-*` event.
    pub fn from_event(event: &Event) -> Option<Self> {
        let text = event.dyn_ref::<CustomEvent>()?.detail().as_string()?;
        Self::parse(&text)
    }

    /// The command in a `Playstate` or `GeneralCommand` message's text;
    /// `None` for any other message or a command no player here follows.
    pub fn parse(text: &str) -> Option<Self> {
        let message: Value = serde_json::from_str(text).ok()?;
        let data = &message["Data"];
        match message["MessageType"].as_str()? {
            "Playstate" => Self::playstate(data),
            "GeneralCommand" => Self::general(data),
            _ => None,
        }
    }

    fn playstate(data: &Value) -> Option<Self> {
        Some(match data["Command"].as_str()? {
            "Pause" => Self::Pause,
            "Unpause" => Self::Unpause,
            "PlayPause" => Self::PlayPause,
            "Stop" => Self::Stop,
            "NextTrack" => Self::NextTrack,
            "PreviousTrack" => Self::PreviousTrack,
            "Rewind" => Self::Rewind,
            "FastForward" => Self::FastForward,
            "Seek" => Self::Seek(ticks_in_seconds(&data["SeekPositionTicks"])?),
            _ => return None,
        })
    }

    fn general(data: &Value) -> Option<Self> {
        let argument = |name: &str| data["Arguments"][name].as_str();
        let number = |name: &str| argument(name)?.trim().parse::<f64>().ok();
        let index = |name: &str| argument(name)?.trim().parse::<i32>().ok();
        Some(match data["Name"].as_str()? {
            "SetVolume" => Self::SetVolume((number("Volume")? / 100.0).clamp(0.0, 1.0)),
            "VolumeUp" => Self::VolumeUp,
            "VolumeDown" => Self::VolumeDown,
            "Mute" => Self::Mute,
            "Unmute" => Self::Unmute,
            "ToggleMute" => Self::ToggleMute,
            "SetAudioStreamIndex" => Self::SetAudioStream(index("Index")?),
            "SetSubtitleStreamIndex" => Self::SetSubtitleStream(index("Index")?),
            "SetRepeatMode" => Self::SetRepeat(match argument("RepeatMode")? {
                "RepeatAll" => Repeat::All,
                "RepeatOne" => Repeat::One,
                _ => Repeat::Off,
            }),
            "SetShuffleQueue" => Self::SetShuffle(argument("ShuffleMode")? == "Shuffle"),
            _ => return None,
        })
    }
}

/// Where a `Play` puts its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayMode {
    /// Instead of what plays.
    Now,
    /// After the current item.
    Next,
    /// At the end of the queue.
    Last,
}

/// A `Play` message's request (the server has expanded folders, mixes
/// and shuffles into item ids already).
#[derive(Debug, Clone, PartialEq)]
pub struct RemotePlay {
    pub item_ids: Vec<String>,
    /// The item to start with.
    pub start_index: usize,
    /// Where in it, in seconds.
    pub start_seconds: f64,
    pub mode: PlayMode,
}

impl RemotePlay {
    /// The request in a `Play` message's text (or its `Data` alone).
    pub fn parse(text: &str) -> Option<Self> {
        let message: Value = serde_json::from_str(text).ok()?;
        let data = if message["MessageType"].is_string() {
            &message["Data"]
        } else {
            &message
        };
        let mut item_ids = Vec::new();
        for id in data["ItemIds"].as_array()? {
            item_ids.push(id.as_str()?.replace('-', "").to_lowercase());
        }
        if item_ids.is_empty() {
            return None;
        }
        let mode = match data["PlayCommand"].as_str()? {
            "PlayNext" => PlayMode::Next,
            "PlayLast" => PlayMode::Last,
            _ => PlayMode::Now,
        };
        let start_index = data["StartIndex"]
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < item_ids.len())
            .unwrap_or(0);
        Some(Self {
            item_ids,
            start_index,
            start_seconds: ticks_in_seconds(&data["StartPositionTicks"]).unwrap_or(0.0),
            mode,
        })
    }
}

/// A tick count in seconds.
fn ticks_in_seconds(ticks: &Value) -> Option<f64> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "positions are far below 2^52 ticks"
    )]
    let seconds = ticks.as_i64()? as f64 / TICKS_PER_SECOND;
    Some(seconds.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playstate_commands() {
        let seek = r#"{"MessageType":"Playstate","MessageId":"x","Data":{"Command":"Seek","SeekPositionTicks":125000000,"ControllingUserId":""}}"#;
        assert_eq!(RemoteCommand::parse(seek), Some(RemoteCommand::Seek(12.5)));
        let pause = r#"{"MessageType":"Playstate","Data":{"Command":"Pause"}}"#;
        assert_eq!(RemoteCommand::parse(pause), Some(RemoteCommand::Pause));
        let seek_nowhere = r#"{"MessageType":"Playstate","Data":{"Command":"Seek"}}"#;
        assert_eq!(RemoteCommand::parse(seek_nowhere), None);
    }

    #[test]
    fn general_commands_read_their_arguments() {
        let volume = r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetVolume","Arguments":{"Volume":"40"}}}"#;
        assert_eq!(
            RemoteCommand::parse(volume),
            Some(RemoteCommand::SetVolume(0.4))
        );
        let subtitle = r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetSubtitleStreamIndex","Arguments":{"Index":"-1"}}}"#;
        assert_eq!(
            RemoteCommand::parse(subtitle),
            Some(RemoteCommand::SetSubtitleStream(-1))
        );
        let repeat = r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetRepeatMode","Arguments":{"RepeatMode":"RepeatOne"}}}"#;
        assert_eq!(
            RemoteCommand::parse(repeat),
            Some(RemoteCommand::SetRepeat(Repeat::One))
        );
        let shuffle = r#"{"MessageType":"GeneralCommand","Data":{"Name":"SetShuffleQueue","Arguments":{"ShuffleMode":"Sorted"}}}"#;
        assert_eq!(
            RemoteCommand::parse(shuffle),
            Some(RemoteCommand::SetShuffle(false))
        );
        let navigation =
            r#"{"MessageType":"GeneralCommand","Data":{"Name":"GoHome","Arguments":{}}}"#;
        assert_eq!(RemoteCommand::parse(navigation), None, "navigation.js's");
    }

    #[test]
    fn play_requests() {
        let play = r#"{"MessageType":"Play","Data":{"ItemIds":["6FBFBC8D-AE67-9CCD-1062-BF03C9D6896C","b"],"StartPositionTicks":600000000,"PlayCommand":"PlayNow","StartIndex":1}}"#;
        assert_eq!(
            RemotePlay::parse(play),
            Some(RemotePlay {
                item_ids: vec![
                    "6fbfbc8dae679ccd1062bf03c9d6896c".to_owned(),
                    "b".to_owned()
                ],
                start_index: 1,
                start_seconds: 60.0,
                mode: PlayMode::Now,
            })
        );
        let last = r#"{"ItemIds":["a"],"PlayCommand":"PlayLast","StartIndex":5}"#;
        let last = RemotePlay::parse(last).expect("the Data alone");
        assert_eq!((last.mode, last.start_index), (PlayMode::Last, 0));
        assert_eq!(
            RemotePlay::parse(r#"{"ItemIds":[],"PlayCommand":"PlayNow"}"#),
            None
        );
    }
}
