//! `SyncPlayRoom`: the live parts of the SyncPlay room page (`web/
//! syncplay/room/{id}`): the group's queue under the player, its
//! entries looked up once each, with play, move and remove; shuffle and
//! repeat; and the members at the top of the side bar, whose other
//! parts (guest links, leave) the server renders as children. It hears
//! the bar's socket through `sync_play_link` and asks the group through
//! it, as the players do.

use std::collections::HashMap;
use std::rc::Rc;

use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::browser_api::BrowserApi;
use crate::group_message::QueueUpdate;
use crate::music_queue::Repeat;
use crate::sync_play_link;
use crate::sync_play_link::GroupRequest;
use crate::sync_play_link::RoomHandle;

/// The most ids one lookup asks for (the address stays short).
const LOOKUP_CHUNK: usize = 100;

/// Ticks in a minute.
const TICKS_PER_MINUTE: i64 = 600_000_000;

/// What the room is given by its page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomTarget {
    /// The API as the page's user.
    pub api: BrowserApi,
    /// The user's id, for item lookups.
    pub user_id: String,
    /// The group's name, at the top of the side bar.
    pub group_name: String,
    /// Whether the queue can be changed here (not by guests, whom the
    /// server lets only play, pause and seek).
    pub editable: bool,
    /// Where Leave posts (`web/syncplay/leave`, a guest's
    /// `web/guest/leave`).
    pub leave_action: String,
    /// The members when the page was made, until the bar says more.
    pub members: Vec<String>,
    /// The icon sprite's address.
    pub icons: String,
    pub labels: RoomLabels,
}

/// The room's words, in the page's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomLabels {
    /// "SyncPlay".
    pub title: String,
    /// "Leave group".
    pub leave: String,
    /// "Watching".
    pub members: String,
    /// "Queue".
    pub queue: String,
    /// "Nothing is queued."
    pub empty: String,
    /// "Play".
    pub play: String,
    /// "Remove".
    pub remove: String,
    /// "Up", "Down": moving an entry.
    pub up: String,
    pub down: String,
    /// "Shuffle".
    pub shuffle: String,
    /// "Repeat", "Repeat all", "Repeat one": the repeat button's modes.
    pub repeat: String,
    pub repeat_all: String,
    pub repeat_one: String,
    /// "{0} min".
    pub minutes: String,
}

/// A list of items (`Items`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RoomItems {
    #[serde(default)]
    items: Vec<RoomItem>,
}

/// An item, as a queue row shows it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RoomItem {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    series_name: Option<String>,
    #[serde(default)]
    index_number: Option<i32>,
    #[serde(default)]
    parent_index_number: Option<i32>,
    #[serde(default)]
    run_time_ticks: Option<i64>,
    #[serde(default)]
    image_tags: Option<HashMap<String, String>>,
    #[serde(default)]
    series_id: Option<String>,
    #[serde(default)]
    series_primary_image_tag: Option<String>,
}

/// A row of the queue.
#[derive(Debug, Clone, PartialEq)]
struct QueueRow {
    /// The queue entry (`PlaylistItemId`).
    entry: String,
    playing: bool,
    title: String,
    detail: String,
    image: Option<String>,
}

/// What a row says of its item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Description {
    title: String,
    detail: String,
}

/// An item id as both the queue and `Items` spell it.
fn normalised(id: &str) -> String {
    id.replace('-', "").to_ascii_lowercase()
}

impl RoomItem {
    /// The row's title and detail: an episode's series, then its number,
    /// name and length; anything else its name, then its length.
    fn describe(&self, labels: &RoomLabels) -> Description {
        let name = self.name.clone().unwrap_or_default();
        let length = self.run_time_ticks.filter(|ticks| *ticks > 0).map(|ticks| {
            let minutes = (ticks + TICKS_PER_MINUTE / 2) / TICKS_PER_MINUTE;
            labels.minutes.replace("{0}", &minutes.max(1).to_string())
        });
        match &self.series_name {
            Some(series) => {
                let number = match (self.parent_index_number, self.index_number) {
                    (Some(season), Some(episode)) => Some(format!("S{season}:E{episode}")),
                    (None, Some(episode)) => Some(format!("E{episode}")),
                    _ => None,
                };
                let mut parts = Vec::new();
                parts.extend(number);
                parts.push(name);
                parts.extend(length);
                Description {
                    title: series.clone(),
                    detail: parts.join(" · "),
                }
            }
            None => Description {
                title: name,
                detail: length.unwrap_or_default(),
            },
        }
    }

    /// The row's picture: the item's own (an episode's still), else its
    /// series' poster.
    fn image(&self) -> Option<String> {
        let own = self
            .image_tags
            .as_ref()
            .and_then(|tags| tags.get("Primary"));
        if let Some(tag) = own {
            return Some(format!(
                "Items/{}/Images/Primary?quality=90&tag={tag}&fillWidth=240",
                self.id
            ));
        }
        let (series, tag) = (
            self.series_id.as_ref()?,
            self.series_primary_image_tag.as_ref()?,
        );
        Some(format!(
            "Items/{series}/Images/Primary?quality=90&tag={tag}&fillWidth=240"
        ))
    }
}

