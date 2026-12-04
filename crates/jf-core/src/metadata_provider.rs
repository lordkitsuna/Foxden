//! `MetadataProvider`: the built-in provider id names.

use crate::name_enum::name_enum;

name_enum! {
    /// A source of provider ids (Jellyfin `MetadataProvider`); the name is
    /// the key in an item's provider ids.
    pub enum MetadataProvider {
        Custom,
        Imdb,
        Tmdb,
        Tvdb,
        Tvcom,
        TmdbCollection,
        MusicBrainzAlbum,
        MusicBrainzAlbumArtist,
        MusicBrainzArtist,
        MusicBrainzReleaseGroup,
        TvRage,
        AudioDbArtist,
        AudioDbAlbum,
        MusicBrainzTrack,
        TvMaze,
        MusicBrainzRecording,
    }
}
