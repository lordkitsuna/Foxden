//! `SyncPlaySettings`, and the timings of the group logic.

use chrono::TimeDelta;

/// Server settings for every group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncPlaySettings {
    /// Jellyfin's behaviour: the group pauses while a member buffers or
    /// joins (bounded here: after `STALL_GRACE`, for at most
    /// `LONG_WAIT`). Off: the group plays on and the member catches up.
    pub wait_for_everyone: bool,
}

/// How long a new item or a seek waits for every member.
pub const FIRST_LOAD_WAIT: TimeDelta = TimeDelta::seconds(15);
/// How long waiting for everyone waits for one member.
pub const LONG_WAIT: TimeDelta = TimeDelta::seconds(60);
/// A buffering member pauses a group that waits for everyone only after
/// this long.
pub const STALL_GRACE: TimeDelta = TimeDelta::seconds(2);
/// A disconnected member stays in its group this long.
pub const DISCONNECT_GRACE: TimeDelta = TimeDelta::seconds(60);
/// A member that keeps missing plays on its own this long.
pub const ON_ITS_OWN: TimeDelta = TimeDelta::seconds(60);
/// A catch-up seek without the member's answer counts as missed after
/// this long.
pub const CATCH_UP_TIMEOUT: TimeDelta = TimeDelta::seconds(20);
/// Misses in a row before a member plays on its own.
pub const MISSES_ALLOWED: u32 = 3;
/// Position corrections while waiting before a member's report is taken
/// as it is.
pub const CORRECTIONS_ALLOWED: u32 = 3;
