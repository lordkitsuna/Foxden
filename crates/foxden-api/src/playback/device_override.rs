//! `DeviceOverride` (ADR 0019 item 8): what an administrator set for one
//! device over the profile it sends. Extra direct play entries and a
//! streaming bitrate relax it (bolder, so the safe retry can take them
//! back for media like the one that failed); a channel limit and turned
//! off layers tighten it.

use foxden_core::MediaStreamType;
use foxden_media::MediaOptions;
use foxden_media::MediaSource;
use foxden_media::device_profile::DirectPlayProfile;
use foxden_media::device_profile::ProfileType;
use foxden_media::stereo_downmix;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::AppState;

/// The layer's name in decision records.
pub const LAYER: &str = "DeviceOverride";

/// One extra direct play entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct DirectPlayEntry {
    pub container: String,
    /// `Video` (the default) or `Audio`.
    #[serde(rename = "Type", default = "video")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
}

fn video() -> String {
    "Video".to_owned()
}

/// A device's settings over its profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase", default)]
pub struct DeviceOverride {
    /// The device, in requests and lists (not stored in the settings).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// Played directly besides what the profile lists.
    pub direct_play: Vec<DirectPlayEntry>,
    /// Replaces the requested and profile limit (the remote limit still
    /// applies).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_streaming_bitrate: Option<i32>,
    /// At most this many audio channels, as the stereo downmix limits two.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_channels: Option<i32>,
    /// Our layers turned off for this device (`CompatibleAudioTrack`,
    /// `VideoCopy`, `PeakBitrate`, `KnownClient`).
    pub disabled_layers: Vec<String>,
}

impl DeviceOverride {
    /// The settings for `device_id`; none when the switch is off, the
    /// device is unknown or nothing is set.
    ///
    /// # Errors
    /// The query fails.
    pub async fn for_device(
        state: &AppState,
        device_id: Option<&str>,
    ) -> Result<Option<Self>, ApiError> {
        let Some(device_id) = device_id.filter(|_| state.config.extensions().device_overrides)
        else {
            return Ok(None);
        };
        let Some(stored) = state.database.device_overrides().get(device_id).await? else {
            return Ok(None);
        };
        match serde_json::from_value::<Self>(stored.settings) {
            Ok(settings) => Ok(Some(settings)),
            Err(error) => {
                tracing::warn!(device_id, %error, "ignoring unreadable device settings");
                Ok(None)
            }
        }
    }

    /// Whether `layer` is turned off for the device.
    #[must_use]
    pub fn disables(&self, layer: &str) -> bool {
        self.disabled_layers
            .iter()
            .any(|disabled| disabled.eq_ignore_ascii_case(layer))
    }

    /// Whether the settings may let more play directly than the profile.
    #[must_use]
    pub fn relaxes(&self) -> bool {
        !self.direct_play.is_empty() || self.max_streaming_bitrate.is_some()
    }

    /// The settings' problems: an entry of another type, or a limit that
    /// is not positive.
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for entry in &self.direct_play {
            if !matches!(entry.kind.as_str(), "Video" | "Audio") {
                problems.push(format!(
                    "DirectPlay Type must be Video or Audio, not {}.",
                    entry.kind
                ));
            }
            if entry.container.trim().is_empty() {
                problems.push("DirectPlay Container is required.".to_owned());
            }
        }
        if self
            .max_streaming_bitrate
            .is_some_and(|bitrate| bitrate <= 0)
        {
            problems.push("MaxStreamingBitrate must be positive.".to_owned());
        }
        if self
            .max_audio_channels
            .is_some_and(|channels| channels <= 0)
        {
            problems.push("MaxAudioChannels must be positive.".to_owned());
        }
        problems
    }

    /// Adds the extra direct play entries to `options`' profile.
    pub fn add_direct_play(&self, options: &mut MediaOptions) {
        for entry in &self.direct_play {
            let kind = if entry.kind == "Audio" {
                ProfileType::Audio
            } else {
                ProfileType::Video
            };
            options
                .profile
                .direct_play_profiles
                .push(DirectPlayProfile {
                    container: entry.container.clone(),
                    audio_codec: entry.audio_codec.clone(),
                    video_codec: entry.video_codec.clone(),
                    kind,
                });
        }
    }

    /// Applies the tightening settings: the channel limit and the layers
    /// turned off that live in the options.
    pub fn tighten(&self, options: &mut MediaOptions) {
        if let Some(channels) = self.max_audio_channels {
            stereo_downmix::cap_channels(options, channels);
        }
        if self.disables(crate::playback::playback_info::PEAK_BITRATE_LAYER) {
            options.use_peak_bitrate = false;
        }
    }
}

