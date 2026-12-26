//! The media parts of a page of DTOs (`MediaSources`, `MediaStreams`,
//! `Chapters`, `Trickplay`), loaded with one query for the page's playable
//! items and their other versions (and two to find a page of videos'
//! versions, one for the user's remembered tracks, one for trickplay).

use std::collections::BTreeMap;
use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MediaAttachment;
use foxden_core::MediaType;
use foxden_core::PermissionKind;
use foxden_core::TrickplayInfo;
use foxden_core::UserItemData;
use foxden_db::ItemMedia;
use foxden_db::LibraryTrackDefaults;
use foxden_db::UserDetails;
use foxden_media::MediaProtocol;
use foxden_media::MediaSource;
use foxden_media::media_stream_selector::SubtitleMode;
use foxden_media::static_media_source;
use foxden_media::static_media_source::PlaybackPermissions;
use foxden_media::static_media_source::SourceItem;
use foxden_media::static_media_source::TrackPreferences;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::MediaSourceInfo;
use foxden_model::generated::objects::TrickplayInfoDto;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::dto::media_source_dto;

/// The stored media of a page's playable items.
#[derive(Debug, Default)]
pub struct MediaBatch {
    media: HashMap<ItemId, ItemMedia>,
    /// The other versions of the playable items, by owner, in the order
    /// their sources follow the main one's (ADR 0080).
    versions: HashMap<ItemId, Vec<Item>>,
    /// The user's data for those items, by user data key.
    user_data: HashMap<String, UserItemData>,
    ui_culture: String,
    /// Trickplay sets by item, when asked for.
    trickplay: HashMap<ItemId, Vec<TrickplayInfo>>,
    /// The user's audio and subtitle defaults by library (P23.8n).
    library_defaults: HashMap<ItemId, LibraryTrackDefaults>,
}

/// Items with media sources (`IHasMediaSources`): playable files.
#[must_use]
pub fn has_media_sources(item: &Item) -> bool {
    !item.is_folder && matches!(item.media_type, Some(MediaType::Video | MediaType::Audio))
}

impl MediaBatch {
    /// Whether `options` ask for anything this batch fills.
    #[must_use]
    pub fn wanted(options: &DtoOptions) -> bool {
        [
            ItemFields::MediaSources,
            ItemFields::MediaStreams,
            ItemFields::Chapters,
            ItemFields::Trickplay,
        ]
        .into_iter()
        .any(|field| options.contains_field(field))
    }

    /// Loads the media of `items` with media sources, and `user`'s data
    /// for them.
    ///
    /// # Errors
    /// A query fails.
    pub async fn load(
        state: &AppState,
        items: &[Item],
        user: Option<&UserDetails>,
    ) -> Result<Self, ApiError> {
        Self::load_with(state, items, user, None).await
    }

    /// [`Self::load`] taking `user`'s data from `known` (by user data key,
    /// holding every item's stored data, as a page's `UserDataBatch`
    /// loaded them) instead of reading it again.
    ///
    /// # Errors
    /// A query fails.
    pub async fn load_with(
        state: &AppState,
        items: &[Item],
        user: Option<&UserDetails>,
        known: Option<&HashMap<String, UserItemData>>,
    ) -> Result<Self, ApiError> {
        let playable: Vec<&Item> = items
            .iter()
            .filter(|item| has_media_sources(item))
            .collect();
        let ui_culture = state.config.server().ui_culture.clone();
        if playable.is_empty() {
            return Ok(Self {
                ui_culture,
                ..Self::default()
            });
        }
        let mut ids: Vec<ItemId> = playable.iter().map(|item| item.id).collect();
        let videos: Vec<ItemId> = playable
            .iter()
            .filter(|item| item.media_type == Some(MediaType::Video))
            .map(|item| item.id)
            .collect();
        let versions = if videos.is_empty() {
            HashMap::new()
        } else {
            versions_by_owner(state.database.items().versions_of(&videos).await?)
        };
        ids.extend(versions.values().flatten().map(|version| version.id));
        let media = state.database.items().media_of(&ids).await?;
        let mut user_data = HashMap::new();
        let mut library_defaults = HashMap::new();
        if let Some(user) = user {
            if let Some(known) = known {
                for item in &playable {
                    if let Some(data) = known.get(&item.user_data_key) {
                        user_data.insert(item.user_data_key.clone(), data.clone());
                    }
                }
            } else {
                let keys: Vec<String> = playable
                    .iter()
                    .map(|item| item.user_data_key.clone())
                    .collect();
                for data in state.database.user_data().get_many(user.id, &keys).await? {
                    user_data.insert(data.key.clone(), data);
                }
            }
            if state.config.extensions().library_track_defaults {
                let stored = state
                    .database
                    .library_track_defaults()
                    .of_user(user.id)
                    .await?;
                for defaults in stored {
                    library_defaults.insert(defaults.library_id, defaults);
                }
            }
        }
        Ok(Self {
            media,
            versions,
            user_data,
            ui_culture,
            trickplay: HashMap::new(),
            library_defaults,
        })
    }

