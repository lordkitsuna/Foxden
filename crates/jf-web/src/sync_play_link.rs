//! `SyncPlayLink`: how the SyncPlay bar and the video player find each
//! other. Both are islands of the same WASM module, on different parts
//! of the page (the bar in the shell, the player in `<main>` or the
//! dock): the player attaches while it shows a group's entry, and the
//! bar reads its media element and hands it each step, or keeps the
//! entry to open for the next player to start; the player's requests
//! (play, pause, seek, its reports) go to the group through the bar.

use std::cell::RefCell;
use std::rc::Rc;

use web_sys::HtmlElement;
use web_sys::wasm_bindgen::JsCast;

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

/// The entry the next player opens, from a `PlayerStep::Load`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingLoad {
    pub item_id: String,
    pub entry: String,
    pub position: f64,
}

/// What the player asks of the group.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GroupRequest {
    /// Ready or buffering, with the media element's state.
    Report(ReportKind, MediaState),
    Unpause,
    Pause,
    /// To this many seconds.
    Seek(f64),
    /// The entry ended.
    NextItem,
}

#[derive(Default)]
struct Link {
    player: Option<PlayerHandle>,
    pending: Option<PendingLoad>,
    group: Option<Rc<dyn Fn(GroupRequest)>>,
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

fn player() -> Option<PlayerHandle> {
    LINK.with_borrow(|link| link.player.clone())
}

/// The attached player's media element, if it has media.
pub fn media() -> Option<MediaState> {
    player().and_then(|player| (player.media)())
}

/// The bar's side: the step to the player, if one is attached; else
/// false (and a `Load` is kept for the next player).
pub fn hand(step: PlayerStep) -> bool {
    if let Some(player) = player() {
        (player.step)(step);
        return true;
    }
    if let PlayerStep::Load {
        item_id,
        entry,
        position,
    } = step
    {
        let pending = PendingLoad {
            item_id,
            entry,
            position,
        };
        LINK.with_borrow_mut(|link| link.pending = Some(pending));
    }
    false
}

/// The bar's side: the player's requests go to `send` until
/// `leave_group`.
pub fn attach_group(send: Rc<dyn Fn(GroupRequest)>) {
    LINK.with_borrow_mut(|link| link.group = Some(send));
}

pub fn leave_group() {
    LINK.with_borrow_mut(|link| link.group = None);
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
pub fn open_item_page(item_id: &str) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let (Some(body), Ok(link)) = (document.body(), document.create_element("a")) else {
        return;
    };
    drop(link.set_attribute("href", &format!("web/item/{item_id}")));
    drop(link.set_attribute("data-autoplay", ""));
    if body.append_child(&link).is_ok()
        && let Ok(link) = link.dyn_into::<HtmlElement>()
    {
        link.click();
        link.remove();
    }
}
