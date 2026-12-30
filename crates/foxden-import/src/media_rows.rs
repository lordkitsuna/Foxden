//! `MediaRows`: what Jellyfin learnt from probing and analysing the
//! files: `MediaStreamInfos`, `Chapters` and `AttachmentStreamInfos` as
//! `ItemMedia`, `KeyframeData` as `ItemKeyframes`, and `MediaSegments`
//! and `TrickplayInfos` as rows. Kept only for imported items.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::AudioFields;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::KeyframeData;
use foxden_core::MediaAttachment;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::ServerPaths;
use foxden_core::StreamFlags;
use foxden_core::VideoFields;
use foxden_db::CopyRows;
use foxden_db::CopyValue;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use rusqlite::Row;

use crate::file_copy::FileCopy;
use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::jellyfin_source::JellyfinSource;
use crate::path_map::PathMap;
use crate::source_values;

/// `MediaStreamType` by stored integer.
const STREAM_TYPES: &[&str] = &[
    "Audio",
    "Video",
    "Subtitle",
    "EmbeddedImage",
    "Data",
    "Lyric",
];

/// `MediaSegmentType` by stored integer.
const SEGMENT_TYPES: &[&str] = &[
    "Unknown",
    "Commercial",
    "Preview",
    "Recap",
    "Outro",
    "Intro",
];

/// The media rows of the imported items.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MediaRows {
    pub media: Vec<ItemMedia>,
    pub keyframes: Vec<ItemKeyframes>,
    pub segments: CopyRows,
    pub trickplay: CopyRows,
    /// Chapter pictures in Jellyfin's metadata folder, copied into ours.
    pub files: Vec<FileCopy>,
    /// What could not be imported.
    pub notes: Vec<String>,
}

impl MediaRows {
    /// Reads the media rows of the items in `imported`, stream paths
    /// mapped through `target`, chapter pictures copied below
    /// `metadata` (ours) and named for the items' dates (`modified`, by
    /// our id).
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(
        source: &JellyfinSource,
        target: &PathMap,
        metadata: &Path,
        imported: &ItemIds,
        modified: &HashMap<ItemId, DateTime<Utc>>,
    ) -> Result<Self, ImportError> {
        let mut media: BTreeMap<ItemId, ItemMedia> = BTreeMap::new();
        read_streams(source, target, imported, &mut media)?;
        let chapter_items = ChapterItems {
            imported,
            modified,
            metadata,
        };
        let pictures = read_chapters(source, &chapter_items, &mut media)?;
        read_attachments(source, imported, &mut media)?;
        let mut notes = Vec::new();
        if pictures.missing > 0 {
            notes.push(format!(
                "chapter images missing from Jellyfin's folders: {} \
                 (taken again where the library extracts them)",
                pictures.missing
            ));
        }
        Ok(Self {
            media: media.into_values().collect(),
            keyframes: read_keyframes(source, imported)?,
            segments: read_segments(source, imported)?,
            trickplay: read_trickplay(source, imported)?,
            files: pictures.files,
            notes,
        })
    }
}

/// A `MediaStreamInfos` row.
struct SourceStream {
    item_id: String,
    index: i64,
    stream_type: i64,
    codec: Option<String>,
    codec_tag: Option<String>,
    profile: Option<String>,
    level: Option<f64>,
    language: Option<String>,
    title: Option<String>,
    comment: Option<String>,
    time_base: Option<String>,
    codec_time_base: Option<String>,
    bit_rate: Option<i64>,
    bit_depth: Option<i64>,
    is_external: bool,
    path: Option<String>,
    flags: StreamFlags,
    audio: SourceAudio,
    video: VideoFields,
}

/// The audio columns.
struct SourceAudio {
    channels: Option<i64>,
    sample_rate: Option<i64>,
    channel_layout: Option<String>,
}