    /// Loads the trickplay sets of `items`' videos (the `Trickplay`
    /// field).
    ///
    /// # Errors
    /// The query fails.
    pub async fn load_trickplay(
        &mut self,
        state: &AppState,
        items: &[Item],
    ) -> Result<(), ApiError> {
        let videos: Vec<ItemId> = items
            .iter()
            .filter(|item| has_media_sources(item) && item.media_type == Some(MediaType::Video))
            .flat_map(|item| self.source_items(item))
            .map(|item| item.id)
            .collect();
        if videos.is_empty() {
            return Ok(());
        }
        for info in state.database.trickplay().of_items(&videos).await? {
            self.trickplay.entry(info.item_id).or_default().push(info);
        }
        Ok(())
    }

    /// The items whose files are `item`'s media sources: itself, then its
    /// other versions (ADR 0080), the main file first as Denkeeper keeps
    /// it.
    #[must_use]
    pub fn source_items<'a>(&'a self, item: &'a Item) -> Vec<&'a Item> {
        let mut items = vec![item];
        items.extend(self.versions.get(&item.id).into_iter().flatten());
        items
    }

    /// The item whose file is `item`'s source `source_id` (`item` itself
    /// for its own source or an unknown id).
    #[must_use]
    pub fn source_item<'a>(&'a self, item: &'a Item, source_id: &str) -> &'a Item {
        let Ok(id) = Uuid::parse_str(source_id) else {
            return item;
        };
        self.versions
            .get(&item.id)
            .into_iter()
            .flatten()
            .find(|version| version.id.as_uuid() == id)
            .unwrap_or(item)
    }

    /// `item`'s media sources (its own, then its versions'), with
    /// `user`'s preferences and permissions.
    #[must_use]
    pub fn media_sources(&self, item: &Item, user: Option<&UserDetails>) -> Vec<MediaSource> {
        if !has_media_sources(item) {
            return Vec::new();
        }
        self.source_items(item)
            .into_iter()
            .map(|file| self.media_source(item, file, user))
            .collect()
    }

