//! User data keys and presentation keys, per item kind, as Jellyfin's
//! `GetUserDataKeys` and `CreatePresentationUniqueKey` overrides compute
//! them. An item's stored user data key is the first of its keys.

use crate::ExtraType;
use crate::ItemId;
use crate::MetadataProvider;
use crate::ProviderIds;
use crate::dotnet_text;

/// `BaseItem.GetUserDataKeys`: the id with dashes (`Guid.ToString()`).
#[must_use]
pub fn base_user_data_keys(id: ItemId) -> Vec<String> {
    vec![id.as_uuid().hyphenated().to_string()]
}

/// `Video.GetUserDataKeys` (movies, music videos, plain videos and video
/// extras; not episodes): the TMDb and IMDb ids first, or for an extra
/// keys derived from them.
#[must_use]
pub fn video_user_data_keys(
    id: ItemId,
    provider_ids: &ProviderIds,
    extra: Option<VideoExtra>,
) -> Vec<String> {
    let mut keys = base_user_data_keys(id);
    let lookup = |provider: MetadataProvider| {
        provider_ids
            .get(provider.as_str())
            .filter(|value| !value.is_empty())
    };
    let order = match extra {
        Some(_) => [MetadataProvider::Tmdb, MetadataProvider::Imdb],
        None => [MetadataProvider::Imdb, MetadataProvider::Tmdb],
    };
    for provider in order {
        if let Some(value) = lookup(provider) {
            let key = match extra {
                Some(extra) => extra.key(value),
                None => value.to_owned(),
            };
            keys.insert(0, key);
        }
    }
    keys
}

/// What makes an extra's user data key (`Video.GetUserDataKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoExtra {
    pub extra_type: ExtraType,
    pub run_time_ticks: Option<i64>,
}

impl VideoExtra {
    fn key(self, provider_id: &str) -> String {
        let kind = self.extra_type.as_str().to_lowercase();
        match self.run_time_ticks {
            Some(ticks) => format!("{provider_id}-{kind}-{ticks}"),
            None => format!("{provider_id}-{kind}"),
        }
    }
}

/// `Series.GetUserDataKeys`: Custom, TVDb and IMDb ids before the id.
#[must_use]
pub fn series_user_data_keys(id: ItemId, provider_ids: &ProviderIds) -> Vec<String> {
    let mut keys = base_user_data_keys(id);
    for provider in [
        MetadataProvider::Imdb,
        MetadataProvider::Tvdb,
        MetadataProvider::Custom,
    ] {
        if let Some(value) = provider_ids.get(provider.as_str()) {
            keys.insert(0, value.to_owned());
        }
    }
    keys
}

/// `Season.GetUserDataKeys`: each series key with the season number
/// (`000`), then the season's own.
#[must_use]
pub fn season_user_data_keys(
    id: ItemId,
    series_keys: Option<&[String]>,
    index_number: Option<i32>,
) -> Vec<String> {
    let own = base_user_data_keys(id);
    let Some(series_keys) = series_keys else {
        return own;
    };
    let suffix = dotnet_text::zero_padded(index_number.unwrap_or(0), 3);
    let mut keys: Vec<String> = series_keys
        .iter()
        .map(|key| format!("{key}{suffix}"))
        .collect();
    keys.extend(own);
    keys
}

/// `Episode.GetUserDataKeys`: with a series and both numbers, the series
/// keys (without the series id when there are others) with `SSSEEE`,
/// then the episode's own.
#[must_use]
pub fn episode_user_data_keys(
    id: ItemId,
    series_keys: Option<&[String]>,
    parent_index_number: Option<i32>,
    index_number: Option<i32>,
) -> Vec<String> {
    let own = base_user_data_keys(id);
    let (Some(series_keys), Some(season), Some(episode)) =
        (series_keys, parent_index_number, index_number)
    else {
        return own;
    };
    let take = if series_keys.len() > 1 {
        series_keys.len() - 1
    } else {
        series_keys.len()
    };
    let mut keys: Vec<String> = series_keys[..take]
        .iter()
        .map(|key| {
            format!(
                "{key}{}{}",
                dotnet_text::zero_padded(season, 3),
                dotnet_text::zero_padded(episode, 3)
            )
        })
        .collect();
    keys.extend(own);
    keys
}

