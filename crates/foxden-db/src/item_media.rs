//! An item's probed streams, chapters and attachments (`media_streams`,
//! `chapters`, `attachments`): saved for a batch of probed items, loaded
//! for a batch of items.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::MediaAttachment;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::localization;
use serde_json::Value;
use serde_json::json;
use sqlx::PgConnection;
use sqlx::Postgres;
use sqlx::Transaction;
use uuid::Uuid;

use crate::Error;

/// What probing found in an item's file.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemMedia {
    pub item: ItemId,
    pub streams: Vec<MediaStream>,
    pub chapters: Vec<Chapter>,
    pub attachments: Vec<MediaAttachment>,
}

impl ItemMedia {
    /// No streams, chapters or attachments for `item`.
    #[must_use]
    pub fn new(item: ItemId) -> Self {
        Self {
            item,
            streams: Vec::new(),
            chapters: Vec::new(),
            attachments: Vec::new(),
        }
    }
}

/// Replaces the stored media of every item in `batch`; returns how many
/// rows were deleted and written.
pub(crate) async fn save_media(
    transaction: &mut Transaction<'_, Postgres>,
    batch: &[&ItemMedia],
) -> Result<u64, Error> {
    let ids: Vec<Uuid> = batch.iter().map(|media| media.item.as_uuid()).collect();
    let kept = stored_chapter_images(transaction, &ids).await?;
    let mut written = 0;
    written += sqlx::query!("DELETE FROM media_streams WHERE item_id = ANY($1)", &ids)
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    written += sqlx::query!("DELETE FROM chapters WHERE item_id = ANY($1)", &ids)
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    written += sqlx::query!("DELETE FROM attachments WHERE item_id = ANY($1)", &ids)
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    let mut streams = Vec::new();
    let mut chapters = Vec::new();
    let mut attachments = Vec::new();
    for media in batch {
        let item = media.item.as_uuid();
        streams.extend(media.streams.iter().map(|stream| stream_row(item, stream)));
        chapters.extend(chapter_rows(item, &media.chapters, &kept));
        attachments.extend(
            media
                .attachments
                .iter()
                .map(|attachment| attachment_row(item, attachment)),
        );
    }
    written += sqlx::query!(
        "INSERT INTO media_streams SELECT * FROM jsonb_populate_recordset(NULL::media_streams, $1)",
        Value::Array(streams),
    )
    .execute(&mut **transaction)
    .await?
    .rows_affected();
    written += sqlx::query!(
        "INSERT INTO chapters SELECT * FROM jsonb_populate_recordset(NULL::chapters, $1)",
        Value::Array(chapters),
    )
    .execute(&mut **transaction)
    .await?
    .rows_affected();
    written += sqlx::query!(
        "INSERT INTO attachments SELECT * FROM jsonb_populate_recordset(NULL::attachments, $1)",
        Value::Array(attachments),
    )
    .execute(&mut **transaction)
    .await?
    .rows_affected();
    Ok(written)
}

/// `chapters` of `item` as `chapters` rows; a probe brings no pictures, so
/// a chapter without one keeps the one `kept` at its start.
fn chapter_rows(
    item: Uuid,
    chapters: &[Chapter],
    kept: &HashMap<(Uuid, i64), ChapterImage>,
) -> Vec<Value> {
    let mut rows = Vec::new();
    for (index, chapter) in chapters.iter().enumerate() {
        let image = chapter
            .image
            .as_ref()
            .or_else(|| kept.get(&(item, chapter.start_position_ticks)));
        rows.push(json!({
            "item_id": item,
            "chapter_index": index,
            "start_position_ticks": chapter.start_position_ticks,
            "name": chapter.name,
            "image_path": image.map(|image| &image.path),
            "image_date_modified": image.map(|image| image.date_modified),
        }));
    }
    rows
}