impl SourceStream {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        // Nullable since `FixMediaStreams2`; Jellyfin reads null as false.
        let is_hearing_impaired: Option<bool> = row.get("IsHearingImpaired")?;
        Ok(Self {
            item_id: row.get("ItemId")?,
            index: row.get("StreamIndex")?,
            stream_type: row.get("StreamType")?,
            codec: row.get("Codec")?,
            codec_tag: row.get("CodecTag")?,
            profile: row.get("Profile")?,
            level: row.get("Level")?,
            language: row.get("Language")?,
            title: row.get("Title")?,
            comment: row.get("Comment")?,
            time_base: row.get("TimeBase")?,
            codec_time_base: row.get("CodecTimeBase")?,
            bit_rate: row.get("BitRate")?,
            bit_depth: row.get("BitDepth")?,
            is_external: row.get("IsExternal")?,
            path: row.get("Path")?,
            flags: StreamFlags {
                is_default: row.get("IsDefault")?,
                is_forced: row.get("IsForced")?,
                is_hearing_impaired: is_hearing_impaired.unwrap_or(false),
            },
            audio: SourceAudio {
                channels: row.get("Channels")?,
                sample_rate: row.get("SampleRate")?,
                channel_layout: row.get("ChannelLayout")?,
            },
            video: read_video(row)?,
        })
    }

    fn to_stream(&self, target: &PathMap) -> Result<MediaStream, ImportError> {
        let kind = source_values::enum_name("MediaStreamType", STREAM_TYPES, self.stream_type)?;
        let kind: MediaStreamType = kind.parse().map_err(|_| {
            ImportError::Unsupported(format!("the stream type {kind} is not known"))
        })?;
        Ok(MediaStream {
            index: source_values::narrow(Some(self.index)).unwrap_or_default(),
            kind,
            codec: self.codec.clone(),
            codec_tag: self.codec_tag.clone(),
            profile: self.profile.clone(),
            level: self.level,
            language: self.language.clone(),
            title: self.title.clone(),
            comment: self.comment.clone(),
            time_base: self.time_base.clone(),
            codec_time_base: self.codec_time_base.clone(),
            bit_rate: source_values::narrow(self.bit_rate),
            bit_depth: source_values::narrow(self.bit_depth),
            is_external: self.is_external,
            path: self
                .path
                .as_deref()
                .map(|path| target.map(path).to_string_lossy().into_owned()),
            flags: self.flags,
            audio: AudioFields {
                channels: source_values::narrow(self.audio.channels),
                sample_rate: source_values::narrow(self.audio.sample_rate),
                channel_layout: self.audio.channel_layout.clone(),
            },
            video: self.video.clone(),
        })
    }
}

/// The video columns, with the Dolby Vision configuration when the
/// stream has a profile.
fn read_video(row: &Row<'_>) -> rusqlite::Result<VideoFields> {
    let number = |name: &str| -> rusqlite::Result<Option<i32>> {
        let value: Option<i64> = row.get(name)?;
        Ok(source_values::narrow(value))
    };
    let profile = number("DvProfile")?;
    let dolby_vision = match profile {
        Some(profile) => Some(DolbyVisionConfig {
            version_major: number("DvVersionMajor")?.unwrap_or_default(),
            version_minor: number("DvVersionMinor")?.unwrap_or_default(),
            profile,
            level: number("DvLevel")?.unwrap_or_default(),
            rpu_present: number("RpuPresentFlag")?.unwrap_or_default(),
            el_present: number("ElPresentFlag")?.unwrap_or_default(),
            bl_present: number("BlPresentFlag")?.unwrap_or_default(),
            bl_signal_compatibility_id: number("DvBlSignalCompatibilityId")?.unwrap_or_default(),
        }),
        None => None,
    };
    let is_interlaced: Option<bool> = row.get("IsInterlaced")?;
    Ok(VideoFields {
        width: number("Width")?,
        height: number("Height")?,
        aspect_ratio: row.get("AspectRatio")?,
        is_anamorphic: row.get("IsAnamorphic")?,
        is_interlaced: is_interlaced.unwrap_or(false),
        average_frame_rate: source_values::narrow_float(row.get("AverageFrameRate")?),
        real_frame_rate: source_values::narrow_float(row.get("RealFrameRate")?),
        pixel_format: row.get("PixelFormat")?,
        ref_frames: number("RefFrames")?,
        is_avc: row.get("IsAvc")?,
        nal_length_size: row.get("NalLengthSize")?,
        color_range: None,
        color_space: row.get("ColorSpace")?,
        color_transfer: row.get("ColorTransfer")?,
        color_primaries: row.get("ColorPrimaries")?,
        rotation: number("Rotation")?,
        dolby_vision,
        hdr10_plus_present: row.get("Hdr10PlusPresentFlag")?,
    })
}

