//! `ItemKind`: the type of a library item (Jellyfin `BaseItemKind`).

use crate::name_enum::name_enum;

name_enum! {
    /// The type of a library item; names as in the API's `BaseItemKind`.
    pub enum ItemKind {
        AggregateFolder,
        Audio,
        AudioBook,
        BasePluginFolder,
        Book,
        BoxSet,
        Channel,
        ChannelFolderItem,
        CollectionFolder,
        Episode,
        Folder,
        Genre,
        ManualPlaylistsFolder,
        Movie,
        LiveTvChannel,
        LiveTvProgram,
        MusicAlbum,
        MusicArtist,
        MusicGenre,
        MusicVideo,
        Person,
        Photo,
        PhotoAlbum,
        Playlist,
        PlaylistsFolder,
        Program,
        Recording,
        Season,
        Series,
        Studio,
        Trailer,
        TvChannel,
        TvProgram,
        UserRootFolder,
        UserView,
        Video,
        Year,
    }
}

impl ItemKind {
    /// The .NET `Type.FullName` of the server class for this kind, which
    /// goes into item ids. `None` for kinds with no class of their own.
    #[must_use]
    pub const fn dotnet_type_name(self) -> Option<&'static str> {
        let name = match self {
            Self::AggregateFolder => "MediaBrowser.Controller.Entities.AggregateFolder",
            Self::Audio => "MediaBrowser.Controller.Entities.Audio.Audio",
            Self::AudioBook => "MediaBrowser.Controller.Entities.AudioBook",
            Self::BasePluginFolder => "MediaBrowser.Controller.Entities.BasePluginFolder",
            Self::Book => "MediaBrowser.Controller.Entities.Book",
            Self::BoxSet => "MediaBrowser.Controller.Entities.Movies.BoxSet",
            Self::Channel => "MediaBrowser.Controller.Channels.Channel",
            Self::CollectionFolder => "MediaBrowser.Controller.Entities.CollectionFolder",
            Self::Episode => "MediaBrowser.Controller.Entities.TV.Episode",
            Self::Folder => "MediaBrowser.Controller.Entities.Folder",
            Self::Genre => "MediaBrowser.Controller.Entities.Genre",
            Self::Movie => "MediaBrowser.Controller.Entities.Movies.Movie",
            Self::LiveTvChannel => "MediaBrowser.Controller.LiveTv.LiveTvChannel",
            Self::LiveTvProgram => "MediaBrowser.Controller.LiveTv.LiveTvProgram",
            Self::MusicAlbum => "MediaBrowser.Controller.Entities.Audio.MusicAlbum",
            Self::MusicArtist => "MediaBrowser.Controller.Entities.Audio.MusicArtist",
            Self::MusicGenre => "MediaBrowser.Controller.Entities.Audio.MusicGenre",
            Self::MusicVideo => "MediaBrowser.Controller.Entities.MusicVideo",
            Self::Person => "MediaBrowser.Controller.Entities.Person",
            Self::Photo => "MediaBrowser.Controller.Entities.Photo",
            Self::PhotoAlbum => "MediaBrowser.Controller.Entities.PhotoAlbum",
            Self::Playlist => "MediaBrowser.Controller.Playlists.Playlist",
            Self::PlaylistsFolder => "Emby.Server.Implementations.Playlists.PlaylistsFolder",
            Self::Season => "MediaBrowser.Controller.Entities.TV.Season",
            Self::Series => "MediaBrowser.Controller.Entities.TV.Series",
            Self::Studio => "MediaBrowser.Controller.Entities.Studio",
            Self::Trailer => "MediaBrowser.Controller.Entities.Trailer",
            Self::UserRootFolder => "MediaBrowser.Controller.Entities.UserRootFolder",
            Self::UserView => "MediaBrowser.Controller.Entities.UserView",
            Self::Video => "MediaBrowser.Controller.Entities.Video",
            Self::Year => "MediaBrowser.Controller.Entities.Year",
            Self::ChannelFolderItem
            | Self::ManualPlaylistsFolder
            | Self::Program
            | Self::Recording
            | Self::TvChannel
            | Self::TvProgram => return None,
        };
        Some(name)
    }

    /// Kinds whose server class is a .NET `Video`.
    #[must_use]
    pub const fn is_video(self) -> bool {
        matches!(
            self,
            Self::Video | Self::Movie | Self::Episode | Self::MusicVideo | Self::Trailer
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_exactly() {
        for kind in ItemKind::ALL {
            assert_eq!(kind.as_str().parse::<ItemKind>(), Ok(*kind));
        }
        assert!("movie".parse::<ItemKind>().is_err());
        assert_eq!(ItemKind::ALL.len(), 37);
    }

    #[test]
    fn dotnet_type_names_end_with_the_kind() {
        for kind in ItemKind::ALL {
            if let Some(name) = kind.dotnet_type_name() {
                assert!(name.ends_with(&format!(".{kind}")), "{kind}: {name}");
            }
        }
        assert_eq!(ItemKind::TvProgram.dotnet_type_name(), None);
    }

    #[test]
    fn videos() {
        let videos: Vec<ItemKind> = ItemKind::ALL
            .iter()
            .copied()
            .filter(|kind| kind.is_video())
            .collect();
        assert_eq!(
            videos,
            [
                ItemKind::Episode,
                ItemKind::Movie,
                ItemKind::MusicVideo,
                ItemKind::Trailer,
                ItemKind::Video
            ]
        );
    }
}
