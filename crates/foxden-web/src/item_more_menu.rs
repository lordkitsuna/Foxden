//! `MoreMenu`: the entries of the "⋯" menu on an item's page, as
//! jellyfin-web's `itemContextMenu` offers them there and with its
//! conditions: add to a collection or playlist, download and copy the
//! stream address (`CanDownload`), delete (`CanDelete`), the image,
//! subtitle and lyrics editors, media info, and refresh metadata; and
//! for a channel of the user's own libraries (or one of its videos),
//! starting or stopping its tracking for the home Next Up (ADR 0083). The
//! entries are links to pages of their own (`/web/add/...`,
//! `/web/delete`, `/web/refresh`) or plain forms, so the menu works
//! without script; only copying needs it.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::LocationType;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::base_path::BasePath;
use crate::icon::Icon;
use crate::icon::IconName;
use crate::item_download;
use crate::shell_data::ShellData;
use crate::translations::Translations;

/// One entry of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MoreEntry {
    AddToCollection,
    AddToPlaylist,
    Download,
    /// "Copy stream URL": the API's download address with the user's
    /// token, as jellyfin-web copies it (for players such as VLC).
    CopyStreamUrl(String),
    /// Delete, labelled by the item's type (the key of its label).
    Delete(&'static str),
    EditImages,
    EditSubtitles,
    EditLyrics,
    MediaInfo,
    Refresh,
    /// Start (`false`: not tracked yet) or stop (`true`) tracking the
    /// item's channel.
    Tracking(bool),
}

/// The menu's entries for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoreMenu {
    id: String,
    entries: Vec<MoreEntry>,
}

