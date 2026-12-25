//! `MediaSourceInfo`, `MediaStream` and `ChapterInfo` DTOs, as Jellyfin
//! returns them for library items.

use std::str::FromStr;

use foxden_core::Chapter;
use foxden_core::Item;
use foxden_core::MediaAttachment;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::dotnet_date;
use foxden_media::MediaProtocol;
use foxden_media::MediaSource;
use foxden_media::static_media_source;
use foxden_media::subtitle_format;
use foxden_media::video_range;
use foxden_model::JfDateTime;
use foxden_model::generated::enums::AudioSpatialFormat;
use foxden_model::generated::enums::MediaSourceType;
use foxden_model::generated::objects;

use crate::dto::image_tags;
use crate::dto::stream_display_title;
use crate::dto::stream_display_title::StreamLabels;

/// The DTO value with the same Jellyfin name.
fn by_name<T: FromStr>(name: &str) -> T {
    name.parse()
        .ok()
        .expect("foxden-core and foxden-media mirror the wire enums")
}

/// `MediaSourceInfo` for a library source. `item` gives the name and
/// ETag; `ui_culture` the stream labels.
#[must_use]
pub fn media_source_info(
    source: &MediaSource,
    item: &Item,
    attachments: &[MediaAttachment],
    ui_culture: &str,
) -> objects::MediaSourceInfo {
    let has_path = source.path.as_deref().is_some_and(|path| !path.is_empty());
    objects::MediaSourceInfo {
        protocol: by_name(source.protocol.as_str()),
        id: Some(source.id.clone()),
        path: source.path.clone(),
        r#type: if has_path {
            MediaSourceType::Default
        } else {
            MediaSourceType::Placeholder
        },
        container: source.container.clone(),
        size: source.size,
        name: Some(source_name(item)),
        is_remote: source.is_remote,
        e_tag: source.etag.clone(),
        run_time_ticks: source.run_time_ticks,
        supports_transcoding: source.supports_transcoding,
        supports_direct_stream: source.supports_direct_stream,
        supports_direct_play: source.supports_direct_play,
        is_infinite_stream: source.is_infinite_stream,
        supports_probing: true,
        video_type: source
            .video_type
            .map(|video_type| by_name(video_type.as_str())),
        media_streams: Some(media_streams(source, ui_culture)),
        media_attachments: Some(attachments.iter().map(attachment).collect()),
        formats: Some(Vec::new()),
        bitrate: source.bitrate,
        timestamp: source
            .timestamp
            .map(|timestamp| by_name(timestamp.as_str())),
        required_http_headers: Some(Default::default()),
        default_audio_stream_index: source.default_audio_stream_index,
        default_subtitle_stream_index: source.default_subtitle_stream_index,
        ..objects::MediaSourceInfo::default()
    }
}

/// `GetMediaSourceName`: the file name without its extension (the item's
/// name without a local file); for another version, its name, the
/// ending of its file's after the main file's (ADR 0080).
fn source_name(item: &Item) -> String {
    if item.is_version() {
        return item.names.name.clone();
    }
    let file_name = item
        .path
        .as_deref()
        .filter(|path| {
            !path.is_empty() && static_media_source::path_protocol(path) == MediaProtocol::File
        })
        .map(|path| {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            name.rsplit_once('.')
                .map_or(name, |(stem, _)| stem)
                .to_owned()
        });
    file_name.unwrap_or_else(|| item.names.name.clone())
}

/// The ETag of a file source: the MD5 of the item's modification ticks,
/// as a GUID in `N` form.
#[must_use]
pub fn etag(item: &Item) -> String {
    let ticks = dotnet_date::ticks(item.dates.date_modified);
    foxden_core::md5_guid(&ticks.to_string())
        .simple()
        .to_string()
}

/// The source's streams as DTOs, with their subtitle scores.
#[must_use]
pub fn media_streams(source: &MediaSource, ui_culture: &str) -> Vec<objects::MediaStream> {
    source
        .streams
        .iter()
        .map(|stream| {
            media_stream(
                stream,
                source.subtitle_scores.get(&stream.index).copied(),
                ui_culture,
            )
        })
        .collect()
}

/// A stored stream as `MediaStream`.
#[must_use]
pub fn media_stream(
    stream: &MediaStream,
    score: Option<i32>,
    ui_culture: &str,
) -> objects::MediaStream {
    let labels = StreamLabels::for_stream(stream.kind, ui_culture);
    let video = &stream.video;
    let is_text = subtitle_format::is_text_subtitle_stream(stream);
    let mut dto = objects::MediaStream {
        codec: stream.codec.clone(),
        codec_tag: stream.codec_tag.clone(),
        language: stream.language.clone(),
        rotation: video.rotation,
        comment: stream.comment.clone(),
        time_base: stream.time_base.clone(),
        codec_time_base: stream.codec_time_base.clone(),
        title: stream.title.clone(),
        audio_spatial_format: spatial_format(stream),
        display_title: stream_display_title::display_title(stream, &labels),
        localized_undefined: labels.undefined,
        localized_default: labels.default,
        localized_forced: labels.forced,
        localized_external: labels.external,
        localized_hearing_impaired: labels.hearing_impaired,
        nal_length_size: video.nal_length_size.clone(),
        is_interlaced: video.is_interlaced,
        is_avc: video.is_avc,
        channel_layout: stream.audio.channel_layout.clone(),
        bit_rate: stream.bit_rate,
        bit_depth: stream.bit_depth,
        ref_frames: video.ref_frames,
        channels: stream.audio.channels,
        sample_rate: stream.audio.sample_rate,
        is_default: stream.flags.is_default,
        is_forced: stream.flags.is_forced,
        is_hearing_impaired: stream.flags.is_hearing_impaired,
        height: video.height,
        width: video.width,
        average_frame_rate: video.average_frame_rate,
        real_frame_rate: video.real_frame_rate,
        reference_frame_rate: video_range::reference_frame_rate(stream),
        profile: stream.profile.clone(),
        r#type: by_name(stream.kind.as_str()),
        aspect_ratio: video.aspect_ratio.clone(),
        index: stream.index,
        score,
        is_external: stream.is_external,
        path: stream.path.clone(),
        pixel_format: video.pixel_format.clone(),
        level: stream.level,
        is_anamorphic: video.is_anamorphic,
        is_text_subtitle_stream: is_text,
        supports_external_stream: stream.is_external
            || is_text
            || subtitle_format::is_pgs_subtitle_stream(stream),
        ..objects::MediaStream::default()
    };
    add_colour(&mut dto, stream);
    dto
}