    /// The source of `file_item` (`item` or one of its versions), with
    /// the user's preferences and permissions for `item`.
    fn media_source(
        &self,
        item: &Item,
        file_item: &Item,
        user: Option<&UserDetails>,
    ) -> MediaSource {
        let media = self.media.get(&file_item.id);
        let file = file_item.file.as_ref();
        let source_item = SourceItem {
            id: file_item.id,
            path: file_item.path.as_deref(),
            container: file.and_then(|file| file.container.as_deref()),
            size: file.and_then(|file| file.size),
            run_time_ticks: file_item.run_time_ticks,
            total_bitrate: file.and_then(|file| file.total_bitrate),
            peak_bitrate: file.and_then(|file| file.peak_bitrate),
            is_video: item.media_type == Some(MediaType::Video),
            timestamp: file.and_then(|file| file.timestamp),
            streams: media.map_or(&[], |media| media.streams.as_slice()),
        };
        let mut source = static_media_source::media_source(&source_item);
        if source.protocol == MediaProtocol::File {
            source.etag = Some(media_source_dto::etag(file_item));
        }
        if let Some(user) = user {
            let saved = self.user_data.get(&item.user_data_key);
            let defaults = item
                .links
                .top_parent_id
                .and_then(|library| self.library_defaults.get(&library));
            let preferences = track_preferences(user, defaults, saved);
            let permissions = PlaybackPermissions {
                audio_transcoding: user
                    .has_permission(PermissionKind::EnableAudioPlaybackTranscoding),
                video_transcoding: user
                    .has_permission(PermissionKind::EnableVideoPlaybackTranscoding),
                remuxing: user.has_permission(PermissionKind::EnablePlaybackRemuxing),
            };
            static_media_source::apply_user(
                &mut source,
                item.media_type == Some(MediaType::Video),
                item.media_type == Some(MediaType::Audio),
                &preferences,
                permissions,
            );
        }
        source
    }

    /// The attachments stored for `item`.
    #[must_use]
    pub fn attachments(&self, item: &Item) -> &[MediaAttachment] {
        self.media
            .get(&item.id)
            .map_or(&[][..], |media| media.attachments.as_slice())
    }

    /// The server's UI culture (for stream labels).
    #[must_use]
    pub fn ui_culture(&self) -> &str {
        &self.ui_culture
    }

    /// Fills the requested `MediaSources`, `MediaStreams`, `Chapters` and
    /// `Trickplay`.
    pub fn add_fields(
        &self,
        dto: &mut BaseItemDto,
        item: &Item,
        options: &DtoOptions,
        user: Option<&UserDetails>,
    ) {
        let sources = self.media_sources(item, user);
        let Some(source) = sources.first() else {
            return;
        };
        let media = self.media.get(&item.id);
        if options.contains_field(ItemFields::MediaSources) {
            let mut infos = Vec::with_capacity(sources.len());
            for source in &sources {
                let file_item = self.source_item(item, &source.id);
                let mut info = media_source_dto::media_source_info(
                    source,
                    file_item,
                    self.attachments(file_item),
                    &self.ui_culture,
                );
                normalize_container(&mut info);
                infos.push(info);
            }
            dto.media_sources = Some(infos);
        }
        if options.contains_field(ItemFields::MediaStreams) {
            dto.media_streams = Some(media_source_dto::media_streams(source, &self.ui_culture));
        }
        if options.contains_field(ItemFields::Chapters) && item.media_type == Some(MediaType::Video)
        {
            let chapters = media.map_or(&[][..], |media| media.chapters.as_slice());
            dto.chapters = Some(
                chapters
                    .iter()
                    .map(|chapter| media_source_dto::chapter_info(item, chapter))
                    .collect(),
            );
        }
        if options.contains_field(ItemFields::Trickplay)
            && item.media_type == Some(MediaType::Video)
        {
            dto.trickplay = Some(self.trickplay_manifest(&sources));
        }
    }

    /// `GetTrickplayManifest`: the sets of each local source with a GUID
    /// id, by source id then width (empty without any).
    fn trickplay_manifest(
        &self,
        sources: &[MediaSource],
    ) -> BTreeMap<String, BTreeMap<String, TrickplayInfoDto>> {
        let mut manifest = BTreeMap::new();
        for source in sources {
            let Ok(id) = Uuid::parse_str(&source.id) else {
                continue;
            };
            if source.protocol != MediaProtocol::File {
                continue;
            }
            let Some(infos) = self.trickplay.get(&ItemId::from_uuid(id)) else {
                continue;
            };
            let mut widths = BTreeMap::new();
            for info in infos {
                widths.insert(info.width.to_string(), trickplay_info_dto(info));
            }
            manifest.insert(source.id.clone(), widths);
        }
        manifest
    }
}