fn read_streams(
    source: &JellyfinSource,
    target: &PathMap,
    imported: &ItemIds,
    media: &mut BTreeMap<ItemId, ItemMedia>,
) -> Result<(), ImportError> {
    let stored = source_values::rows(
        source.connection(),
        "reading media streams",
        "SELECT * FROM MediaStreamInfos ORDER BY ItemId, StreamIndex",
        SourceStream::read,
    )?;
    for stream in stored {
        let Some(item) = imported.get_stored(&stream.item_id)? else {
            continue;
        };
        let converted = stream.to_stream(target)?;
        media
            .entry(item)
            .or_insert_with(|| ItemMedia::new(item))
            .streams
            .push(converted);
    }
    Ok(())
}

/// The chapter pictures to copy, and how many were not found.
#[derive(Default)]
struct ChapterPictures {
    files: Vec<FileCopy>,
    missing: usize,
}

impl ChapterPictures {
    /// The picture a chapter row names (`stored`), queued for copying
    /// into `folder` (named as [`chapter_picture_name`] says) when it is
    /// one of Jellyfin's own (never a file elsewhere a row names) and on
    /// disk; counted as missing otherwise.
    fn take(
        &mut self,
        source: &JellyfinSource,
        folder: PathBuf,
        stored: &StoredPicture<'_>,
    ) -> Result<Option<ChapterImage>, ImportError> {
        let Some(stored_path) = stored.path.filter(|path| !path.is_empty()) else {
            return Ok(None);
        };
        let from = source.paths().map(stored_path);
        let own = source.folders().holds(&from);
        let name = match from.file_name() {
            Some(name) if own && from.is_file() => {
                chapter_picture_name(name, stored.item_modified, stored.start)
            }
            _ => {
                self.missing += 1;
                return Ok(None);
            }
        };
        let to = folder.join(name);
        let image = ChapterImage {
            path: to.to_string_lossy().into_owned(),
            date_modified: source_values::optional_time(stored.date_modified)?
                .unwrap_or_else(foxden_core::dotnet_date::min_value),
        };
        self.files.push(FileCopy { from, to });
        Ok(Some(image))
    }
}

/// A chapter row's picture as stored, with what names it here.
struct StoredPicture<'a> {
    path: Option<&'a str>,
    date_modified: Option<&'a str>,
    /// The chapter's start, in ticks.
    start: i64,
    /// The item's `DateModified` as Jellyfin stored it (100 ns).
    item_modified: Option<DateTime<Utc>>,
}

/// The name a chapter picture is copied under. Jellyfin names it
/// `{DateModified ticks}_{start}.jpg` (`GetChapterImagePath`) with the
/// date's 100 ns ticks, but dates are kept in microseconds here, so the
/// chapter task looks for those ticks rounded down to ten
/// (`chapter_image_refresh`): a picture named for the item's date is
/// renamed to match, any other (taken for an older file) keeps its name
/// and is taken again.
fn chapter_picture_name(
    stored: &OsStr,
    item_modified: Option<DateTime<Utc>>,
    start: i64,
) -> OsString {
    let Some(modified) = item_modified else {
        return stored.to_owned();
    };
    let ticks = foxden_core::dotnet_date::ticks(modified);
    let jellyfin = format!("{ticks}_{start}.jpg");
    if !stored
        .to_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(&jellyfin))
    {
        return stored.to_owned();
    }
    let ours = ticks - ticks.rem_euclid(10);
    OsString::from(format!("{ours}_{start}.jpg"))
}

/// Which chapters are imported and where their pictures go.
struct ChapterItems<'a> {
    imported: &'a ItemIds,
    /// Each imported item's `DateModified`, by our id.
    modified: &'a HashMap<ItemId, DateTime<Utc>>,
    /// Our metadata folder.
    metadata: &'a Path,
}

