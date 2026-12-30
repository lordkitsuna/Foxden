//! The detail of rustpiped's videos (ADR 0010, P20.9e), from
//! `/x/streams/youtube/{id}` when an episode is opened: its full
//! description (as text) and chapters are saved on the item; its
//! subtitles are offered at play time (`remote_playback`), never stored,
//! as their addresses do not last.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use chrono::DateTime;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::Item;
use foxden_core::MetadataField;
use foxden_db::ItemMedia;
use foxden_media::subtitles::html_decode;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedKey;
use foxden_providers::VideoDetail;
use uuid::Uuid;

use crate::AppState;
use crate::rustpiped::remote_playback;
use crate::rustpiped::remote_playback::RemotePlaybackError;
use crate::rustpiped::rustpiped_history;
use crate::rustpiped::rustpiped_routes;

/// How long a fetched detail is used again (its subtitle and chapter
/// picture addresses are rustpiped's proxied ones, which expire).
const KEEP: Duration = Duration::from_secs(30 * 60);
/// Details kept at most.
const MAX_KEPT: usize = 256;
/// How long opening an item waits for the detail; a slower answer is
/// saved in the background, for the next opening.
const OPEN_WAIT: Duration = Duration::from_secs(2);

/// The video details read lately, by owner and video id: a detail
/// fetched with one owner's key names a manifest only that key may read.
#[derive(Debug, Default)]
pub struct RemoteDetails {
    kept: Mutex<HashMap<String, Kept>>,
}

#[derive(Debug)]
struct Kept {
    read: Instant,
    detail: Arc<VideoDetail>,
}

impl RemoteDetails {
    fn get(&self, key: &str) -> Option<Arc<VideoDetail>> {
        let kept = self.kept.lock().expect("the detail cache is not poisoned");
        kept.get(key)
            .filter(|kept| kept.read.elapsed() < KEEP)
            .map(|kept| Arc::clone(&kept.detail))
    }

    /// Forgets what `owner` read (everyone's for `None`): their key is
    /// gone.
    pub fn forget(&self, owner: Option<Uuid>) {
        let mut kept = self.kept.lock().expect("the detail cache is not poisoned");
        match owner {
            Some(owner) => {
                let prefix = format!("{owner} ");
                kept.retain(|key, _| !key.starts_with(&prefix));
            }
            None => kept.clear(),
        }
    }

    fn put(&self, key: &str, detail: Arc<VideoDetail>) {
        let mut kept = self.kept.lock().expect("the detail cache is not poisoned");
        if kept.len() >= MAX_KEPT {
            kept.retain(|_, kept| kept.read.elapsed() < KEEP);
        }
        if kept.len() < MAX_KEPT {
            let read = Instant::now();
            kept.insert(key.to_owned(), Kept { read, detail });
        }
    }
}

/// `item`'s detail, read lately or now with its owner's key; None when
/// `item` is not rustpiped's or its owner is no longer linked.
///
/// # Errors
/// No address is set, or rustpiped or the database fails.
pub async fn detail(
    state: &AppState,
    item: &Item,
) -> Result<Option<Arc<VideoDetail>>, RemotePlaybackError> {
    let (Some(video), Some(owner)) = (
        remote_playback::video_of(item),
        remote_playback::owner_of(item),
    ) else {
        return Ok(None);
    };
    let cache_key = format!("{owner} {}", video.as_str());
    if let Some(detail) = state.rustpiped.details.get(&cache_key) {
        return Ok(Some(detail));
    }
    let address = rustpiped_routes::load_settings(state)?.address;
    if address.is_empty() {
        return Err(RemotePlaybackError::NoAddress);
    }
    let Some(account) = state.database.rustpiped_accounts().get(owner).await? else {
        return Ok(None);
    };
    let key = RustpipedKey::new(account.api_key);
    let client = RustpipedClient::try_new(&state.rustpiped.http, &address, &key)?;
    let detail = Arc::new(client.video_detail(&video).await?);
    state.rustpiped.details.put(&cache_key, Arc::clone(&detail));
    Ok(Some(detail))
}

