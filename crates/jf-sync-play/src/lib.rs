//! SyncPlay groups without I/O (ADR 0064): the play queue, the members,
//! and the state machine that keeps them in step. Callers pass the time
//! into every call and send the [`Delivery`]s that come out.

mod group;
mod group_catch_up;
mod group_id;
mod group_requests;
mod guest_links;
mod member;
mod message;
mod play_queue;
mod playback;
mod request;
mod session_id;
mod sync_play_groups;
pub mod sync_play_settings;
mod ticks;

pub use group::CreatorPlayback;
pub use group::Group;
pub use group_id::GroupId;
pub use guest_links::GuestLink;
pub use guest_links::GuestLinkOptions;
pub use guest_links::GuestLinks;
pub use guest_links::GuestPass;
pub use guest_links::GuestRefusal;
pub use guest_links::NewGuest;
pub use member::CatchUp;
pub use member::Member;
pub use member::NewMember;
pub use member::SyncStatus;
pub use message::Command;
pub use message::CommandKind;
pub use message::Delivery;
pub use message::GroupInfo;
pub use message::GroupState;
pub use message::Message;
pub use message::QueueSnapshot;
pub use message::QueueUpdateReason;
pub use play_queue::PlayQueue;
pub use play_queue::PlaylistItemId;
pub use play_queue::QueueEntry;
pub use play_queue::QueueMode;
pub use play_queue::QueuedItem;
pub use play_queue::RepeatMode;
pub use play_queue::ShuffleMode;
pub use playback::Clock;
pub use playback::Playback;
pub use playback::Waiting;
pub use request::PlayerReport;
pub use request::Request;
pub use request::RequestKind;
pub use session_id::SessionId;
pub use sync_play_groups::ListedGroup;
pub use sync_play_groups::ListedGuestLink;
pub use sync_play_groups::SyncPlayGroups;
pub use sync_play_settings::SyncPlaySettings;
pub use ticks::Ticks;
