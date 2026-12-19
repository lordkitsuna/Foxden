//! `ProfileLimits`: the playback settings jellyfin-web 10.11.11 folds into
//! its device profile, kept in the browser under its keys: the most audio
//! channels the user allows (`{user id}-allowedAudioChannels`, "-1":
//! "Auto"), the widest video the server may transcode to (`maxVideoWidth`,
//! 0: "Auto", -1: the screen's width) and whether that width also limits
//! what plays directly (`limitSupportedVideoResolution`), and the codecs
//! the user would rather have transcodes made in
//! (`preferredTranscodeVideoCodec`, `preferredTranscodeVideoAudioCodec`,
//! empty: "Auto").

/// The keys (`allowedAudioChannels` after the user's id and a dash).
pub const AUDIO_CHANNELS_KEY: &str = "allowedAudioChannels";
pub const MAX_WIDTH_KEY: &str = "maxVideoWidth";
pub const LIMIT_DIRECT_KEY: &str = "limitSupportedVideoResolution";
pub const VIDEO_CODEC_KEY: &str = "preferredTranscodeVideoCodec";
pub const AUDIO_CODEC_KEY: &str = "preferredTranscodeVideoAudioCodec";

/// The video codecs a transcode may be preferred in, with their names
/// (jellyfin-web's).
pub const VIDEO_CODEC_CHOICES: [(&str, &str); 3] =
    [("h264", "H264"), ("hevc", "HEVC"), ("av1", "AV1")];

/// The audio codecs a video transcode's audio may be preferred in, with
/// their names (jellyfin-web's).
pub const AUDIO_CODEC_CHOICES: [(&str, &str); 6] = [
    ("aac", "AAC"),
    ("ac3", "AC3"),
    ("alac", "ALAC"),
    ("dts", "DTS"),
    ("flac", "FLAC"),
    ("opus", "Opus"),
];

/// The channel counts offered (jellyfin-web's mono, stereo, 5.1, 7.1).
#[cfg(feature = "ssr")]
pub const CHANNEL_CHOICES: [u32; 4] = [1, 2, 6, 8];

/// The widths offered, with their names (jellyfin-web's).
#[cfg(feature = "ssr")]
pub const WIDTH_CHOICES: [(u32, &str); 6] = [
    (640, "360p"),
    (852, "480p"),
    (1280, "720p"),
    (1920, "1080p"),
    (3840, "4K"),
    (7680, "8K"),
];

/// The stored `maxVideoWidth` meaning "the screen's width".
pub const SCREEN_WIDTH: &str = "-1";

/// The limits the device profile carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProfileLimits {
    /// The most audio channels allowed; `None` for "Auto".
    pub audio_channels: Option<u32>,
    /// The widest video transcodes may make; `None` for "Auto".
    pub max_width: Option<u32>,
    /// Whether `max_width` also limits direct play.
    pub limit_direct_play: bool,
    /// The video codec put first in the video transcode's list, when
    /// the list has it.
    pub preferred_video_codec: Option<&'static str>,
    /// The audio codec put first in the video transcode's audio list,
    /// when the list has it.
    pub preferred_audio_codec: Option<&'static str>,
}

impl ProfileLimits {
    /// The limits kept under `stored` (the user's channel key already
    /// resolved); `screen_width` answers the "screen resolution" choice.
    pub fn from_stored(
        stored: impl Fn(&str) -> Option<String>,
        screen_width: impl Fn() -> Option<u32>,
    ) -> Self {
        let audio_channels = stored(AUDIO_CHANNELS_KEY)
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|channels| *channels > 0);
        let max_width = match stored(MAX_WIDTH_KEY).as_deref().map(str::trim) {
            Some(SCREEN_WIDTH) => screen_width(),
            Some(value) => value.parse::<u32>().ok().filter(|width| *width > 0),
            None => None,
        };
        let choice = |key: &str, choices: &[(&'static str, &str)]| {
            let stored = stored(key)?;
            choices
                .iter()
                .map(|(codec, _)| *codec)
                .find(|codec| *codec == stored.trim())
        };
        Self {
            audio_channels,
            max_width,
            limit_direct_play: stored(LIMIT_DIRECT_KEY).as_deref() == Some("true"),
            preferred_video_codec: choice(VIDEO_CODEC_KEY, &VIDEO_CODEC_CHOICES),
            preferred_audio_codec: choice(AUDIO_CODEC_KEY, &AUDIO_CODEC_CHOICES),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_settings_become_limits() {
        let limits = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            ProfileLimits::from_stored(
                |key| {
                    pairs
                        .iter()
                        .find(|(stored, _)| stored == key)
                        .map(|(_, value)| value.clone())
                },
                || Some(2560),
            )
        };
        assert_eq!(limits(&[]), ProfileLimits::default());
        assert_eq!(
            limits(&[
                (AUDIO_CHANNELS_KEY, "6"),
                (MAX_WIDTH_KEY, "1280"),
                (LIMIT_DIRECT_KEY, "true"),
                (VIDEO_CODEC_KEY, "hevc"),
                (AUDIO_CODEC_KEY, "opus"),
            ]),
            ProfileLimits {
                audio_channels: Some(6),
                max_width: Some(1280),
                limit_direct_play: true,
                preferred_video_codec: Some("hevc"),
                preferred_audio_codec: Some("opus"),
            }
        );
        assert_eq!(
            limits(&[(VIDEO_CODEC_KEY, ""), (AUDIO_CODEC_KEY, "mp2")]),
            ProfileLimits::default(),
            "Auto, and a codec not offered"
        );
        assert_eq!(
            limits(&[(AUDIO_CHANNELS_KEY, "-1"), (MAX_WIDTH_KEY, SCREEN_WIDTH)]),
            ProfileLimits {
                max_width: Some(2560),
                ..ProfileLimits::default()
            }
        );
    }
}
