//! What the player island is given (`PlaybackTarget`), built on the
//! server for an item's page: its chapters, media segments and, for an
//! episode, the next one, so that the browser asks for none of them.

use std::collections::BTreeMap;

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaSegmentType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::ChapterInfo;
use foxden_model::generated::objects::DisplayPreferencesDto;
use foxden_model::generated::objects::MediaSegmentDtoQueryResult;
use foxden_model::generated::objects::UserConfiguration;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::asset;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::card_picture;
use crate::episode_gap::EpisodeGap;
use crate::gap_verdict::GapQuestion;
use crate::gap_verdict::GapWords;
use crate::item_image;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::player::ChapterMark;
use crate::player::EpisodeSearch;
use crate::player::NextEpisode;
use crate::player::PlaybackTarget;
use crate::player::PlayerLabels;
use crate::player::SkipSegment;
use crate::player_stats;
use crate::player_stats::StatsLabels;
use crate::settings_store::SettingsStore;
use crate::spoiler_protection::SpoilerProtection;
use crate::subtitles::SubtitleSize;
use crate::ticks;
use crate::translations::Translations;
use crate::trickplay::TrickplaySheet;

/// The player's target for `item`, played by `user_id` with `token`
/// and `settings` (as the page's shell read them); `version` names the
/// media source to play (ADR 0080), the item's own when it names none of
/// them.
pub async fn load(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
    token: &str,
    user_id: String,
    version: Option<&str>,
    settings: SettingsStore,
) -> Result<PlaybackTarget, ApiFailure> {
    let text = caller.translations();
    let source = Source::of(item, version);
    let (segments, next, chapters) = futures_util::join!(
        segments(api, caller, item, text),
        episode_after(api, caller, item),
        source.chapters(api, caller, item),
    );
    let next = next?;
    // Denkeeper is asked by the player (ADR 0081): the page does not
    // wait for it.
    let gap = next
        .as_ref()
        .and_then(|episode| EpisodeGap::between(item, episode))
        .map(|gap| gap_question(&item.id.to_string(), gap, text));
    let viewer = Viewer {
        user_id,
        segments: segments?,
        next,
        gap,
        settings,
        reports: true,
    };
    Ok(assemble(caller, item, &source, &chapters?, token, viewer))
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
    let source = Source::of(item, None);
    let chapters = item.chapters.clone().unwrap_or_default();
    let viewer = Viewer {
        user_id: String::new(),
        segments,
        next: None,
        gap: None,
        settings: SettingsStore {
            configuration: UserConfiguration::default(),
            preferences: DisplayPreferencesDto::default(),
        },
        reports: false,
    };
    Ok(assemble(caller, item, &source, &chapters, token, viewer))
}

/// The media source played: its id and length.
struct Source {
    id: String,
    run_time_ticks: Option<i64>,
}

impl Source {
    /// `item`'s source named `version`, else its own.
    fn of(item: &BaseItemDto, version: Option<&str>) -> Self {
        let item_id = item.id.to_string();
        let chosen = item.media_sources.iter().flatten().find(|source| {
            source
                .id
                .as_deref()
                .is_some_and(|id| version.is_some_and(|version| id.eq_ignore_ascii_case(version)))
        });
        match chosen {
            Some(source) => Self {
                id: source.id.clone().unwrap_or(item_id),
                run_time_ticks: source.run_time_ticks.or(item.run_time_ticks),
            },
            None => Self {
                id: item_id,
                run_time_ticks: item.run_time_ticks,
            },
        }
    }

    /// The chapters of this source: the item's own, or those of the
    /// other version's item (`GET /Items/{id}`), which may be cut
    /// otherwise.
    async fn chapters(
        &self,
        api: &ApiClient,
        caller: &Caller,
        item: &BaseItemDto,
    ) -> Result<Vec<ChapterInfo>, ApiFailure> {
        if self.id == item.id.to_string() {
            return Ok(item.chapters.clone().unwrap_or_default());
        }
        let version: BaseItemDto = api
            .get(caller, &format!("/Items/{}?Fields=Chapters", self.id))
            .await?;
        Ok(version.chapters.unwrap_or_default())
    }
}

/// What depends on who watches.
struct Viewer {
    user_id: String,
    segments: Vec<SkipSegment>,
    next: Option<BaseItemDto>,
    /// The gap the numbers show before `next`, if any (P23.8o), and
    /// what to ask Denkeeper about it (ADR 0081).
    gap: Option<GapQuestion>,
    settings: SettingsStore,
    reports: bool,
}

