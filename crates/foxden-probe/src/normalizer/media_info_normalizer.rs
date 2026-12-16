//! `media_info`: a whole probe result as a [`MediaInfo`] (`GetMediaInfo`
//! in Jellyfin's `ProbeResultNormalizer`).

use std::path::Path;

use foxden_core::Chapter;
use foxden_core::EmbeddedMetadata;
use foxden_core::MediaAttachment;
use foxden_core::MediaInfo;
use foxden_core::MediaStreamType;
use foxden_core::Video3DFormat;
use foxden_core::VideoType;
use foxden_core::dotnet_date;
use foxden_core::dotnet_text;
use foxden_core::ordinal_ignore_case;

use crate::ChapterInfo;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::normalizer::audio_tags;
use crate::normalizer::container_name;
use crate::normalizer::itunes_movie_info;
use crate::normalizer::merged_tags::MergedTags;
use crate::normalizer::mpeg_timestamp;
use crate::normalizer::name_split;
use crate::normalizer::name_split::Commas;
use crate::normalizer::name_split::Featuring;
use crate::normalizer::stream_normalizer;
use crate::normalizer::stream_normalizer::ProbedItem;
use crate::normalizer::tag_values;
use crate::normalizer::wtv_metadata;

/// The file a probe result belongs to.
#[derive(Debug, Clone, Copy)]
pub struct ProbedFile<'a> {
    pub item: ProbedItem,
    pub video_type: Option<VideoType>,
    pub path: &'a Path,
}

/// The probe result as Jellyfin stores it. Reads the first bytes of an
/// MPEG-TS video file for its timestamp kind.
#[must_use]
pub fn media_info(probe: &ProbeResult, file: &ProbedFile<'_>) -> MediaInfo {
    let format = &probe.format;
    let mut info = MediaInfo {
        size: format.size.as_deref().and_then(dotnet_text::parse_long),
        ..MediaInfo::default()
    };
    for stream in &probe.streams {
        let Some(media_stream) = stream_normalizer::media_stream(stream, format, file.item) else {
            continue;
        };
        // Subtitles of unknown codecs would only fail later.
        let unknown_subtitle = media_stream.kind == MediaStreamType::Subtitle
            && media_stream
                .codec
                .as_deref()
                .is_none_or(dotnet_text::is_blank);
        if !unknown_subtitle {
            info.streams.push(media_stream);
        }
    }
    for stream in &probe.streams {
        if let Some(attachment) = attachment(stream) {
            info.attachments.push(attachment);
        }
    }
    info.container = format
        .format_name
        .as_deref()
        .and_then(|name| container_name::container_name(name, &info.streams));
    info.bitrate = format.bit_rate.as_deref().and_then(dotnet_text::parse_int);
    let tag_type = match file.item {
        ProbedItem::Audio => "audio",
        ProbedItem::Video => "video",
    };
    let tag_stream = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some(tag_type));
    let tags = match tag_stream {
        Some(stream) => MergedTags::new(&[&stream.tags, &format.tags]),
        None => MergedTags::new(&[&format.tags]),
    };
    common_metadata(&tags, &mut info.metadata);
    match file.item {
        ProbedItem::Audio => {
            info.run_time_ticks = audio_run_time(probe);
            audio_tags::apply(&tags, &mut info.metadata);
        }
        ProbedItem::Video => video_details(probe, &tags, file, &mut info),
    }
    info
}

/// `GetMediaAttachment`: attachment streams and attached pictures.
fn attachment(stream: &StreamInfo) -> Option<MediaAttachment> {
    if stream.codec_type.as_deref() != Some("attachment") && stream.disposition.attached_pic != 1 {
        return None;
    }
    let tag = |key: &str| tag_values::tag(&stream.tags, key).map(str::to_owned);
    Some(MediaAttachment {
        index: i32::try_from(stream.index).unwrap_or(i32::MAX),
        codec: stream.codec_name.clone(),
        codec_tag: stream
            .codec_tag_string
            .clone()
            .filter(|tag| !dotnet_text::is_blank(tag)),
        comment: tag("comment"),
        file_name: tag("filename"),
        mime_type: tag("mimetype"),
    })
}

