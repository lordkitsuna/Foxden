//! `KnownClient` (ADR 0073): client apps whose device profile claims what
//! the app cannot play, found by testing the apps. A decision for one is
//! made as if its profile said what the app can do: the codecs it fails
//! with are not played directly, and audio it gets converted is the
//! format it does play.

use crate::MediaOptions;
use crate::device_profile::EncodingContext;
use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::device_profile::TranscodeSeekInfo;
use crate::device_profile::TranscodingProfile;

/// The layer's name in decision records, and in an administrator's
/// per-device settings to turn it off (ADR 0019).
pub const LAYER: &str = "KnownClient";

/// A client app, by the name it sends (`Client=` in its authorization),
/// and what it gets instead of what its profile claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownClient {
    pub name: &'static str,
    /// Audio codecs never played directly, as audio files.
    pub refused_audio_codecs: &'static [&'static str],
    /// What audio files are converted to.
    pub audio_transcode: AudioTranscode,
}

/// A progressive audio conversion: container, codec and bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioTranscode {
    pub container: &'static str,
    pub codec: &'static str,
    /// Bits per second.
    pub bitrate: i32,
}

/// The apps with known limits.
pub const KNOWN_CLIENTS: &[KnownClient] = &[KnownClient {
    // Samsung TVs (jellyfin-tizen): jellyfin-web says FLAC plays on every
    // Tizen, but a Tizen 8 TV stalled at the start of every FLAC file
    // (16 and 24 bit, with and without a cover) while Ogg Opus and AAC
    // played (2026-12-19).
    name: "Jellyfin for Tizen",
    refused_audio_codecs: &["flac"],
    audio_transcode: AudioTranscode {
        container: "ogg",
        codec: "opus",
        bitrate: 192_000,
    },
}];

impl KnownClient {
    /// The known app named `client` (ignoring ASCII case), if any.
    #[must_use]
    pub fn find(client: Option<&str>) -> Option<&'static Self> {
        let client = client?;
        KNOWN_CLIENTS
            .iter()
            .find(|known| known.name.eq_ignore_ascii_case(client))
    }

    /// Makes the decision in `options` this app's: its refused codecs
    /// excluded from every audio direct play entry (an entry left with no
    /// codec is dropped), and audio files that are converted streamed
    /// over HTTP in the app's format and bitrate.
    pub fn apply(&self, options: &mut MediaOptions) {
        let profile = &mut options.profile;
        profile.direct_play_profiles.retain_mut(|entry| {
            if entry.kind != ProfileType::Audio {
                return true;
            }
            let mut codecs = entry.audio_codec.take();
            for refused in self.refused_audio_codecs {
                match without_codec(codecs.as_deref(), refused) {
                    Some(list) => codecs = Some(list),
                    None => return false,
                }
            }
            entry.audio_codec = codecs;
            true
        });
        let streaming = |transcoding: &TranscodingProfile| {
            transcoding.kind == ProfileType::Audio
                && transcoding.context == EncodingContext::Streaming
        };
        // The app's channel limit stays.
        let max_audio_channels = profile
            .transcoding_profiles
            .iter()
            .find(|transcoding| streaming(transcoding))
            .and_then(|transcoding| transcoding.max_audio_channels.clone());
        profile
            .transcoding_profiles
            .retain(|transcoding| !streaming(transcoding));
        let target = self.audio_transcode;
        profile
            .transcoding_profiles
            .push(target.to_profile(max_audio_channels));
        options.audio_transcoding_bitrate = Some(target.bitrate);
    }
}

impl AudioTranscode {
    /// The streaming transcoding profile for audio files, with Jellyfin's
    /// defaults for everything else.
    #[must_use]
    pub fn to_profile(self, max_audio_channels: Option<String>) -> TranscodingProfile {
        TranscodingProfile {
            container: self.container.to_owned(),
            kind: ProfileType::Audio,
            video_codec: String::new(),
            audio_codec: self.codec.to_owned(),
            protocol: StreamProtocol::Http,
            estimate_content_length: false,
            enable_mpegts_m2ts_mode: false,
            transcode_seek_info: TranscodeSeekInfo::Auto,
            copy_timestamps: false,
            context: EncodingContext::Streaming,
            enable_subtitles_in_manifest: false,
            max_audio_channels,
            min_segments: 0,
            segment_length: 0,
            break_on_non_key_frames: false,
            conditions: Vec::new(),
            enable_audio_vbr_encoding: true,
        }
    }
}