/// The rows of `update`, from the items `known` (an entry not looked up
/// yet shows without a title).
fn rows(
    update: &QueueUpdate,
    known: &HashMap<String, RoomItem>,
    labels: &RoomLabels,
) -> Vec<QueueRow> {
    let mut rows = Vec::with_capacity(update.entries.len());
    for (index, entry) in update.entries.iter().enumerate() {
        let item = known.get(&normalised(&entry.item_id));
        let Description { title, detail } =
            item.map(|item| item.describe(labels)).unwrap_or_default();
        rows.push(QueueRow {
            entry: entry.playlist_item_id.clone(),
            playing: update.playing_index == Some(index),
            title,
            detail,
            image: item.and_then(RoomItem::image),
        });
    }
    rows
}

/// The room's live parts; `children` (the guest links, none for a
/// guest) go below the group and its members.
#[island]
pub fn SyncPlayRoom(target: RoomTarget, children: Children) -> impl IntoView {
    let editable = target.editable;
    let leave_action = target.leave_action.clone();
    let target = StoredValue::new(target);
    let update = RwSignal::new(None::<QueueUpdate>);
    let known = RwSignal::new(HashMap::<String, RoomItem>::new());
    let members = RwSignal::new(target.with_value(|target| target.members.clone()));
    // In the browser only.
    Effect::new(move |_| {
        sync_play_link::attach_room(RoomHandle {
            queue: Rc::new(move |queued: &QueueUpdate| {
                update.set(Some(queued.clone()));
                leptos::task::spawn_local(look_up(target, queued.clone(), known));
            }),
            members: Rc::new(move |now: &[String]| members.set(now.to_vec())),
        });
    });
    on_cleanup(sync_play_link::leave_room);
    let labels = target.with_value(|target| target.labels.clone());
    let icon = move |name: &str| {
        let href = target.with_value(|target| format!("{}#{name}", target.icons));
        view! { <svg class="icon" aria-hidden="true"><use href=href></use></svg> }
    };
    let row_labels = labels.clone();
    let shown = Memo::new(move |_| {
        update.with(|update| {
            update
                .as_ref()
                .map(|update| known.with(|known| rows(update, known, &row_labels)))
        })
    });
    let shuffled =
        move || update.with(|update| update.as_ref().is_some_and(|update| update.shuffled));
    let repeat =
        move || update.with(|update| update.as_ref().map_or(Repeat::Off, |update| update.repeat));
    let repeat_label = {
        let labels = labels.clone();
        move || match repeat() {
            Repeat::Off => labels.repeat.clone(),
            Repeat::All => labels.repeat_all.clone(),
            Repeat::One => labels.repeat_one.clone(),
        }
    };
    let repeat_icon = move || {
        if repeat() == Repeat::One {
            icon("repeat-one")
        } else {
            icon("repeat")
        }
    };
    let row_view = {
        let labels = labels.clone();
        move |(index, row): (usize, QueueRow)| {
            let count = shown.with_untracked(|rows| rows.as_ref().map_or(0, Vec::len));
            let QueueRow {
                entry,
                playing,
                title,
                detail,
                image,
            } = row;
            let picture = image
                .map(|src| view! { <img class="room-queue-image" src=src alt="" loading="lazy"/> });
            let play_entry = entry.clone();
            let up_entry = entry.clone();
            let down_entry = entry.clone();
            view! {
                <li class="room-queue-row" class:playing=playing aria-current=playing.then_some("true")>
                    <button
                        class="room-queue-play"
                        type="button"
                        title=labels.play.clone()
                        disabled={playing || !editable}
                        on:click=move |_| sync_play_link::request(GroupRequest::SetEntry(play_entry.clone()))
                    >
                        <span class="room-queue-thumb">{picture}{icon("play")}</span>
                        <span class="room-queue-text">
                            <strong>{title}</strong>
                            <span class="muted">{detail}</span>
                        </span>
                    </button>
                    <span class="room-queue-actions" hidden=!editable>
                        <button
                            class="icon-button"
                            type="button"
                            title=labels.up.clone()
                            aria-label=labels.up.clone()
                            disabled={index == 0}
                            on:click=move |_| {
                                sync_play_link::request(GroupRequest::MoveEntry {
                                    entry: up_entry.clone(),
                                    index: index.saturating_sub(1),
                                });
                            }
                        >
                            <span class="room-arrow">"↑"</span>
                        </button>
                        <button
                            class="icon-button"
                            type="button"
                            title=labels.down.clone()
                            aria-label=labels.down.clone()
                            disabled={index + 1 >= count}
                            on:click=move |_| {
                                sync_play_link::request(GroupRequest::MoveEntry {
                                    entry: down_entry.clone(),
                                    index: index + 1,
                                });
                            }
                        >
                            <span class="room-arrow">"↓"</span>
                        </button>
                        <button
                            class="icon-button"
                            type="button"
                            title=labels.remove.clone()
                            aria-label=labels.remove.clone()
                            on:click=move |_| sync_play_link::request(GroupRequest::RemoveEntry(entry.clone()))
                        >
                            {icon("remove")}
                        </button>
                    </span>
                </li>
            }
        }
    };
    let empty = labels.empty.clone();
    let list = move || {
        let row_view = row_view.clone();
        match shown.get() {
            None => ().into_any(),
            Some(rows) if rows.is_empty() => {
                view! { <p class="muted">{empty.clone()}</p> }.into_any()
            }
            Some(rows) => view! {
                <ol class="room-queue-list">
                    {rows.into_iter().enumerate().map(row_view).collect_view()}
                </ol>
            }
            .into_any(),
        }
    };
    let member_list = move || {
        members
            .get()
            .into_iter()
            .map(|member| view! { <li>{member}</li> })
            .collect_view()
    };
    view! {
        <section class="room-queue" aria-label=labels.queue.clone()>
            <div class="room-queue-head">
                <h2 class="section-title">{labels.queue.clone()}</h2>
                <button
                    class="icon-button"
                    type="button"
                    hidden=!editable
                    title=labels.shuffle.clone()
                    aria-label=labels.shuffle.clone()
                    aria-pressed=move || shuffled().to_string()
                    on:click=move |_| sync_play_link::request(GroupRequest::Shuffle(!shuffled()))
                >
                    {icon("shuffle")}
                </button>
                <button
                    class="icon-button"
                    type="button"
                    hidden=!editable
                    title=repeat_label.clone()
                    aria-label=repeat_label
                    aria-pressed=move || (repeat() != Repeat::Off).to_string()
                    on:click=move |_| sync_play_link::request(GroupRequest::Repeat(repeat().cycled()))
                >
                    {repeat_icon}
                </button>
            </div>
            {list}
        </section>
        <aside class="room-side">
            <section class="room-group">
                <p class="room-group-name">
                    <span class="sync-play-title">{labels.title}</span>
                    " "
                    <strong>{target.with_value(|target| target.group_name.clone())}</strong>
                </p>
                <form method="post" action=leave_action>
                    <button class="button secondary" type="submit">{labels.leave}</button>
                </form>
            </section>
            <section class="room-members">
                <h2 class="section-title">{labels.members}</h2>
                <ul>{member_list}</ul>
            </section>
            {children()}
        </aside>
    }
}

