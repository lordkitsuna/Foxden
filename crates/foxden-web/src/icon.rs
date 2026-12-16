//! `Icon`: one symbol of the icon sprite.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::CollectionType;
use leptos::prelude::*;

use crate::asset;

/// The sprite's symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconName {
    Menu,
    Home,
    Film,
    Tv,
    Music,
    Folder,
    SignOut,
    Play,
    Pause,
    Stop,
    Check,
    Heart,
    External,
    More,
    Search,
    Dashboard,
    Edit,
    /// SyncPlay's groups.
    Group,
}

impl IconName {
    const fn id(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Home => "home",
            Self::Film => "film",
            Self::Tv => "tv",
            Self::Music => "music",
            Self::Folder => "folder",
            Self::SignOut => "sign-out",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::Check => "check",
            Self::Heart => "heart",
            Self::External => "external",
            Self::More => "more",
            Self::Search => "search",
            Self::Dashboard => "dashboard",
            Self::Edit => "edit",
            Self::Group => "group",
        }
    }

    /// The icon for a library of `collection_type`.
    pub fn for_collection(collection_type: Option<CollectionType>) -> Self {
        match collection_type {
            Some(CollectionType::Movies | CollectionType::Boxsets) => Self::Film,
            Some(CollectionType::Tvshows) => Self::Tv,
            Some(CollectionType::Music | CollectionType::Musicvideos) => Self::Music,
            _ => Self::Folder,
        }
    }

    /// The icon standing in for a picture `kind` of item lacks.
    pub fn for_item(kind: BaseItemKind) -> Self {
        match kind {
            BaseItemKind::Series
            | BaseItemKind::Season
            | BaseItemKind::Episode
            | BaseItemKind::TvChannel
            | BaseItemKind::TvProgram => Self::Tv,
            BaseItemKind::MusicAlbum
            | BaseItemKind::MusicArtist
            | BaseItemKind::MusicGenre
            | BaseItemKind::MusicVideo
            | BaseItemKind::Audio
            | BaseItemKind::AudioBook => Self::Music,
            BaseItemKind::Folder
            | BaseItemKind::CollectionFolder
            | BaseItemKind::UserView
            | BaseItemKind::Playlist
            | BaseItemKind::PlaylistsFolder
            | BaseItemKind::PhotoAlbum
            | BaseItemKind::Channel
            | BaseItemKind::ChannelFolderItem => Self::Folder,
            _ => Self::Film,
        }
    }
}

/// The icon in a card's empty picture box, so a missing picture still
/// says what the card is.
#[component]
pub fn CardPlaceholder(kind: BaseItemKind) -> impl IntoView {
    view! { <span class="card-placeholder"><Icon name=IconName::for_item(kind)/></span> }
}

/// An inline icon (decorative: its label is the text beside it).
#[component]
pub fn Icon(name: IconName) -> impl IntoView {
    let href = format!("{}#{}", asset::ICONS.href(), name.id());
    view! {
        <svg class="icon" aria-hidden="true">
            <use href=href></use>
        </svg>
    }
}