/// Reads the chapters; a picture found in Jellyfin's folders is copied
/// into the item's chapters folder below our metadata folder under the
/// name a refresh here finds again ([`chapter_picture_name`]), others
/// are left to be taken again.
fn read_chapters(
    source: &JellyfinSource,
    items: &ChapterItems<'_>,
    media: &mut BTreeMap<ItemId, ItemMedia>,
) -> Result<ChapterPictures, ImportError> {
    struct SourceChapter {
        item_id: String,
        start: i64,
        name: Option<String>,
        image_path: Option<String>,
        image_date_modified: Option<String>,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading chapters",
        "SELECT ItemId, StartPositionTicks, Name, ImagePath, ImageDateModified
         FROM Chapters ORDER BY ItemId, ChapterIndex",
        |row| {
            Ok(SourceChapter {
                item_id: row.get("ItemId")?,
                start: row.get("StartPositionTicks")?,
                name: row.get("Name")?,
                image_path: row.get("ImagePath")?,
                image_date_modified: row.get("ImageDateModified")?,
            })
        },
    )?;
    let mut pictures = ChapterPictures::default();
    for chapter in stored {
        let Some(item) = items.imported.get_stored(&chapter.item_id)? else {
            continue;
        };
        let image = pictures.take(
            source,
            ServerPaths::chapter_images_dir(items.metadata, item),
            &StoredPicture {
                path: chapter.image_path.as_deref(),
                date_modified: chapter.image_date_modified.as_deref(),
                start: chapter.start,
                item_modified: items.modified.get(&item).copied(),
            },
        )?;
        media
            .entry(item)
            .or_insert_with(|| ItemMedia::new(item))
            .chapters
            .push(Chapter {
                start_position_ticks: chapter.start,
                name: chapter.name,
                image,
            });
    }
    Ok(pictures)
}

fn read_attachments(
    source: &JellyfinSource,
    imported: &ItemIds,
    media: &mut BTreeMap<ItemId, ItemMedia>,
) -> Result<(), ImportError> {
    struct SourceAttachment {
        item_id: String,
        attachment: MediaAttachment,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading attachments",
        r#"SELECT ItemId, "Index", Codec, CodecTag, Comment, Filename, MimeType
           FROM AttachmentStreamInfos ORDER BY ItemId, "Index""#,
        |row| {
            let index: i64 = row.get("Index")?;
            Ok(SourceAttachment {
                item_id: row.get("ItemId")?,
                attachment: MediaAttachment {
                    index: source_values::narrow(Some(index)).unwrap_or_default(),
                    codec: row.get("Codec")?,
                    codec_tag: row.get("CodecTag")?,
                    comment: row.get("Comment")?,
                    file_name: row.get("Filename")?,
                    mime_type: row.get("MimeType")?,
                },
            })
        },
    )?;
    for entry in stored {
        let Some(item) = imported.get_stored(&entry.item_id)? else {
            continue;
        };
        media
            .entry(item)
            .or_insert_with(|| ItemMedia::new(item))
            .attachments
            .push(entry.attachment);
    }
    Ok(())
}

/// `KeyframeData`: the ticks are a JSON array (EF's primitive collection).
fn read_keyframes(
    source: &JellyfinSource,
    imported: &ItemIds,
) -> Result<Vec<ItemKeyframes>, ImportError> {
    struct SourceKeyframes {
        item_id: String,
        total_duration: i64,
        ticks: Option<String>,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading keyframes",
        "SELECT ItemId, TotalDuration, KeyframeTicks FROM KeyframeData",
        |row| {
            Ok(SourceKeyframes {
                item_id: row.get("ItemId")?,
                total_duration: row.get("TotalDuration")?,
                ticks: row.get("KeyframeTicks")?,
            })
        },
    )?;
    let mut keyframes = Vec::new();
    for entry in stored {
        let Some(item) = imported.get_stored(&entry.item_id)? else {
            continue;
        };
        let ticks: Vec<i64> = match entry.ticks.as_deref() {
            Some(text) => serde_json::from_str(text).map_err(|error| {
                ImportError::Unsupported(format!("keyframes of {item} are not a list: {error}"))
            })?,
            None => Vec::new(),
        };
        keyframes.push(ItemKeyframes {
            item,
            keyframes: Some(KeyframeData {
                total_duration_ticks: entry.total_duration,
                keyframe_ticks: ticks,
            }),
        });
    }
    Ok(keyframes)
}