/// Colour, dynamic range and Dolby Vision facts.
fn add_colour(dto: &mut objects::MediaStream, stream: &MediaStream) {
    let video = &stream.video;
    let (range, range_type) = video_range::video_color_range(stream);
    dto.color_range.clone_from(&video.color_range);
    dto.color_space.clone_from(&video.color_space);
    dto.color_transfer.clone_from(&video.color_transfer);
    dto.color_primaries.clone_from(&video.color_primaries);
    dto.hdr10_plus_present_flag = video.hdr10_plus_present;
    dto.video_range = by_name(range.as_str());
    dto.video_range_type = by_name(range_type.as_str());
    dto.video_do_vi_title = stream_display_title::dolby_vision_title(stream);
    if let Some(dovi) = video.dolby_vision {
        dto.dv_version_major = Some(dovi.version_major);
        dto.dv_version_minor = Some(dovi.version_minor);
        dto.dv_profile = Some(dovi.profile);
        dto.dv_level = Some(dovi.level);
        dto.rpu_present_flag = Some(dovi.rpu_present);
        dto.el_present_flag = Some(dovi.el_present);
        dto.bl_present_flag = Some(dovi.bl_present);
        dto.dv_bl_signal_compatibility_id = Some(dovi.bl_signal_compatibility_id);
    }
}

/// `AudioSpatialFormat`: Atmos or DTS:X named in an audio profile.
fn spatial_format(stream: &MediaStream) -> AudioSpatialFormat {
    let profile = stream
        .profile
        .as_deref()
        .filter(|_| stream.kind == MediaStreamType::Audio)
        .unwrap_or_default()
        .to_lowercase();
    if profile.contains("dolby atmos") {
        AudioSpatialFormat::DolbyAtmos
    } else if profile.contains("dts:x") {
        AudioSpatialFormat::DTSX
    } else {
        AudioSpatialFormat::None
    }
}

fn attachment(attachment: &MediaAttachment) -> objects::MediaAttachment {
    objects::MediaAttachment {
        codec: attachment.codec.clone(),
        codec_tag: attachment.codec_tag.clone(),
        comment: attachment.comment.clone(),
        index: attachment.index,
        file_name: attachment.file_name.clone(),
        mime_type: attachment.mime_type.clone(),
        ..objects::MediaAttachment::default()
    }
}

/// A chapter of `owner` as `ChapterInfo` (`ChapterRepository.Map`): its
/// picture's path, time and tag, if it has one (else the date is .NET's
/// minimum).
#[must_use]
pub fn chapter_info(owner: &Item, chapter: &Chapter) -> objects::ChapterInfo {
    let mut info = objects::ChapterInfo {
        start_position_ticks: chapter.start_position_ticks,
        name: chapter.name.clone(),
        ..objects::ChapterInfo::default()
    };
    if let Some(image) = &chapter.image {
        info.image_path = Some(image.path.clone());
        info.image_date_modified = JfDateTime::from(image.date_modified);
        info.image_tag = Some(image_tags::chapter_image_tag(owner, image));
    }
    info
}

#[cfg(test)]
mod tests {
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_media::MediaSource;
    use foxden_model::generated::enums::MediaSourceType;

    #[test]
    fn remote_and_placeholder_sources() {
        let id = ItemId::from_uuid(uuid::Uuid::from_u128(5));
        let mut item = Item::new(id, ItemKind::Movie, "Heat");
        item.path = Some("https://host/heat.mkv".to_owned());
        let mut source = MediaSource::new("05".to_owned());
        source.path.clone_from(&item.path);
        source.protocol = foxden_media::MediaProtocol::Http;
        let info = super::media_source_info(&source, &item, &[], "en-US");
        assert_eq!(info.e_tag, None, "the source's");
        assert_eq!(
            info.name.as_deref(),
            Some("Heat"),
            "the item's name for remote paths"
        );
        assert_eq!(info.r#type, MediaSourceType::Default);
        source.path = None;
        source.protocol = foxden_media::MediaProtocol::File;
        let info = super::media_source_info(&source, &item, &[], "en-US");
        assert_eq!(info.r#type, MediaSourceType::Placeholder);
        item.path = Some("/movies/Heat (1995).mkv".to_owned());
        let info = super::media_source_info(&source, &item, &[], "en-US");
        assert_eq!(info.name.as_deref(), Some("Heat (1995)"));
    }
}