/// A chapter row's picture: any non-empty path, the date .NET's minimum
/// when missing (`ChapterRepository.Map`).
pub(crate) fn chapter_image(
    path: Option<String>,
    date_modified: Option<DateTime<Utc>>,
) -> Option<ChapterImage> {
    let path = path.filter(|path| !path.is_empty())?;
    Some(ChapterImage {
        path,
        date_modified: date_modified.unwrap_or_else(foxden_core::dotnet_date::min_value),
    })
}

/// The stored chapter pictures of `ids`, by item and chapter start.
async fn stored_chapter_images(
    transaction: &mut Transaction<'_, Postgres>,
    ids: &[Uuid],
) -> Result<HashMap<(Uuid, i64), ChapterImage>, Error> {
    let rows = sqlx::query!(
        r#"SELECT item_id, start_position_ticks, image_path AS "image_path!",
                  image_date_modified
           FROM chapters
           WHERE item_id = ANY($1) AND image_path <> ''"#,
        ids,
    )
    .fetch_all(&mut **transaction)
    .await?;
    let mut images = HashMap::new();
    for row in rows {
        images.insert(
            (row.item_id, row.start_position_ticks),
            ChapterImage {
                path: row.image_path,
                date_modified: row
                    .image_date_modified
                    .unwrap_or_else(foxden_core::dotnet_date::min_value),
            },
        );
    }
    Ok(images)
}

/// A `media_streams` row as JSON, keyed by column.
fn stream_row(item: Uuid, stream: &MediaStream) -> Value {
    let audio = &stream.audio;
    let video = &stream.video;
    let dovi = video.dolby_vision;
    let mut row = json!({
        "item_id": item,
        "stream_index": stream.index,
        "stream_type": stream.kind.as_str(),
        "codec": stream.codec,
        "codec_tag": stream.codec_tag,
        "profile": stream.profile,
        "level": stream.level,
        "language": stream.language,
        "title": stream.title,
        "comment": stream.comment,
        "path": stream.path,
        "is_external": stream.is_external,
        "is_default": stream.flags.is_default,
        "is_forced": stream.flags.is_forced,
        "is_hearing_impaired": stream.flags.is_hearing_impaired,
        "bit_rate": stream.bit_rate,
        "channels": audio.channels,
        "channel_layout": audio.channel_layout,
        "sample_rate": audio.sample_rate,
        "width": video.width,
        "height": video.height,
        "aspect_ratio": video.aspect_ratio,
        "is_interlaced": video.is_interlaced,
        "is_anamorphic": video.is_anamorphic,
        "average_frame_rate": video.average_frame_rate,
        "real_frame_rate": video.real_frame_rate,
        "pixel_format": video.pixel_format,
        "bit_depth": stream.bit_depth,
        "ref_frames": video.ref_frames,
        "rotation": video.rotation,
        "time_base": stream.time_base,
        "codec_time_base": stream.codec_time_base,
    });
    let video_columns = json!({
        "nal_length_size": video.nal_length_size,
        "is_avc": video.is_avc,
        "color_primaries": video.color_primaries,
        "color_space": video.color_space,
        "color_transfer": video.color_transfer,
        "color_range": video.color_range,
        "dv_version_major": dovi.map(|dovi| dovi.version_major),
        "dv_version_minor": dovi.map(|dovi| dovi.version_minor),
        "dv_profile": dovi.map(|dovi| dovi.profile),
        "dv_level": dovi.map(|dovi| dovi.level),
        "rpu_present_flag": dovi.map(|dovi| dovi.rpu_present),
        "el_present_flag": dovi.map(|dovi| dovi.el_present),
        "bl_present_flag": dovi.map(|dovi| dovi.bl_present),
        "dv_bl_signal_compatibility_id": dovi.map(|dovi| dovi.bl_signal_compatibility_id),
        "hdr10_plus_present_flag": video.hdr10_plus_present,
    });
    // Two literals: one is past `json!`'s recursion limit.
    if let (Some(row), Value::Object(video_columns)) = (row.as_object_mut(), video_columns) {
        row.extend(video_columns);
    }
    row
}