/// `item` as it is to be shown when `viewer` opens it: a rustpiped
/// video's full description and chapters saved first, and the owner's
/// latest positions from rustpiped's history (waiting `OPEN_WAIT` at
/// most). Failures are logged; the item shows as stored.
pub async fn refresh_on_open(state: &AppState, viewer: Uuid, item: Item) -> Item {
    if remote_playback::video_of(&item).is_none() {
        return item;
    }
    let task_state = state.clone();
    let task_item = item.clone();
    let task = tokio::spawn(async move {
        if let Err(error) = rustpiped_history::pull_on_open(&task_state, viewer, &task_item).await {
            tracing::warn!(%error, "the rustpiped history cannot be read");
        }
        let refreshed = refresh(&task_state, task_item).await;
        if let Err(error) = &refreshed {
            tracing::warn!(%error, "the detail of a rustpiped video cannot be read");
        }
        refreshed.ok()
    });
    match tokio::time::timeout(OPEN_WAIT, task).await {
        Ok(Ok(Some(refreshed))) => refreshed,
        _ => item,
    }
}

/// Saves the detail's description and chapters on `item`.
async fn refresh(state: &AppState, mut item: Item) -> Result<Item, RemotePlaybackError> {
    let Some(detail) = detail(state, &item).await? else {
        return Ok(item);
    };
    let items = state.database.items();
    let may_set_overview = !item.is_locked
        && !item
            .metadata
            .locked_fields
            .contains(&MetadataField::Overview);
    if let Some(description) = detail
        .description
        .as_deref()
        .map(html_text)
        .filter(|text| !text.is_empty())
        && may_set_overview
        && item.overview.as_deref() != Some(description.as_str())
    {
        item.overview = Some(description);
        items.save(&item).await?;
    }
    // Only addresses on rustpiped's own: a path would be read as a file.
    let origin = rustpiped_routes::origin(state);
    let chapters: Vec<Chapter> = detail
        .chapters
        .iter()
        .map(|chapter| Chapter {
            start_position_ticks: chapter
                .start
                .and_then(|start| i64::try_from(start.as_millis()).ok())
                .map_or(0, |milliseconds| milliseconds * 10_000),
            name: Some(chapter.title.clone()),
            // The picture's address, fetched through the remote image
            // cache when asked for; a fixed date keeps its tag.
            image: chapter
                .image
                .clone()
                .filter(|path| origin.as_ref().is_some_and(|origin| origin.holds(path)))
                .map(|path| ChapterImage {
                    path,
                    date_modified: DateTime::UNIX_EPOCH,
                }),
        })
        .collect();
    let stored = items.media_of(&[item.id]).await?.remove(&item.id);
    if stored.as_ref().map(|media| &media.chapters) != Some(&chapters)
        && !(stored.is_none() && chapters.is_empty())
    {
        let media = ItemMedia {
            item: item.id,
            streams: Vec::new(),
            chapters,
            attachments: Vec::new(),
        };
        items.save_media(&[&media]).await?;
    }
    Ok(item)
}

/// The text of a description in HTML: line breaks and paragraphs kept,
/// tags dropped, entities decoded.
fn html_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            rest = &rest[start..];
            break;
        };
        let tag = rest[start + 1..start + end].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap_or_default();
        match name {
            "br" => text.push('\n'),
            "p" | "div" if tag.starts_with('/') => text.push('\n'),
            _ => {}
        }
        rest = &rest[start + end + 1..];
    }
    text.push_str(rest);
    html_decode::html_decode(&text).trim().to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn descriptions_become_text() {
        assert_eq!(
            super::html_text(
                "<p>Full <b>text</b><br>line two &amp; <a href=\"https://x\">a link</a></p><p>More</p>"
            ),
            "Full text\nline two & a link\nMore",
            "breaks kept, tags dropped, entities decoded"
        );
        assert_eq!(super::html_text("plain"), "plain", "plain text as it is");
    }
}