/// A profile codec list without `codec`: an exclusion added to an
/// exclusion list (and to an empty list, which allows every codec); the
/// entry removed from a list of allowed codecs, none when that leaves it
/// empty.
fn without_codec(list: Option<&str>, codec: &str) -> Option<String> {
    let list = list.unwrap_or_default();
    if list.is_empty() {
        return Some(format!("-{codec}"));
    }
    if let Some(excluded) = list.strip_prefix('-') {
        let already = excluded
            .split(',')
            .any(|entry| entry.eq_ignore_ascii_case(codec));
        return Some(if already {
            list.to_owned()
        } else {
            format!("{list},{codec}")
        });
    }
    let kept: Vec<&str> = list
        .split(',')
        .filter(|entry| !entry.is_empty() && !entry.eq_ignore_ascii_case(codec))
        .collect();
    (!kept.is_empty()).then(|| kept.join(","))
}

#[cfg(test)]
mod tests {
    use super::AudioTranscode;
    use super::KnownClient;
    use crate::MediaOptions;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::EncodingContext;
    use crate::device_profile::ProfileType;
    use crate::device_profile::StreamProtocol;

    fn direct(container: &str, audio_codec: Option<&str>, kind: ProfileType) -> DirectPlayProfile {
        DirectPlayProfile {
            container: container.to_owned(),
            audio_codec: audio_codec.map(str::to_owned),
            video_codec: None,
            kind,
        }
    }

    #[test]
    fn known_clients_are_found_by_name() {
        assert!(KnownClient::find(Some("Jellyfin for Tizen")).is_some());
        assert!(KnownClient::find(Some("jellyfin for tizen")).is_some());
        assert!(KnownClient::find(Some("Jellyfin Web")).is_none());
        assert!(KnownClient::find(None).is_none());
    }

    #[test]
    fn refused_codecs_leave_the_audio_entries() {
        let tizen = KnownClient::find(Some("Jellyfin for Tizen")).expect("known");
        let mut hls = AudioTranscode {
            container: "ts",
            codec: "aac",
            bitrate: 0,
        }
        .to_profile(Some("6".to_owned()));
        hls.protocol = StreamProtocol::Hls;
        hls.segment_length = 3;
        let mut download = AudioTranscode {
            container: "mp3",
            codec: "mp3",
            bitrate: 0,
        }
        .to_profile(None);
        download.context = EncodingContext::Static;
        let profile = DeviceProfile {
            direct_play_profiles: vec![
                direct("flac", None, ProfileType::Audio),
                direct("mp4", Some("flac"), ProfileType::Audio),
                direct("mka", Some("flac,opus"), ProfileType::Audio),
                direct("webm", Some("-vorbis"), ProfileType::Audio),
                direct("mkv", Some("flac,aac"), ProfileType::Video),
            ],
            transcoding_profiles: vec![hls, download],
            ..DeviceProfile::default()
        };
        let mut options = MediaOptions::new(profile);
        tizen.apply(&mut options);
        let entries: Vec<(&str, Option<&str>)> = options
            .profile
            .direct_play_profiles
            .iter()
            .map(|entry| (entry.container.as_str(), entry.audio_codec.as_deref()))
            .collect();
        assert_eq!(
            entries,
            [
                ("flac", Some("-flac")),
                ("mka", Some("opus")),
                ("webm", Some("-vorbis,flac")),
                ("mkv", Some("flac,aac")),
            ],
            "an entry only for FLAC goes; video entries stay"
        );
        let transcodes: Vec<(&str, &str, StreamProtocol, EncodingContext)> = options
            .profile
            .transcoding_profiles
            .iter()
            .map(|transcoding| {
                (
                    transcoding.container.as_str(),
                    transcoding.audio_codec.as_str(),
                    transcoding.protocol,
                    transcoding.context,
                )
            })
            .collect();
        assert_eq!(
            transcodes,
            [
                ("mp3", "mp3", StreamProtocol::Http, EncodingContext::Static),
                (
                    "ogg",
                    "opus",
                    StreamProtocol::Http,
                    EncodingContext::Streaming
                ),
            ]
        );
        let opus = options.profile.transcoding_profiles.last().expect("opus");
        assert_eq!(
            (opus.max_audio_channels.as_deref(), opus.segment_length),
            (Some("6"), 0),
            "the app's channel limit stays"
        );
        assert_eq!(options.audio_transcoding_bitrate, Some(192_000));
    }
}