/// Looks up the items of `update` not known yet.
async fn look_up(
    target: StoredValue<RoomTarget>,
    update: QueueUpdate,
    known: RwSignal<HashMap<String, RoomItem>>,
) {
    let mut ids: Vec<String> = update
        .entries
        .iter()
        .map(|entry| normalised(&entry.item_id))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.retain(|id| known.with_untracked(|known| !known.contains_key(id)));
    let (api, user_id) = target.with_value(|target| (target.api.clone(), target.user_id.clone()));
    for chunk in ids.chunks(LOOKUP_CHUNK) {
        let mut path = format!("Items?Ids={}&Fields=SeriesPrimaryImage", chunk.join(","));
        if !user_id.is_empty() {
            path.push_str(&format!("&UserId={user_id}"));
        }
        let Ok(answer) = api.get_json::<RoomItems>(&path).await else {
            return;
        };
        known.update(|known| {
            for item in answer.items {
                known.insert(normalised(&item.id), item);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels() -> RoomLabels {
        RoomLabels {
            minutes: "{0} min".to_owned(),
            ..RoomLabels::default()
        }
    }

    fn item(json: &str) -> RoomItem {
        serde_json::from_str(json).expect("an item")
    }

    #[test]
    fn an_episode_shows_its_series_then_number_name_and_length() {
        let episode = item(
            r#"{"Id":"ab","Name":"Pilot","SeriesName":"Show","ParentIndexNumber":1,
                "IndexNumber":2,"RunTimeTicks":14220000000,"SeriesId":"cd",
                "SeriesPrimaryImageTag":"t"}"#,
        );
        assert_eq!(
            episode.describe(&labels()),
            Description {
                title: "Show".to_owned(),
                detail: "S1:E2 · Pilot · 24 min".to_owned(),
            }
        );
        assert_eq!(
            episode.image().as_deref(),
            Some("Items/cd/Images/Primary?quality=90&tag=t&fillWidth=240"),
            "the series' poster without a still"
        );
    }

    #[test]
    fn a_film_shows_its_name_and_length() {
        let film = item(
            r#"{"Id":"ab","Name":"Film","RunTimeTicks":600000000,"ImageTags":{"Primary":"p"}}"#,
        );
        assert_eq!(
            film.describe(&labels()),
            Description {
                title: "Film".to_owned(),
                detail: "1 min".to_owned(),
            }
        );
        assert_eq!(
            film.image().as_deref(),
            Some("Items/ab/Images/Primary?quality=90&tag=p&fillWidth=240")
        );
    }

    #[test]
    fn ids_match_with_or_without_dashes() {
        assert_eq!(normalised("AB-cd"), "abcd");
    }
}