fn read_segments(source: &JellyfinSource, imported: &ItemIds) -> Result<CopyRows, ImportError> {
    struct Segment {
        id: String,
        item_id: String,
        segment_type: i64,
        start: i64,
        end: i64,
        provider: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading media segments",
        "SELECT Id, ItemId, Type, StartTicks, EndTicks, SegmentProviderId FROM MediaSegments",
        |row| {
            Ok(Segment {
                id: row.get("Id")?,
                item_id: row.get("ItemId")?,
                segment_type: row.get("Type")?,
                start: row.get("StartTicks")?,
                end: row.get("EndTicks")?,
                provider: row.get("SegmentProviderId")?,
            })
        },
    )?;
    let mut rows = CopyRows::new(
        "media_segments",
        &[
            "id",
            "item_id",
            "segment_type",
            "start_ticks",
            "end_ticks",
            "segment_provider_id",
        ],
    );
    for segment in &stored {
        let Some(item) = imported.get_stored(&segment.item_id)? else {
            continue;
        };
        let kind =
            source_values::enum_name("MediaSegmentType", SEGMENT_TYPES, segment.segment_type)?;
        rows.push(&[
            CopyValue::Uuid(source_values::guid(&segment.id)?),
            CopyValue::Uuid(item.as_uuid()),
            CopyValue::Text(kind),
            CopyValue::Integer(segment.start),
            CopyValue::Integer(segment.end),
            CopyValue::Text(&segment.provider),
        ]);
    }
    Ok(rows)
}

fn read_trickplay(source: &JellyfinSource, imported: &ItemIds) -> Result<CopyRows, ImportError> {
    struct Trickplay {
        item_id: String,
        width: i64,
        height: i64,
        tile_width: i64,
        tile_height: i64,
        thumbnail_count: i64,
        interval: i64,
        bandwidth: i64,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading trickplay infos",
        "SELECT * FROM TrickplayInfos",
        |row| {
            Ok(Trickplay {
                item_id: row.get("ItemId")?,
                width: row.get("Width")?,
                height: row.get("Height")?,
                tile_width: row.get("TileWidth")?,
                tile_height: row.get("TileHeight")?,
                thumbnail_count: row.get("ThumbnailCount")?,
                interval: row.get("Interval")?,
                bandwidth: row.get("Bandwidth")?,
            })
        },
    )?;
    let mut rows = CopyRows::new(
        "trickplay_infos",
        &[
            "item_id",
            "width",
            "height",
            "tile_width",
            "tile_height",
            "thumbnail_count",
            "interval",
            "bandwidth",
        ],
    );
    for entry in &stored {
        let Some(item) = imported.get_stored(&entry.item_id)? else {
            continue;
        };
        rows.push(&[
            CopyValue::Uuid(item.as_uuid()),
            CopyValue::Integer(entry.width),
            CopyValue::Integer(entry.height),
            CopyValue::Integer(entry.tile_width),
            CopyValue::Integer(entry.tile_height),
            CopyValue::Integer(entry.thumbnail_count),
            CopyValue::Integer(entry.interval),
            CopyValue::Integer(entry.bandwidth),
        ]);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture Jellyfin named for the item's date (100 ns ticks) takes
    /// the name the chapter task looks for here (microseconds); one named
    /// for another date keeps its name.
    #[test]
    fn chapter_pictures_are_named_as_the_chapter_task_looks_for_them() {
        let modified = source_values::time("2026-12-09 21:39:57.4071164").expect("a date");
        let ticks = foxden_core::dotnet_date::ticks(modified);
        assert_eq!(ticks % 10, 4, "the 100 ns digit is kept by Jellyfin");
        let jellyfin = OsString::from(format!("{ticks}_50000000.jpg"));
        assert_eq!(
            chapter_picture_name(&jellyfin, Some(modified), 50_000_000),
            OsString::from(format!("{}_50000000.jpg", ticks - 4)),
            "renamed for the stored microseconds"
        );
        let stale = OsStr::new("638000000000000000_50000000.jpg");
        assert_eq!(
            chapter_picture_name(stale, Some(modified), 50_000_000),
            stale.to_owned(),
            "an older file's picture keeps its name"
        );
        assert_eq!(
            chapter_picture_name(&jellyfin, None, 50_000_000),
            jellyfin,
            "no date, no new name"
        );
    }
}