/// Names, numbers, dates, album, artists and genres for any item.
fn common_metadata(tags: &MergedTags, metadata: &mut EmbeddedMetadata) {
    if let Some(genre) = tags.get("genre").filter(|genre| !genre.is_empty()) {
        metadata.genres =
            name_split::distinct_ignore_case(name_split::split_names(genre, Commas::Split));
    }
    let owned = |value: Option<&str>| value.map(str::to_owned);
    metadata.name = owned(tags.first_non_blank(&["title", "title-eng"]));
    metadata.forced_sort_name =
        owned(tags.first_non_blank(&["sort_name", "title-sort", "titlesort"]));
    metadata.overview = owned(tags.first_non_blank(&["synopsis", "description", "desc"]));
    metadata.index_number = tags.number("episode_sort");
    metadata.parent_index_number = tags.number("season_number");
    metadata.show_name = owned(tags.get("show_name"));
    metadata.production_year = tags.number("date");
    let date_keys = [
        "originaldate",
        "retaildate",
        "retail date",
        "retail_date",
        "date_released",
        "date",
        "creation_time",
    ];
    for key in date_keys {
        if let Some(date) = tags.get(key).and_then(dotnet_date::parse_date) {
            metadata.premiere_date = Some(date);
            break;
        }
    }
    metadata.album = owned(tags.get("album"));
    metadata.artists = match tags
        .get("artists")
        .filter(|artists| !dotnet_text::is_blank(artists))
    {
        Some(artists) => name_split::split_distinct_artists(
            artists,
            name_split::BASIC_DELIMITERS,
            Featuring::Keep,
        ),
        None => match tags.first_non_blank(&["artist"]) {
            Some(artist) => name_split::split_distinct_artists(
                artist,
                name_split::NAME_DELIMITERS,
                Featuring::Split,
            ),
            None => Vec::new(),
        },
    };
    if metadata.production_year.is_none() {
        metadata.production_year = metadata
            .premiere_date
            .map(|date| chrono::Datelike::year(&date));
    }
}

/// `FetchStudios`: the names in `key`, except the item's artists,
/// replacing earlier studios.
pub fn fetch_studios(tags: &MergedTags, key: &str, metadata: &mut EmbeddedMetadata) {
    let Some(value) = tags.get(key).filter(|value| !value.is_empty()) else {
        return;
    };
    let mut studios = Vec::new();
    for studio in name_split::split_names(value, Commas::Split) {
        let is_artist = metadata
            .artists
            .iter()
            .chain(&metadata.album_artists)
            .any(|artist| ordinal_ignore_case::eq(artist, &studio));
        if !dotnet_text::is_blank(&studio) && !is_artist {
            studios.push(studio);
        }
    }
    metadata.studios = name_split::distinct_ignore_case(studios);
}

/// `SetAudioRuntimeTicks`: the first audio stream's duration, else the
/// container's.
fn audio_run_time(probe: &ProbeResult) -> Option<i64> {
    let stream = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"))?;
    let duration = stream
        .duration
        .as_deref()
        .filter(|duration| !duration.is_empty())
        .or(probe.format.duration.as_deref())?;
    seconds_to_ticks(duration)
}

