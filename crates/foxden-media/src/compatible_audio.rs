//! ADR 0019 layer 1, the compatible audio track: when neither the client
//! nor the user chose a track and the faithful decision would not play a
//! video directly because of its audio, another track in the same
//! language that plays directly becomes the default (an AC-3 track next
//! to a TrueHD one, say). A bolder decision: the safe retry (P10.6c)
//! takes it back on a device that fails.

use crate::MediaOptions;
use crate::PlayMethod;
use crate::StreamBuilder;
use crate::media_source::MediaSource;
use crate::stream_builder::DecisionError;
use crate::transcode_reasons::TranscodeReasons;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

/// The layer's name in decision records.
pub const LAYER: &str = "CompatibleAudioTrack";

/// The track to play instead, and what the switch depends on for the
/// safe retry: `container:default codec>track codec` (lowercase).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BetterTrack {
    pub index: i32,
    pub characteristic: String,
}

/// The track to play instead of the faithful default, if any.
///
/// # Errors
/// A decision fails (a profile condition that cannot be evaluated).
pub fn better_track(
    builder: &StreamBuilder<'_>,
    options: &MediaOptions,
) -> Result<Option<BetterTrack>, DecisionError> {
    let [source] = options.media_sources.as_slice() else {
        return Ok(None);
    };
    let chosen = options.audio_stream_index.is_some_and(|index| index >= 0);
    if chosen || source.default_audio_index_source.user {
        return Ok(None);
    }
    let Some(faithful) = builder.optimal_video_stream(options)? else {
        return Ok(None);
    };
    // A direct play has no reasons; a video reason rules any track out.
    let held_back_by_audio = faithful
        .transcode_reasons
        .intersects(TranscodeReasons::AUDIO)
        && faithful
            .transcode_reasons
            .difference(TranscodeReasons::AUDIO)
            .is_empty();
    let Some(default) = faithful
        .audio_stream_index
        .and_then(|index| source.stream(MediaStreamType::Audio, index))
        .filter(|_| held_back_by_audio)
    else {
        return Ok(None);
    };
    for track in same_language_tracks(source, default) {
        let mut trial = options.clone();
        trial.media_source_id = Some(source.id.clone());
        trial.audio_stream_index = Some(track.index);
        // External tracks never play directly (`AudioIsExternal`).
        let decision = builder.optimal_video_stream(&trial)?;
        if decision.is_some_and(|info| info.play_method == PlayMethod::DirectPlay) {
            let codec = |stream: &MediaStream| {
                stream
                    .codec
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            };
            let container = source
                .container
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            return Ok(Some(BetterTrack {
                index: track.index,
                characteristic: format!("{container}:{}>{}", codec(default), codec(track)),
            }));
        }
    }
    Ok(None)
}

/// The other audio tracks in `default`'s language (both unknown counts
/// as the same), in file order.
fn same_language_tracks<'s>(
    source: &'s MediaSource,
    default: &MediaStream,
) -> impl Iterator<Item = &'s MediaStream> {
    let language = default.language.clone();
    let index = default.index;
    source.streams.iter().filter(move |stream| {
        stream.kind == MediaStreamType::Audio
            && stream.index != index
            && match (&stream.language, &language) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (None, None) => true,
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use crate::MediaOptions;
    use crate::StreamBuilder;
    use crate::assumed_encoders::AssumedEncoders;
    use crate::device_profile::DeviceProfile;
    use crate::device_profile::DirectPlayProfile;
    use crate::device_profile::ProfileType;
    use crate::media_source::AudioIndexSource;
    use crate::media_source::MediaSource;
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    fn track(index: i32, codec: &str, language: &str, is_default: bool) -> MediaStream {
        let mut stream = MediaStream::new(index, MediaStreamType::Audio);
        stream.codec = Some(codec.to_owned());
        stream.language = Some(language.to_owned());
        stream.flags.is_default = is_default;
        stream
    }

    /// A Matroska remux: h264, TrueHD (default) and AC-3 in English, AC-3
    /// in French; the user plays default tracks.
    fn options() -> MediaOptions {
        let mut source = MediaSource::new("a".to_owned());
        source.container = Some("mkv".to_owned());
        source.bitrate = Some(5_000_000);
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = Some("h264".to_owned());
        source.streams = vec![
            video,
            track(1, "truehd", "eng", true),
            track(2, "ac3", "eng", false),
            track(3, "ac3", "fre", false),
        ];
        source.default_audio_stream_index = Some(1);
        source.default_audio_index_source = AudioIndexSource {
            default: true,
            ..AudioIndexSource::default()
        };
        let profile = DeviceProfile {
            direct_play_profiles: vec![DirectPlayProfile {
                container: "mkv".to_owned(),
                audio_codec: Some("ac3,aac".to_owned()),
                video_codec: Some("h264".to_owned()),
                kind: ProfileType::Video,
            }],
            ..DeviceProfile::default()
        };
        let mut options = MediaOptions::new(profile);
        options.item_id = Some(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        options.media_sources = vec![source];
        options
    }

    fn better(options: &MediaOptions) -> Option<i32> {
        let found =
            super::better_track(&StreamBuilder::new(&AssumedEncoders), options).expect("decides");
        found.map(|track| track.index)
    }

    #[test]
    fn same_language_track_that_plays() {
        let found = super::better_track(&StreamBuilder::new(&AssumedEncoders), &options())
            .expect("decides");
        let found = found.expect("a track");
        assert_eq!(
            (found.index, found.characteristic.as_str()),
            (2, "mkv:truehd>ac3")
        );
    }

    #[test]
    fn no_better_track() {
        let mut french = options();
        french.media_sources[0].streams[2].language = Some("ger".to_owned());
        assert_eq!(better(&french), None, "only another language plays");
        let mut chosen = options();
        chosen.media_source_id = Some("a".to_owned());
        chosen.audio_stream_index = Some(1);
        assert_eq!(better(&chosen), None, "the client chose");
        let mut remembered = options();
        remembered.media_sources[0].default_audio_index_source.user = true;
        assert_eq!(better(&remembered), None, "the user chose");
        let mut plays = options();
        plays.media_sources[0].streams[1].codec = Some("aac".to_owned());
        assert_eq!(better(&plays), None, "the default plays already");
        let mut video = options();
        video.media_sources[0].streams[0].codec = Some("hevc".to_owned());
        assert_eq!(better(&video), None, "the video holds it back too");
        let mut refused = options();
        refused.enable_direct_play = false;
        assert_eq!(better(&refused), None, "no direct play at all");
        let mut external = options();
        external.media_sources[0].streams[2].is_external = true;
        assert_eq!(better(&external), None, "not an external track");
        let mut unknown = options();
        for stream in &mut unknown.media_sources[0].streams {
            stream.language = None;
        }
        assert_eq!(better(&unknown), Some(2), "both unknown: the same");
        unknown.media_sources[0].streams[2].language = Some("eng".to_owned());
        assert_eq!(better(&unknown), Some(3), "a known language is another");
    }
}
