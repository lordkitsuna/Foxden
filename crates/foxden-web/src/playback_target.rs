//! What the player island is given (`PlaybackTarget`), built on the
//! server for an item's page: its chapters, media segments and, for an
//! episode, the next one, so that the browser asks for none of them.

use std::collections::BTreeMap;

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaSegmentType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::DisplayPreferencesDto;
use foxden_model::generated::objects::MediaSegmentDtoQueryResult;
use foxden_model::generated::objects::UserConfiguration;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::asset;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::episode_gap::EpisodeGap;
use crate::item_image;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::player::ChapterMark;
use crate::player::NextEpisode;
use crate::player::PlaybackTarget;
use crate::player::PlayerLabels;
use crate::player::SkipSegment;
use crate::player_stats;
use crate::player_stats::StatsLabels;
use crate::settings_store::SettingsStore;
use crate::spoiler_protection::SpoilerProtection;
use crate::subtitles::SubtitleSize;
use crate::translations::Translations;
use crate::trickplay::TrickplaySheet;

const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// The player's target for `item`, played by `user_id` with `token`.
pub async fn load(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    token: &str,
    user_id: String,
) -> Result<PlaybackTarget, ApiFailure> {
    let text = caller.translations();
    let (segments, next, settings) = futures_util::join!(
        segments(api, caller, item, text),
        episode_after(api, caller, item),
        SettingsStore::load(api, caller),
    );
    let viewer = Viewer {
        user_id,
        segments: segments?,
        next: next?,
        settings: settings?,
        reports: true,
    };
    Ok(assemble(caller, item, token, viewer))
}

/// The same for a guest (P21.5): media segments only (a guest reads no
/// user settings and no other episodes), the default settings, no
/// reports.
pub async fn load_guest(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    token: &str,
) -> Result<PlaybackTarget, ApiFailure> {
    let segments = segments(api, caller, item, caller.translations()).await?;
    let viewer = Viewer {
        user_id: String::new(),
        segments,
        next: None,
        settings: SettingsStore {
            configuration: UserConfiguration::default(),
            preferences: DisplayPreferencesDto::default(),
        },
        reports: false,
    };
    Ok(assemble(caller, item, token, viewer))
}

/// What depends on who watches.
struct Viewer {
    user_id: String,
    segments: Vec<SkipSegment>,
    next: Option<BaseItemDto>,
    settings: SettingsStore,
    reports: bool,
}

fn assemble(caller: &Caller, item: &BaseItemDto, token: &str, viewer: Viewer) -> PlaybackTarget {
    let text = caller.translations();
    let settings = viewer.settings;
    let spoilers = SpoilerProtection::from_prefs(&settings.preferences.custom_prefs);
    let next = viewer.next.map(|episode| NextEpisode {
        href: format!("web/item/{}", episode.id),
        title: item_name::display_name(&episode, ParentInfo::Omit, text),
        image: spoilers
            .image(&episode, item_image::landscape(&episode))
            .map(|image| image.src(480)),
        missing: EpisodeGap::between(item, &episode).map(|gap| gap.warning(text)),
    });
    let mut chapters = Vec::new();
    for chapter in item.chapters.iter().flatten() {
        chapters.push(ChapterMark {
            start_seconds: seconds(chapter.start_position_ticks),
            name: chapter.name.clone().unwrap_or_default(),
        });
    }
    let item_id = item.id.to_string();
    let mut trickplay = Vec::new();
    let resolutions = item
        .trickplay
        .as_ref()
        .and_then(|sources| sources.get(&item_id));
    for info in resolutions.into_iter().flat_map(|widths| widths.values()) {
        let size = |value: i32| u32::try_from(value).unwrap_or_default();
        trickplay.push(TrickplaySheet {
            width: size(info.width),
            height: size(info.height),
            tile_width: size(info.tile_width),
            tile_height: size(info.tile_height),
            interval_ms: size(info.interval),
        });
    }
    PlaybackTarget {
        trickplay,
        item_id,
        title: item_name::display_name(item, ParentInfo::Include, text),
        api: BrowserApi::new(caller.authorization()),
        start_ticks: item
            .user_data
            .as_ref()
            .map_or(0, |data| data.playback_position_ticks),
        run_time_seconds: seconds(item.run_time_ticks.unwrap_or(0)),
        chapters,
        device_id: caller.device_id().to_owned(),
        api_key: token.to_owned(),
        // Something to look at before play: a wide picture, else the
        // poster itself (letterboxed) rather than a black box.
        poster: item_image::backdrop(item)
            .or_else(|| item_image::landscape(item))
            .map(|image| image.src(1280)),
        icons: asset::ICONS.href(),
        user_id: viewer.user_id,
        segments: viewer.segments,
        next,
        preferences: settings.player(),
        reports: viewer.reports,
        labels: player_labels(&text),
    }
}

/// `ticks` in seconds.
fn seconds(ticks: i64) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "positions are far below 2^52 ticks"
    )]
    let ticks = ticks as f64;
    ticks / TICKS_PER_SECOND
}

