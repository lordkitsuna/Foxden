//! `SyncPlayLink`: how the SyncPlay bar and the video player find each
//! other. Both are islands of the same WASM module, on different parts
//! of the page (the bar in the shell, the player in `<main>` or the
//! dock): the player attaches while it shows a group's entry, and the
//! bar reads its media element and hands it each step, or keeps the
//! entry to open for the next player to start; the player's requests
//! (play, pause, seek, its reports) go to the group through the bar.
//! The music player (in the shell too) sees the group's queue, and takes
//! up a new entry no player is attached for when it is a track (P21.6).
//! The room page's island (`SyncPlayRoom`) sees the queue and members.

use std::cell::RefCell;
use std::rc::Rc;

use web_sys::HtmlElement;
use web_sys::wasm_bindgen::JsCast;

use crate::group_message::QueueUpdate;
use crate::music_queue::Repeat;
use crate::sync_play_follower::MediaState;
use crate::sync_play_follower::PlayerStep;
use crate::sync_play_follower::ReportKind;

/// The attached player's side. Shared (`Rc`): its functions are called
/// outside the link's borrow, so they may attach or leave themselves.
#[derive(Clone)]
pub struct PlayerHandle {
    /// The media element now (none before it has media).
    pub media: Rc<dyn Fn() -> Option<MediaState>>,
    /// Does a step.
    pub step: Rc<dyn Fn(PlayerStep)>,
}

/// The music player's side.
#[derive(Clone)]
pub struct MusicHandle {
    /// The group's queue changed.
    pub queue: Rc<dyn Fn(&QueueUpdate)>,
    /// A new entry no player is attached for: started if it is a track,
    /// else its page opens (`open_page`).
    pub load: Rc<dyn Fn(PendingLoad)>,
    /// An entry whose page was opening when the music player attached:
    /// started if it is a track and still pending, else left to the
    /// page's player.
    pub claim: Rc<dyn Fn(PendingLoad)>,
    /// The browser left the group.
    pub left: Rc<dyn Fn()>,
}

/// Hears the group's members.
pub type MembersListener = Rc<dyn Fn(&[String])>;

/// The room page's side (`SyncPlayRoom`).
#[derive(Clone)]
pub struct RoomHandle {
    /// The group's queue changed.
    pub queue: Rc<dyn Fn(&QueueUpdate)>,
    /// The group's members changed.
    pub members: MembersListener,
}

/// The entry the next player opens, from a `PlayerStep::Load`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingLoad {
    pub item_id: String,
    pub entry: String,
    pub position: f64,
}

/// What the player asks of the group.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupRequest {
    /// Ready or buffering, with the media element's state.
    Report(ReportKind, MediaState),
    Unpause,
    Pause,
    /// To this many seconds.
    Seek(f64),
    /// The entry ended, or "next".
    NextItem,
    PreviousItem,
    /// Play this queue entry (`PlaylistItemId`).
    SetEntry(String),
    RemoveEntry(String),
    MoveEntry {
        entry: String,
        index: usize,
    },
    Shuffle(bool),
    Repeat(Repeat),
    /// A new queue of these items, from `index`.
    NewQueue {
        item_ids: Vec<String>,
        index: usize,
    },
    /// These items after the current one (`next`) or at the end.
    Queue {
        item_ids: Vec<String>,
        next: bool,
    },
}

#[derive(Default)]
struct Link {
    player: Option<PlayerHandle>,
    pending: Option<PendingLoad>,
    group: Option<Rc<dyn Fn(GroupRequest)>>,
    music: Option<MusicHandle>,
    /// The group's last queue, for a music player attaching later.
    queue: Option<QueueUpdate>,
    /// The group's members, for a room attaching later.
    members: Vec<String>,
    room: Option<RoomHandle>,
    /// Where an entry is watched (`web/syncplay/room` or a guest's
    /// `web/guest/item`).
    watch_pages: &'static str,
}

thread_local! {
    static LINK: RefCell<Link> = RefCell::new(Link::default());
}

/// The player's side: steps go to it until `leave_player`.
pub fn attach_player(handle: PlayerHandle) {
    LINK.with_borrow_mut(|link| link.player = Some(handle));
}

pub fn leave_player() {
    LINK.with_borrow_mut(|link| link.player = None);
}

/// The entry a player starting now should open, if the group asked for
/// one (taken: only the first player opens it).
pub fn take_pending() -> Option<PendingLoad> {
    LINK.with_borrow_mut(|link| link.pending.take())
}

/// Takes the pending entry if it is still `entry`; whether it was.
pub fn take_pending_entry(entry: &str) -> bool {
    LINK.with_borrow_mut(|link| {
        let matches = link
            .pending
            .as_ref()
            .is_some_and(|pending| pending.entry == entry);
        if matches {
            link.pending = None;
        }
        matches
    })
}