/// What a relaxation acted on, for the safe retry:
/// `container:video codec:audio codec` (the default tracks, lowercase).
#[must_use]
pub fn characteristic(source: &MediaSource) -> String {
    let codec = |kind: MediaStreamType| {
        let stream = match kind {
            MediaStreamType::Audio => {
                source.default_audio_stream(source.default_audio_stream_index)
            }
            _ => source.video_stream(),
        };
        stream
            .and_then(|stream| stream.codec.as_deref())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let container = source
        .container
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    format!(
        "{container}:{}:{}",
        codec(MediaStreamType::Video),
        codec(MediaStreamType::Audio)
    )
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;
    use foxden_media::MediaOptions;
    use foxden_media::MediaSource;
    use foxden_media::device_profile::DeviceProfile;
    use foxden_media::device_profile::ProfileType;

    use super::DeviceOverride;

    fn settings(json: &str) -> DeviceOverride {
        serde_json::from_str(json).expect("settings")
    }

    #[test]
    fn reading_and_checking() {
        let full = settings(
            r#"{"DirectPlay": [{"Container": "mkv", "VideoCodec": "hevc"}, {"Container": "flac", "Type": "Audio"}],
                "MaxStreamingBitrate": 20000000, "MaxAudioChannels": 2, "DisabledLayers": ["videocopy"]}"#,
        );
        assert!(full.problems().is_empty());
        assert!(full.relaxes());
        assert!(full.disables("VideoCopy"), "any case");
        assert!(!full.disables("PeakBitrate"));
        let mut options = MediaOptions::new(DeviceProfile::default());
        full.add_direct_play(&mut options);
        let kinds: Vec<ProfileType> = options
            .profile
            .direct_play_profiles
            .iter()
            .map(|profile| profile.kind)
            .collect();
        assert_eq!(kinds, [ProfileType::Video, ProfileType::Audio]);
        full.tighten(&mut options);
        assert_eq!(options.max_audio_channels, Some(2));
        let tightening = settings(r#"{"MaxAudioChannels": 6, "DisabledLayers": ["PeakBitrate"]}"#);
        assert!(!tightening.relaxes());
        let mut options = MediaOptions::new(DeviceProfile::default());
        options.use_peak_bitrate = true;
        tightening.tighten(&mut options);
        assert!(!options.use_peak_bitrate);
        let wrong = settings(
            r#"{"DirectPlay": [{"Container": " ", "Type": "Photo"}], "MaxStreamingBitrate": 0, "MaxAudioChannels": -1}"#,
        );
        assert_eq!(wrong.problems().len(), 4);
        let empty = DeviceOverride::default();
        assert_eq!(
            serde_json::to_string(&empty).expect("JSON"),
            r#"{"DirectPlay":[],"DisabledLayers":[]}"#
        );
    }

    #[test]
    fn characteristics() {
        let mut source = MediaSource::new("a".to_owned());
        source.container = Some("MKV".to_owned());
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = Some("HEVC".to_owned());
        let mut audio = MediaStream::new(1, MediaStreamType::Audio);
        audio.codec = Some("truehd".to_owned());
        source.streams = vec![video, audio];
        assert_eq!(super::characteristic(&source), "mkv:hevc:truehd");
        assert_eq!(
            super::characteristic(&MediaSource::new("b".to_owned())),
            "::"
        );
    }
}