/// What a track's song key is made from.
#[derive(Debug, Clone, Copy)]
pub struct SongKey<'a> {
    pub album_artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub parent_index_number: Option<i32>,
    pub index_number: Option<i32>,
    pub name: &'a str,
}

/// `Audio.GetUserDataKeys`: `[album artist-][album-][disc-]track name`
/// before the id.
#[must_use]
pub fn audio_user_data_keys(id: ItemId, song: &SongKey<'_>) -> Vec<String> {
    let mut song_key = song
        .index_number
        .map_or_else(String::new, |index| dotnet_text::zero_padded(index, 4));
    if let Some(disc) = song.parent_index_number {
        song_key = format!("{}-{song_key}", dotnet_text::zero_padded(disc, 4));
    }
    song_key.push_str(song.name);
    if let Some(album) = song.album.filter(|album| !album.is_empty()) {
        song_key = format!("{album}-{song_key}");
    }
    if let Some(artist) = song.album_artist.filter(|artist| !artist.is_empty()) {
        song_key = format!("{artist}-{song_key}");
    }
    let mut keys = base_user_data_keys(id);
    keys.insert(0, song_key);
    keys
}

/// `MusicAlbum.GetUserDataKeys`.
#[must_use]
pub fn album_user_data_keys(
    id: ItemId,
    album_artist: Option<&str>,
    name: &str,
    provider_ids: &ProviderIds,
) -> Vec<String> {
    let mut keys = base_user_data_keys(id);
    if let Some(artist) = album_artist.filter(|artist| !artist.is_empty()) {
        keys.insert(0, format!("{artist}-{name}"));
    }
    if let Some(album) = provider_ids.get(MetadataProvider::MusicBrainzAlbum.as_str()) {
        keys.insert(0, format!("MusicAlbum-Musicbrainz-{album}"));
    }
    if let Some(group) = provider_ids.get(MetadataProvider::MusicBrainzReleaseGroup.as_str()) {
        keys.insert(0, format!("MusicAlbum-MusicBrainzReleaseGroup-{group}"));
    }
    keys
}

/// `MusicArtist.GetUserDataKeys`.
#[must_use]
pub fn artist_user_data_keys(id: ItemId, name: &str, provider_ids: &ProviderIds) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(artist) = provider_ids.get(MetadataProvider::MusicBrainzArtist.as_str()) {
        keys.push(format!("Artist-Musicbrainz-{artist}"));
    }
    keys.push(artist_presentation_key(name));
    keys.extend(base_user_data_keys(id));
    keys
}

/// `BaseItem.CreatePresentationUniqueKey`: the id in "N" format.
#[must_use]
pub fn base_presentation_key(id: ItemId) -> String {
    id.to_string()
}

/// What a series' presentation key depends on.
#[derive(Debug, Clone, Copy)]
pub struct SeriesGrouping<'a> {
    /// The library's `EnableAutomaticSeriesGrouping`.
    pub enabled: bool,
    pub preferred_language: Option<&'a str>,
    /// The ids of the libraries holding the series.
    pub library_ids: &'a [ItemId],
}

/// `Series.CreatePresentationUniqueKey`: with grouping on and a provider
/// key, that key plus the metadata language and the library ids (so the
/// same show in two folders of a library is one series).
#[must_use]
pub fn series_presentation_key(
    id: ItemId,
    user_data_keys: &[String],
    grouping: &SeriesGrouping<'_>,
) -> String {
    if !grouping.enabled || user_data_keys.len() <= 1 {
        return base_presentation_key(id);
    }
    let mut key = user_data_keys[0].clone();
    if let Some(language) = grouping
        .preferred_language
        .filter(|language| !language.is_empty())
    {
        key = format!("{key}-{language}");
    }
    for library in grouping.library_ids {
        key = format!("{key}-{library}");
    }
    key
}

/// `Season.CreatePresentationUniqueKey`.
#[must_use]
pub fn season_presentation_key(
    id: ItemId,
    series_key: Option<&str>,
    index_number: Option<i32>,
) -> String {
    match (series_key, index_number) {
        (Some(series_key), Some(index)) => {
            format!("{series_key}-{}", dotnet_text::zero_padded(index, 3))
        }
        _ => base_presentation_key(id),
    }
}

/// `MusicArtist.CreatePresentationUniqueKey`.
#[must_use]
pub fn artist_presentation_key(name: &str) -> String {
    format!("Artist-{}", crate::remove_diacritics(name))
}