fn player() -> Option<PlayerHandle> {
    LINK.with_borrow(|link| link.player.clone())
}

/// The attached player's media element, if it has media.
pub fn media() -> Option<MediaState> {
    player().and_then(|player| (player.media)())
}

/// The bar's side: the step to the player, if one is attached; else a
/// new entry goes to the music player, or its page opens.
pub fn hand(step: PlayerStep) {
    if let Some(player) = player() {
        (player.step)(step);
        return;
    }
    let PlayerStep::Load {
        item_id,
        entry,
        position,
    } = step
    else {
        return;
    };
    let pending = PendingLoad {
        item_id,
        entry,
        position,
    };
    match music() {
        Some(music) => (music.load)(pending),
        None => open_page(pending),
    }
}

/// Opens the page of `pending`'s item, whose player starts it.
pub fn open_page(pending: PendingLoad) {
    let item_id = pending.item_id.clone();
    LINK.with_borrow_mut(|link| link.pending = Some(pending));
    open_item_page(&item_id);
}

fn music() -> Option<MusicHandle> {
    LINK.with_borrow(|link| link.music.clone())
}

/// The music player's side, while it lives. A player hydrating after
/// the group handed out an entry (its page opening, no player there yet)
/// takes it: a track plays here, anything else goes on to its page.
pub fn attach_music(handle: MusicHandle) {
    let (queue, pending) = LINK.with_borrow_mut(|link| {
        link.music = Some(handle.clone());
        (link.queue.clone(), link.pending.clone())
    });
    if let Some(update) = queue {
        (handle.queue)(&update);
    }
    if let Some(pending) = pending {
        (handle.claim)(pending);
    }
}

/// The music player is gone (its island was removed).
pub fn leave_music() {
    LINK.with_borrow_mut(|link| link.music = None);
}

/// The bar's side: the group's queue changed.
pub fn queue_changed(update: &QueueUpdate) {
    LINK.with_borrow_mut(|link| link.queue = Some(update.clone()));
    if let Some(music) = music() {
        (music.queue)(update);
    }
    if let Some(room) = room() {
        (room.queue)(update);
    }
}

/// The bar's side: the group's members changed.
pub fn members_changed(members: &[String]) {
    LINK.with_borrow_mut(|link| link.members = members.to_vec());
    if let Some(room) = room() {
        (room.members)(members);
    }
}

fn room() -> Option<RoomHandle> {
    LINK.with_borrow(|link| link.room.clone())
}

/// The room's side, while it lives: given the group's last queue and
/// members at once.
pub fn attach_room(handle: RoomHandle) {
    let (queue, members) = LINK.with_borrow_mut(|link| {
        link.room = Some(handle.clone());
        (link.queue.clone(), link.members.clone())
    });
    if let Some(update) = queue {
        (handle.queue)(&update);
    }
    (handle.members)(&members);
}

/// The room is gone (its island was removed).
pub fn leave_room() {
    LINK.with_borrow_mut(|link| link.room = None);
}

/// The bar's side: the player's requests go to `send` until
/// `leave_group`.
pub fn attach_group(send: Rc<dyn Fn(GroupRequest)>, watch_pages: &'static str) {
    LINK.with_borrow_mut(|link| {
        link.group = Some(send);
        link.watch_pages = watch_pages;
    });
}

pub fn leave_group() {
    LINK.with_borrow_mut(|link| {
        link.group = None;
        link.queue = None;
        link.members.clear();
    });
    if let Some(music) = music() {
        (music.left)();
    }
}

/// Whether the browser is in a group (a bar is attached).
pub fn in_group() -> bool {
    LINK.with_borrow(|link| link.group.is_some())
}

/// The player's request to the group (dropped without a bar).
pub fn request(request: GroupRequest) {
    let group = LINK.with_borrow(|link| link.group.clone());
    if let Some(group) = group {
        group(request);
    }
}

/// Opens the page of `item_id` through the page swapper, asking its
/// player to start (`data-autoplay`, as "Up next" does).
fn open_item_page(item_id: &str) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let (Some(body), Ok(link)) = (document.body(), document.create_element("a")) else {
        return;
    };
    let pages = LINK.with_borrow(|link| link.watch_pages);
    let pages = if pages.is_empty() { "web/item" } else { pages };
    drop(link.set_attribute("href", &format!("{pages}/{item_id}")));
    drop(link.set_attribute("data-autoplay", ""));
    if body.append_child(&link).is_ok()
        && let Ok(link) = link.dyn_into::<HtmlElement>()
    {
        link.click();
        link.remove();
    }
}