impl MoreMenu {
    /// The entries `shell`'s user has for `item`; `token` signs the
    /// stream address.
    #[must_use]
    pub fn for_item(
        item: &BaseItemDto,
        shell: &ShellData,
        base: &BasePath,
        token: Option<&str>,
    ) -> Self {
        let id = item.id.to_string();
        let administrator = shell.is_administrator;
        let mut entries = Vec::new();
        if shell.manages_collections && supports_collections(item) {
            entries.push(MoreEntry::AddToCollection);
        }
        if supports_playlists(item) {
            entries.push(MoreEntry::AddToPlaylist);
        }
        if item.can_download == Some(true) {
            entries.push(MoreEntry::Download);
            if let Some(token) = token {
                let address = item_download::download_url(base, &id, token);
                entries.push(MoreEntry::CopyStreamUrl(address));
            }
        }
        if item.can_delete == Some(true) {
            entries.push(MoreEntry::Delete(delete_label(item.r#type)));
        }
        if administrator && item.media_type != MediaType::Photo {
            entries.push(MoreEntry::EditImages);
        }
        if (administrator || shell.manages_subtitles) && has_subtitles(item) {
            entries.push(MoreEntry::EditSubtitles);
        }
        if administrator && item.media_type == MediaType::Audio {
            entries.push(MoreEntry::EditLyrics);
        }
        if item
            .media_sources
            .as_ref()
            .is_some_and(|sources| !sources.is_empty())
        {
            entries.push(MoreEntry::MediaInfo);
        }
        if administrator && !is_live(item) {
            entries.push(MoreEntry::Refresh);
        }
        Self { id, entries }
    }

    /// A menu for `item` offering nothing (yet).
    #[must_use]
    pub fn without_entries(item: &BaseItemDto) -> Self {
        Self {
            id: item.id.to_string(),
            entries: Vec::new(),
        }
    }

    /// The menu with the tracking entry for an item whose channel can be
    /// tracked, `tracked` saying whether it is.
    #[must_use]
    pub fn with_tracking(mut self, tracked: bool) -> Self {
        self.entries.insert(0, MoreEntry::Tracking(tracked));
        self
    }

    /// Whether the menu has nothing to offer.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// jellyfin-web's `getDeleteLabel`.
fn delete_label(kind: BaseItemKind) -> &'static str {
    match kind {
        BaseItemKind::Series => "DeleteSeries",
        BaseItemKind::Episode => "DeleteEpisode",
        BaseItemKind::Playlist | BaseItemKind::BoxSet => "Delete",
        _ => "DeleteMedia",
    }
}

/// A live TV channel or programme (no files, no metadata to refresh).
pub fn is_live(item: &BaseItemDto) -> bool {
    matches!(item.r#type, BaseItemKind::TvChannel | BaseItemKind::Program)
}

/// jellyfin-web's `supportsAddingToCollection`.
pub fn supports_collections(item: &BaseItemDto) -> bool {
    let refused = matches!(
        item.r#type,
        BaseItemKind::Genre
            | BaseItemKind::MusicGenre
            | BaseItemKind::Studio
            | BaseItemKind::UserView
            | BaseItemKind::CollectionFolder
            | BaseItemKind::Audio
            | BaseItemKind::Program
    );
    !refused && item.collection_type.is_none() && item.media_type != MediaType::Photo
}

/// jellyfin-web's `supportsAddingToPlaylist`.
pub fn supports_playlists(item: &BaseItemDto) -> bool {
    if is_live(item) || item.media_type == MediaType::Photo || item.collection_type.is_some() {
        return false;
    }
    item.media_type != MediaType::Unknown
        || item.is_folder == Some(true)
        || matches!(
            item.r#type,
            BaseItemKind::Genre | BaseItemKind::MusicGenre | BaseItemKind::MusicArtist
        )
}

/// jellyfin-web's `canEditSubtitles`: a video with a file.
fn has_subtitles(item: &BaseItemDto) -> bool {
    item.media_type == MediaType::Video
        && !is_live(item)
        && item.location_type != Some(LocationType::Virtual)
}

/// The "⋯" button and its menu; `group` adds the SyncPlay group's queue
/// entries (a video, in a group), `queue` the music player's (its
/// entries as JSON, ADR 0035).
#[component]
pub fn ItemMoreMenu(menu: MoreMenu, group: bool, queue: Option<String>) -> impl IntoView {
    let text = expect_context::<Translations>();
    let MoreMenu { id, entries } = menu;
    let group = group.then(|| {
        let next = format!("/web/item/{id}");
        view! {
            <form method="post" action="web/items/queue" data-in-place="">
                <input type="hidden" name="id" value=id.clone()/>
                <input type="hidden" name="next" value=next/>
                <button class="menu-item" type="submit" name="mode" value="next">{text.get("PlayNext")}</button>
                <button class="menu-item" type="submit" name="mode" value="add">{text.get("AddToPlayQueue")}</button>
            </form>
        }
    });
    let music = queue.map(|queue| {
        view! {
            <button class="menu-item" type="button" data-music-play=queue.clone() data-music-mode="next">
                {text.get("PlayNext")}
            </button>
            <button class="menu-item" type="button" data-music-play=queue data-music-mode="add">
                {text.get("AddToPlayQueue")}
            </button>
        }
    });
    let entries = entries
        .into_iter()
        .map(|entry| entry_view(entry, &id, text))
        .collect_view();
    view! {
        <button class="round-button" type="button" popovertarget="item-more-menu" title=text.get("ButtonMore") aria-label=text.get("ButtonMore")>
            <Icon name=IconName::More/>
        </button>
        <div class="menu card-menu" id="item-more-menu" popover="auto">
            {group}
            {music}
            {entries}
        </div>
    }
}

/// One entry: a link to its page, or the copy button.
fn entry_view(entry: MoreEntry, id: &str, text: Translations) -> AnyView {
    let link = |href: String, label: &'static str| {
        view! { <a class="menu-item" href=href>{label}</a> }.into_any()
    };
    match entry {
        MoreEntry::AddToCollection => link(format!("web/add/collection?id={id}"), text.get("AddToCollection")),
        MoreEntry::AddToPlaylist => link(format!("web/add/playlist?id={id}"), text.get("AddToPlaylist")),
        MoreEntry::Download => view! {
            <a class="menu-item" href=format!("web/item/{id}/download") download="">{text.get("Download")}</a>
        }
        .into_any(),
        MoreEntry::CopyStreamUrl(address) => view! {
            <button class="menu-item" type="button" data-copy-url=address data-copied=text.get("CopyStreamURLSuccess")>
                {text.get("CopyStreamURL")}
            </button>
        }
        .into_any(),
        MoreEntry::Delete(label) => link(format!("web/delete?id={id}"), text.get(label)),
        MoreEntry::EditImages => link(format!("web/item/{id}/images"), text.get("EditImages")),
        MoreEntry::EditSubtitles => link(format!("web/item/{id}/subtitles"), text.get("EditSubtitles")),
        MoreEntry::EditLyrics => link(format!("web/item/{id}/lyrics"), text.get("EditLyrics")),
        MoreEntry::MediaInfo => link(format!("web/item/{id}/mediainfo"), text.get("MoreMediaInfo")),
        MoreEntry::Refresh => link(format!("web/refresh?id={id}"), text.get("RefreshMetadata")),
        MoreEntry::Tracking(tracked) => {
            let label = if tracked {
                "FoxdenStopTrackingChannel"
            } else {
                "FoxdenStartTrackingChannel"
            };
            view! {
                <form method="post" action=format!("web/item/{id}/tracked")>
                    <input type="hidden" name="value" value=(!tracked).to_string()/>
                    <button class="menu-item" type="submit">{text.get(label)}</button>
                </form>
            }
            .into_any()
        }
    }
}