fn assemble(
    caller: &Caller,
    item: &BaseItemDto,
    source: &Source,
    chapter_list: &[ChapterInfo],
    token: &str,
    viewer: Viewer,
) -> PlaybackTarget {
    let text = caller.translations();
    let settings = viewer.settings;
    let spoilers = SpoilerProtection::from_prefs(&settings.preferences.custom_prefs);
    let next = viewer.next.map(|episode| NextEpisode {
        href: format!("web/item/{}", episode.id),
        title: item_name::display_name(&episode, ParentInfo::Omit, text),
        image: spoilers
            .image(&episode, item_image::landscape(&episode))
            .map(|image| image.src(480)),
        missing: viewer.gap.as_ref().map(|gap| gap.numbers_warning.clone()),
        search: viewer.gap.as_ref().map(|_| episode_search(text)),
        gap: viewer.gap.clone(),
    });
    let mut chapters = Vec::new();
    for chapter in chapter_list {
        chapters.push(ChapterMark {
            start_seconds: ticks::to_seconds(chapter.start_position_ticks),
            name: chapter.name.clone().unwrap_or_default(),
        });
    }
    let item_id = item.id.to_string();
    let mut trickplay = Vec::new();
    let resolutions = item
        .trickplay
        .as_ref()
        .and_then(|sources| sources.get(&source.id));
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
        media_source_id: source.id.clone(),
        title: item_name::display_name(item, ParentInfo::Include, text),
        api: BrowserApi::new(caller.authorization()),
        start_ticks: item
            .user_data
            .as_ref()
            .map_or(0, |data| data.playback_position_ticks),
        run_time_seconds: ticks::to_seconds(source.run_time_ticks.unwrap_or(0)),
        chapters,
        device_id: caller.device_id().to_owned(),
        api_key: token.to_owned(),
        // Something to look at before play: a wide picture, else the
        // poster itself (letterboxed) rather than a black box. At the
        // hero's backdrop width, so that both are one download.
        poster: item_image::backdrop(item)
            .or_else(|| item_image::landscape(item))
            .map(|image| image.src(card_picture::BACKDROP.middle_width())),
        icons: asset::ICONS.href(),
        user_id: viewer.user_id,
        segments: viewer.segments,
        next,
        preferences: settings.player(),
        reports: viewer.reports,
        labels: player_labels(&text),
    }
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
            start_seconds: ticks::to_seconds(segment.start_ticks),
            end_seconds: ticks::to_seconds(segment.end_ticks),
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

/// What the player asks Denkeeper about `gap` before the episode after
/// `episode_id`, in the page's language.
fn gap_question(episode_id: &str, gap: EpisodeGap, text: Translations) -> GapQuestion {
    let path = match gap {
        EpisodeGap::Episodes {
            season,
            first,
            last,
        } => format!(
            "foxden/Denkeeper/Episodes?episodeId={episode_id}&season={season}&first={first}&last={last}"
        ),
        // Denkeeper is asked about the next season only (all the route
        // answers); `partial` keeps the numbers' warning for the rest.
        EpisodeGap::Seasons { first, .. } => {
            format!("foxden/Denkeeper/Episodes?episodeId={episode_id}&season={first}")
        }
    };
    let partial = matches!(gap, EpisodeGap::Seasons { first, last } if last > first);
    let label = |key: &'static str| text.get(key).to_owned();
    GapQuestion {
        path,
        partial,
        numbers_warning: gap.warning(text),
        words: GapWords {
            missing: label("FoxdenMissingEpisodes"),
            not_scanned: label("FoxdenEpisodesNotScanned"),
            not_wanted: label("FoxdenEpisodesNotWanted"),
        },
    }
}

/// The words of the search the "Up next" card offers, in the page's
/// language.
fn episode_search(text: Translations) -> EpisodeSearch {
    let label = |key: &'static str| text.get(key).to_owned();
    EpisodeSearch {
        start: label("FoxdenSearchForIt"),
        searching: label("FoxdenSearching"),
        found: label("FoxdenSearchFound"),
        nothing_found: label("FoxdenSearchNothingFound"),
        finished: label("FoxdenSearchFinished"),
        failed: label("FoxdenSearchFailed"),
    }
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
        audio_only: label("FoxdenAudioOnly"),
        audio_only_playing: label("FoxdenAudioOnlyPlaying"),
        back_to_video: label("FoxdenBackToVideo"),
        keep_listening: label("FoxdenKeepListening"),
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