/// What only video items read: studios, ratings, runtime, chapters, the
/// TS timestamp, 3D mode and estimated bit rates.
fn video_details(
    probe: &ProbeResult,
    tags: &MergedTags,
    file: &ProbedFile<'_>,
    info: &mut MediaInfo,
) {
    fetch_studios(tags, "copyright", &mut info.metadata);
    if let Some(extc) = tags.first_non_blank(&["iTunEXTC"]) {
        // "mpaa|G|100|For crude humor"
        let parts: Vec<&str> = extc.split('|').filter(|part| !part.is_empty()).collect();
        if parts.len() > 1 {
            info.metadata.official_rating = Some(parts[1].to_owned());
            if parts.len() > 3 {
                info.metadata.official_rating_description = Some(parts[3].to_owned());
            }
        }
    }
    if let Some(xml) = tags.first_non_blank(&["iTunMOVI"]) {
        itunes_movie_info::apply(xml, &mut info.metadata);
    }
    if let Some(duration) = probe
        .format
        .duration
        .as_deref()
        .filter(|duration| !duration.is_empty())
    {
        info.run_time_ticks = seconds_to_ticks(duration);
    }
    wtv_metadata::apply(&MergedTags::new(&[&probe.format.tags]), &mut info.metadata);
    info.chapters = probe.chapters.iter().map(chapter).collect();
    let transport_stream = info.container.as_deref().is_some_and(|container| {
        ["mpeg2ts", "m2ts", "ts"]
            .iter()
            .any(|name| ordinal_ignore_case::eq(name, container))
    });
    if file.video_type == Some(VideoType::VideoFile) && transport_stream {
        info.timestamp = mpeg_timestamp::file_timestamp(file.path);
    }
    if tags
        .get("stereo_mode")
        .is_some_and(|mode| ordinal_ignore_case::eq(mode, "left_right"))
    {
        info.video_3d_format = Some(Video3DFormat::FullSideBySide);
    }
    fill_bit_rates(info);
}

/// Estimates for audio streams without a bit rate, and the streams' total
/// when the container's rate is just the video streams'.
fn fill_bit_rates(info: &mut MediaInfo) {
    for stream in &mut info.streams {
        if stream.kind == MediaStreamType::Audio && stream.bit_rate.is_none() {
            stream.bit_rate =
                estimated_audio_bit_rate(stream.codec.as_deref(), stream.audio.channels);
        }
    }
    // A container rate equal to the video streams' total is wrong: use the
    // sum of all streams instead.
    let mut video_total = 0_i64;
    for stream in &info.streams {
        if stream.kind == MediaStreamType::Video {
            video_total += i64::from(stream.bit_rate.unwrap_or(0));
        }
    }
    if video_total == i64::from(info.bitrate.unwrap_or(0)) {
        let mut total = 0_i32;
        for stream in &info.streams {
            total = total.wrapping_add(stream.bit_rate.unwrap_or(0));
        }
        if total > 0 {
            info.bitrate = Some(total);
        }
    }
}

/// `GetChapterInfo`: the start rounded to whole milliseconds.
fn chapter(chapter: &ChapterInfo) -> Chapter {
    let start_position_ticks = chapter
        .start_time
        .trim()
        .parse::<f64>()
        .map_or(0, |seconds| {
            let ticks = (seconds * 10_000_000.0).trunc();
            let milliseconds = (ticks / 10_000.0).round_ties_even();
            to_ticks(milliseconds * 10_000.0)
        });
    Chapter {
        start_position_ticks,
        name: chapter.tags.get("title").cloned(),
        image: None,
    }
}

/// `GetEstimatedAudioBitrate`.
fn estimated_audio_bit_rate(codec: Option<&str>, channels: Option<i32>) -> Option<i32> {
    let channels = channels?;
    let codec = codec.unwrap_or_default();
    let is = |names: [&str; 2]| {
        names
            .iter()
            .any(|name| ordinal_ignore_case::eq(name, codec))
    };
    let (stereo, surround) = if is(["aac", "mp3"]) {
        (192_000, 320_000)
    } else if is(["ac3", "eac3"]) {
        (192_000, 640_000)
    } else if is(["flac", "alac"]) {
        (960_000, 2_880_000)
    } else {
        return None;
    };
    match channels {
        ..=2 => Some(stereo),
        5.. => Some(surround),
        _ => None,
    }
}

/// `TimeSpan.FromSeconds(double.Parse(text)).Ticks`.
fn seconds_to_ticks(text: &str) -> Option<i64> {
    let seconds: f64 = text.trim().parse().ok()?;
    Some(to_ticks(seconds * 10_000_000.0))
}

/// A tick count truncated toward zero, as `new TimeSpan((long)ticks)`.
fn to_ticks(ticks: f64) -> i64 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "truncation is .NET's behaviour"
    )]
    let ticks = ticks.trunc() as i64;
    ticks
}
