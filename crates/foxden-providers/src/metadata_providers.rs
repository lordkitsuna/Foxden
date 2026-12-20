//! `MetadataProviders`: the server's metadata providers (Jellyfin's
//! `ProviderManager` registrations). Only local ones exist, the NFO
//! reader: there are no remote providers (ADR 0060). The
//! external ids (`IExternalId`) are Jellyfin's built-in ones: they name
//! the provider id fields the metadata editor shows, fetch nothing.

use std::sync::Arc;

use foxden_core::ItemKind;

use foxden_library::build::LocalMetadataProvider;
use foxden_library::build::NfoProvider;
use foxden_library::build::SeriesNfoSeasonProvider;

/// The registered providers.
#[derive(Debug, Clone)]
pub struct MetadataProviders {
    local: Vec<Arc<dyn LocalMetadataProvider>>,
}

/// An `IExternalId`: a provider id an item kind can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalId {
    /// `ProviderName`, shown in the editor.
    pub provider_name: &'static str,
    /// `Key`, the `ProviderIds` key.
    pub key: &'static str,
    /// `Type` (an `ExternalIdMediaType` name), telling ids of one provider
    /// apart.
    pub media_type: Option<&'static str>,
    /// The kinds `Supports` accepts.
    pub kinds: &'static [ItemKind],
}

const fn external_id(
    provider_name: &'static str,
    key: &'static str,
    media_type: Option<&'static str>,
    kinds: &'static [ItemKind],
) -> ExternalId {
    ExternalId {
        provider_name,
        key,
        media_type,
        kinds,
    }
}

/// Jellyfin 10.11.11's external ids (`MediaBrowser.Providers`), in the
/// order of their source paths (the assembly's type order; inferred).
const EXTERNAL_IDS: &[ExternalId] = &[
    external_id(
        "IMDb",
        "Imdb",
        None,
        &[
            ItemKind::Movie,
            ItemKind::MusicVideo,
            ItemKind::Series,
            ItemKind::Episode,
            ItemKind::Trailer,
        ],
    ),
    external_id("IMDb", "Imdb", Some("Person"), &[ItemKind::Person]),
    external_id("IMVDb", "IMVDb", None, &[ItemKind::MusicVideo]),
    external_id("TheAudioDb", "AudioDbAlbum", None, &[ItemKind::MusicAlbum]),
    external_id(
        "TheAudioDb",
        "AudioDbArtist",
        Some("Artist"),
        &[ItemKind::MusicArtist],
    ),
    external_id(
        "TheAudioDb",
        "AudioDbAlbum",
        Some("Album"),
        &[ItemKind::Audio],
    ),
    external_id(
        "TheAudioDb",
        "AudioDbArtist",
        Some("OtherArtist"),
        &[ItemKind::Audio, ItemKind::MusicAlbum],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzAlbumArtist",
        Some("AlbumArtist"),
        &[ItemKind::Audio],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzAlbum",
        Some("Album"),
        &[ItemKind::Audio, ItemKind::MusicAlbum],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzArtist",
        Some("Artist"),
        &[ItemKind::MusicArtist],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzArtist",
        Some("OtherArtist"),
        &[ItemKind::Audio, ItemKind::MusicAlbum],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzRecording",
        Some("Recording"),
        &[ItemKind::Audio],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzReleaseGroup",
        Some("ReleaseGroup"),
        &[ItemKind::Audio, ItemKind::MusicAlbum],
    ),
    external_id(
        "MusicBrainz",
        "MusicBrainzTrack",
        Some("Track"),
        &[ItemKind::Audio],
    ),
    external_id(
        "TheMovieDb",
        "TmdbCollection",
        Some("BoxSet"),
        &[ItemKind::Movie, ItemKind::MusicVideo, ItemKind::Trailer],
    ),
    external_id("TheMovieDb", "Tmdb", Some("Movie"), &[ItemKind::Movie]),
    external_id("TheMovieDb", "Tmdb", Some("Person"), &[ItemKind::Person]),
    external_id("TheMovieDb", "Tmdb", Some("Series"), &[ItemKind::Series]),
    external_id("Zap2It", "Zap2It", None, &[ItemKind::Series]),
];

impl MetadataProviders {
    /// The providers this server ships: `NfoProvider` and
    /// `SeriesNfoSeasonProvider`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            local: vec![Arc::new(NfoProvider), Arc::new(SeriesNfoSeasonProvider)],
        }
    }

    /// The local metadata providers, in registration order (a scan orders
    /// them per library).
    #[must_use]
    pub fn local(&self) -> &[Arc<dyn LocalMetadataProvider>] {
        &self.local
    }

    /// The external ids an item of `kind` supports
    /// (`GetExternalIdInfos`), in registration order.
    pub fn external_ids(&self, kind: ItemKind) -> impl Iterator<Item = &'static ExternalId> {
        EXTERNAL_IDS
            .iter()
            .filter(move |external| external.kinds.contains(&kind))
    }

    /// The local providers' names (`LibraryOptionsResultDto.MetadataReaders`),
    /// each once whatever its case (`DistinctBy`): both NFO readers are `Nfo`.
    #[must_use]
    pub fn local_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for provider in &self.local {
            let name = provider.name();
            if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                names.push(name.to_owned());
            }
        }
        names
    }
}

impl Default for MetadataProviders {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::MetadataProviders;

    #[test]
    fn the_nfo_readers_are_listed_once() {
        assert_eq!(MetadataProviders::new().local_names(), ["Nfo"]);
    }

    #[test]
    fn external_ids_by_kind() {
        let providers = MetadataProviders::new();
        let keys = |kind| -> Vec<(&str, Option<&str>)> {
            providers
                .external_ids(kind)
                .map(|external| (external.key, external.media_type))
                .collect()
        };
        assert_eq!(
            keys(foxden_core::ItemKind::Movie),
            [
                ("Imdb", None),
                ("TmdbCollection", Some("BoxSet")),
                ("Tmdb", Some("Movie"))
            ]
        );
        assert_eq!(
            keys(foxden_core::ItemKind::Series),
            [("Imdb", None), ("Tmdb", Some("Series")), ("Zap2It", None)]
        );
        assert!(
            keys(foxden_core::ItemKind::Season).is_empty(),
            "none for seasons"
        );
    }
}