/// The item's media segments (`GET /MediaSegments/{itemId}`), each with
/// jellyfin-web's "Skip {type}" label.
async fn segments(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    text: Translations,
) -> Result<Vec<SkipSegment>, ApiFailure> {
    let answer: MediaSegmentDtoQueryResult = api
        .get(caller, &format!("/MediaSegments/{}", item.id))
        .await?;
    let mut segments = Vec::new();
    for segment in answer.items {
        let Some(name_key) = type_name_key(segment.r#type) else {
            continue;
        };
        segments.push(SkipSegment {
            kind: segment.r#type.as_str().to_owned(),
            start_seconds: seconds(segment.start_ticks),
            end_seconds: seconds(segment.end_ticks),
            label: text.format("MediaSegmentSkipPrompt", text.get(name_key)),
        });
    }
    segments.sort_by(|left, right| left.start_seconds.total_cmp(&right.start_seconds));
    Ok(segments)
}

/// The translation key of a segment type's name; none for `Unknown`.
fn type_name_key(kind: MediaSegmentType) -> Option<&'static str> {
    match kind {
        MediaSegmentType::Intro => Some("MediaSegmentType.Intro"),
        MediaSegmentType::Outro => Some("MediaSegmentType.Outro"),
        MediaSegmentType::Recap => Some("MediaSegmentType.Recap"),
        MediaSegmentType::Preview => Some("MediaSegmentType.Preview"),
        MediaSegmentType::Commercial => Some("MediaSegmentType.Commercial"),
        MediaSegmentType::Unknown => None,
    }
}

/// The episode after `item` in its series
/// (`GET /Shows/{seriesId}/Episodes?adjacentTo=`), if `item` is one.
async fn episode_after(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
) -> Result<Option<BaseItemDto>, ApiFailure> {
    let Some(series_id) = item
        .series_id
        .filter(|_| item.r#type == BaseItemKind::Episode)
    else {
        return Ok(None);
    };
    let path = format!(
        "/Shows/{series_id}/Episodes?adjacentTo={}&fields=PrimaryImageAspectRatio",
        item.id
    );
    let answer: BaseItemDtoQueryResult = api.get(caller, &path).await?;
    let after = answer
        .items
        .iter()
        .position(|episode| episode.id == item.id)
        .and_then(|index| answer.items.get(index + 1));
    Ok(after.cloned())
}

/// The player's words.
fn player_labels(text: &Translations) -> PlayerLabels {
    let label = |key: &'static str| text.get(key).to_owned();
    PlayerLabels {
        play: label("Play"),
        pause: label("ButtonPause"),
        rewind: label("Rewind"),
        fast_forward: label("FastForward"),
        mute: label("Mute"),
        unmute: label("Unmute"),
        fullscreen: label("Fullscreen"),
        exit_fullscreen: label("ExitFullscreen"),
        picture_in_picture: label("PictureInPicture"),
        audio: label("Audio"),
        subtitles: label("Subtitles"),
        off: label("Off"),
        speed: label("PlaybackRate"),
        quality: label("Quality"),
        auto: label("Auto"),
        back: label("ButtonBack"),
        text_size: label("LabelTextSize"),
        sizes: SubtitleSize::ALL
            .map(|size| label(size.label_key()))
            .to_vec(),
        subtitle_offset: label("SubtitleOffset"),
        next_in: label("HeaderNextEpisodePlayingInValue"),
        next_episode: label("HeaderNextEpisode"),
        seconds: label("HeaderSecondsValue"),
        start_now: label("HeaderStartNow"),
        sleep_timer: label("FoxdenSleepTimer"),
        sleep_after_this: label("FoxdenSleepAfterThisEpisode"),
        sleep_after: label("FoxdenSleepAfterEpisodes"),
        hide: label("Hide"),
        no_stream: label("PlaybackErrorNoCompatibleStream"),
        failed: label("HeaderPlaybackError"),
        stats: stats_labels(text),
    }
}

fn stats_labels(text: &Translations) -> StatsLabels {
    let label = |key: &'static str| text.get(key).to_owned();
    let mut reasons = BTreeMap::new();
    for reason in player_stats::REASONS {
        reasons.insert(reason.to_owned(), label(reason));
    }
    StatsLabels {
        playback_info: label("PlaybackData"),
        play_method: label("LabelPlayMethod"),
        player: label("LabelPlayer"),
        video_info: label("LabelVideoInfo"),
        resolution: label("LabelVideoResolution"),
        dropped_frames: label("LabelDroppedFrames"),
        corrupted_frames: label("LabelCorruptedFrames"),
        buffered: label("FoxdenBufferedAhead"),
        seconds: label("FoxdenSecondsShort"),
        transcoding_info: label("LabelTranscodingInfo"),
        remuxing_info: label("LabelRemuxingInfo"),
        direct_streaming_info: label("LabelDirectStreamingInfo"),
        original_media_info: label("LabelOriginalMediaInfo"),
        container: label("LabelProfileContainer"),
        size: label("LabelSize"),
        bitrate: label("LabelBitrate"),
        video_codec: label("LabelVideoCodec"),
        audio_codec: label("LabelAudioCodec"),
        audio_channels: label("LabelAudioChannels"),
        progress: label("LabelTranscodingProgress"),
        framerate: label("LabelTranscodingFramerate"),
        reason: label("LabelReasonForTranscoding"),
        hardware: label("LabelHardwareEncoding"),
        video_bitrate: label("LabelVideoBitrate"),
        range_type: label("LabelVideoRangeType"),
        audio_bitrate: label("LabelAudioBitrate"),
        sample_rate: label("LabelAudioSampleRate"),
        direct_playing: label("DirectPlaying"),
        remuxing: label("Remuxing"),
        direct_streaming: label("DirectStreaming"),
        transcoding: label("Transcoding"),
        direct: label("FoxdenStatsDirect"),
        close: label("ButtonClose"),
        reasons,
    }
}