/// `versions` (by owner and path) grouped by owner, the widest first
/// (Jellyfin's order among versions), then by path.
fn versions_by_owner(versions: Vec<Item>) -> HashMap<ItemId, Vec<Item>> {
    let mut grouped: HashMap<ItemId, Vec<Item>> = HashMap::new();
    for version in versions {
        if let Some(owner) = version.links.owner_id {
            grouped.entry(owner).or_default().push(version);
        }
    }
    for group in grouped.values_mut() {
        group.sort_by_key(|version| {
            std::cmp::Reverse(version.file.as_ref().and_then(|file| file.width))
        });
    }
    grouped
}

/// `TrickplayInfoDto(info)`.
const fn trickplay_info_dto(info: &TrickplayInfo) -> TrickplayInfoDto {
    TrickplayInfoDto {
        bandwidth: info.bandwidth,
        height: info.height,
        interval: info.interval,
        thumbnail_count: info.thumbnail_count,
        tile_height: info.tile_height,
        tile_width: info.tile_width,
        width: info.width,
    }
}

/// The user's track preferences, their defaults for the item's library
/// before them (P23.8n), and their remembered tracks for the item.
fn track_preferences<'a>(
    user: &'a UserDetails,
    library: Option<&'a LibraryTrackDefaults>,
    saved: Option<&UserItemData>,
) -> TrackPreferences<'a> {
    let audio_language = library
        .and_then(|defaults| defaults.audio_language.as_deref())
        .or(user.audio_language_preference.as_deref());
    let subtitle_language = library
        .and_then(|defaults| defaults.subtitle_language.as_deref())
        .or(user.subtitle_language_preference.as_deref());
    let subtitle_mode = library
        .and_then(|defaults| defaults.subtitle_mode.as_deref())
        .unwrap_or(&user.subtitle_mode);
    TrackPreferences {
        audio_language,
        play_default_audio_track: user.play_default_audio_track,
        remember_audio_selections: user.remember_audio_selections,
        subtitle_language,
        subtitle_mode: SubtitleMode::from_name(subtitle_mode).unwrap_or(SubtitleMode::Default),
        remember_subtitle_selections: user.remember_subtitle_selections,
        saved_audio_index: saved.and_then(|data| data.audio_stream_index),
        saved_subtitle_index: saved.and_then(|data| data.subtitle_stream_index),
    }
}

/// `NormalizeMediaSourceContainers`: a list of containers ("mov,mp4")
/// becomes the file's extension when listed, else the first.
fn normalize_container(info: &mut MediaSourceInfo) {
    let Some(container) = info
        .container
        .as_deref()
        .filter(|container| container.contains(','))
    else {
        return;
    };
    let containers: Vec<&str> = container.split(',').collect();
    let extension = info
        .path
        .as_deref()
        .and_then(|path| path.rsplit(['/', '\\']).next())
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension)
        .filter(|extension| {
            containers
                .iter()
                .any(|listed| listed.eq_ignore_ascii_case(extension))
        });
    info.container = Some(extension.unwrap_or(containers[0]).to_owned());
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::MediaSourceInfo;

    #[test]
    fn container_lists() {
        let normalized = |container: &str, path: Option<&str>| {
            let mut info = MediaSourceInfo {
                container: Some(container.to_owned()),
                path: path.map(str::to_owned),
                ..MediaSourceInfo::default()
            };
            super::normalize_container(&mut info);
            info.container
        };
        assert_eq!(
            normalized("mov,mp4,m4a", Some("/a/b.MP4")).as_deref(),
            Some("MP4")
        );
        assert_eq!(
            normalized("mov,mp4,m4a", Some("/a/b.avi")).as_deref(),
            Some("mov")
        );
        assert_eq!(normalized("mov,mp4", None).as_deref(), Some("mov"));
        assert_eq!(normalized("mkv", Some("/a/b.avi")).as_deref(), Some("mkv"));
    }
}