fn attachment_row(item: Uuid, attachment: &MediaAttachment) -> Value {
    json!({
        "item_id": item,
        "attachment_index": attachment.index,
        "codec": attachment.codec,
        "codec_tag": attachment.codec_tag,
        "comment": attachment.comment,
        "file_name": attachment.file_name,
        "mime_type": attachment.mime_type,
    })
}

/// The stored media of `ids`; an item without rows gets an empty entry.
pub(crate) async fn load_media(
    connection: &mut PgConnection,
    ids: &[ItemId],
) -> Result<HashMap<ItemId, ItemMedia>, Error> {
    let mut media: HashMap<ItemId, ItemMedia> =
        ids.iter().map(|id| (*id, ItemMedia::new(*id))).collect();
    let uuids: Vec<Uuid> = ids.iter().map(|id| id.as_uuid()).collect();
    load_streams(connection, &uuids, &mut media).await?;
    let chapters = sqlx::query!(
        "SELECT item_id, start_position_ticks, name, image_path, image_date_modified
         FROM chapters WHERE item_id = ANY($1) ORDER BY item_id, chapter_index",
        &uuids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in chapters {
        if let Some(entry) = media.get_mut(&ItemId::from_uuid(row.item_id)) {
            let image = chapter_image(row.image_path, row.image_date_modified);
            entry.chapters.push(Chapter {
                start_position_ticks: row.start_position_ticks,
                name: row.name,
                image,
            });
        }
    }
    let attachments = sqlx::query!(
        "SELECT item_id, attachment_index, codec, codec_tag, comment, file_name, mime_type
         FROM attachments WHERE item_id = ANY($1) ORDER BY item_id, attachment_index",
        &uuids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in attachments {
        if let Some(entry) = media.get_mut(&ItemId::from_uuid(row.item_id)) {
            entry.attachments.push(MediaAttachment {
                index: row.attachment_index,
                codec: row.codec,
                codec_tag: row.codec_tag,
                comment: row.comment,
                file_name: row.file_name,
                mime_type: row.mime_type,
            });
        }
    }
    Ok(media)
}

/// A `media_streams` row.
struct StreamRow {
    item_id: Uuid,
    stream_index: i32,
    stream_type: String,
    codec: Option<String>,
    codec_tag: Option<String>,
    profile: Option<String>,
    level: Option<f64>,
    language: Option<String>,
    title: Option<String>,
    comment: Option<String>,
    path: Option<String>,
    is_external: bool,
    is_default: bool,
    is_forced: bool,
    is_hearing_impaired: Option<bool>,
    bit_rate: Option<i32>,
    channels: Option<i32>,
    channel_layout: Option<String>,
    sample_rate: Option<i32>,
    width: Option<i32>,
    height: Option<i32>,
    aspect_ratio: Option<String>,
    is_interlaced: Option<bool>,
    is_anamorphic: Option<bool>,
    average_frame_rate: Option<f32>,
    real_frame_rate: Option<f32>,
    pixel_format: Option<String>,
    bit_depth: Option<i32>,
    ref_frames: Option<i32>,
    rotation: Option<i32>,
    time_base: Option<String>,
    codec_time_base: Option<String>,
    nal_length_size: Option<String>,
    is_avc: Option<bool>,
    color_primaries: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_range: Option<String>,
    dv_version_major: Option<i32>,
    dv_version_minor: Option<i32>,
    dv_profile: Option<i32>,
    dv_level: Option<i32>,
    rpu_present_flag: Option<i32>,
    el_present_flag: Option<i32>,
    bl_present_flag: Option<i32>,
    dv_bl_signal_compatibility_id: Option<i32>,
    hdr10_plus_present_flag: Option<bool>,
}

/// Adds the streams of `ids` to `media`, in index order.
async fn load_streams(
    connection: &mut PgConnection,
    ids: &[Uuid],
    media: &mut HashMap<ItemId, ItemMedia>,
) -> Result<(), Error> {
    let rows = sqlx::query_as!(
        StreamRow,
        "SELECT item_id, stream_index, stream_type, codec, codec_tag, profile, level, language,
             title, comment, path, is_external, is_default, is_forced, is_hearing_impaired,
             bit_rate, channels, channel_layout, sample_rate, width, height, aspect_ratio,
             is_interlaced, is_anamorphic, average_frame_rate, real_frame_rate, pixel_format,
             bit_depth, ref_frames, rotation, time_base, codec_time_base, nal_length_size, is_avc,
             color_primaries, color_space, color_transfer, color_range, dv_version_major,
             dv_version_minor, dv_profile, dv_level, rpu_present_flag, el_present_flag,
             bl_present_flag, dv_bl_signal_compatibility_id, hdr10_plus_present_flag
         FROM media_streams WHERE item_id = ANY($1) ORDER BY item_id, stream_index",
        ids,
    )
    .fetch_all(&mut *connection)
    .await?;
    for row in rows {
        let item = ItemId::from_uuid(row.item_id);
        // The table's check only admits `MediaStreamType` names.
        if let Some(stream) = stream_from_row(row)
            && let Some(entry) = media.get_mut(&item)
        {
            entry.streams.push(stream);
        }
    }
    Ok(())
}

fn stream_from_row(row: StreamRow) -> Option<MediaStream> {
    let kind = row.stream_type.parse::<MediaStreamType>().ok()?;
    let mut stream = MediaStream::new(row.stream_index, kind);
    stream.codec = row.codec;
    stream.codec_tag = row.codec_tag;
    stream.profile = row.profile;
    stream.level = row.level;
    // Jellyfin hands out ISO 639-2/T codes (`ger` is read as `deu`).
    stream.language =
        row.language.map(
            |language| match localization::iso_639_2_t_from_b(&language) {
                Some(code) => code.to_owned(),
                None => language,
            },
        );
    stream.title = row.title;
    stream.comment = row.comment;
    stream.path = row.path;
    stream.is_external = row.is_external;
    stream.flags.is_default = row.is_default;
    stream.flags.is_forced = row.is_forced;
    stream.flags.is_hearing_impaired = row.is_hearing_impaired.unwrap_or_default();
    stream.bit_rate = row.bit_rate;
    stream.bit_depth = row.bit_depth;
    stream.time_base = row.time_base;
    stream.codec_time_base = row.codec_time_base;
    stream.audio.channels = row.channels;
    stream.audio.channel_layout = row.channel_layout;
    stream.audio.sample_rate = row.sample_rate;
    let video = &mut stream.video;
    video.width = row.width;
    video.height = row.height;
    video.aspect_ratio = row.aspect_ratio;
    video.is_interlaced = row.is_interlaced.unwrap_or_default();
    video.is_anamorphic = row.is_anamorphic;
    video.average_frame_rate = row.average_frame_rate;
    video.real_frame_rate = row.real_frame_rate;
    video.pixel_format = row.pixel_format;
    video.ref_frames = row.ref_frames;
    video.rotation = row.rotation;
    video.nal_length_size = row.nal_length_size;
    video.is_avc = row.is_avc;
    video.color_primaries = row.color_primaries;
    video.color_space = row.color_space;
    video.color_transfer = row.color_transfer;
    video.color_range = row.color_range;
    video.hdr10_plus_present = row.hdr10_plus_present_flag;
    video.dolby_vision = row.dv_profile.map(|profile| DolbyVisionConfig {
        version_major: row.dv_version_major.unwrap_or_default(),
        version_minor: row.dv_version_minor.unwrap_or_default(),
        profile,
        level: row.dv_level.unwrap_or_default(),
        rpu_present: row.rpu_present_flag.unwrap_or_default(),
        el_present: row.el_present_flag.unwrap_or_default(),
        bl_present: row.bl_present_flag.unwrap_or_default(),
        bl_signal_compatibility_id: row.dv_bl_signal_compatibility_id.unwrap_or_default(),
    });
    Some(stream)
}
