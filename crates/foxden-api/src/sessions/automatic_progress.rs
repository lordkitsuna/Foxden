//! `AutomaticProgress`: Jellyfin's `SessionInfo.StartAutomaticProgress`.
//! Between a session's reports, every second its position moves on by a
//! second (unless paused, and never to the run time or past it) as an
//! automatic progress report: no check-in, no user data, a session list
//! only for subscribers that are due. Each report starts the clock again;
//! a stop or the session's end stops it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;

use foxden_model::generated::objects::PlaybackProgressInfo;
use tokio::task::AbortHandle;
use tokio::task::Id;

use crate::AppState;
use crate::sessions::session_playback;

/// `_progressTimer`'s period.
const TICK: Duration = Duration::from_secs(1);
/// `ProgressIncrement`: one second in ticks.
const INCREMENT: i64 = 10_000_000;

/// A session's running clock.
#[derive(Debug)]
struct Clock {
    task: Id,
    handle: AbortHandle,
}

/// The sessions' clocks, by session id.
#[derive(Debug, Default)]
pub struct AutomaticProgress {
    clocks: Mutex<HashMap<String, Clock>>,
}

impl AutomaticProgress {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Clock>> {
        self.clocks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `StartAutomaticProgress`: the session's clock starts again from
    /// `info` (its `Item` gives the run time).
    pub fn start(&self, state: &AppState, session_id: &str, info: PlaybackProgressInfo) {
        let task = tokio::spawn(run(state.clone(), session_id.to_owned(), info));
        let clock = Clock {
            task: task.id(),
            handle: task.abort_handle(),
        };
        if let Some(old) = self.lock().insert(session_id.to_owned(), clock) {
            old.handle.abort();
        }
    }

    /// `StopAutomaticProgress`.
    pub fn stop(&self, session_id: &str) {
        if let Some(clock) = self.lock().remove(session_id) {
            clock.handle.abort();
        }
    }

    /// Whether the session's clock runs.
    #[must_use]
    pub fn is_running(&self, session_id: &str) -> bool {
        self.lock().contains_key(session_id)
    }

    /// The clock `task` ended by itself (its session is gone).
    fn forget(&self, session_id: &str, task: Id) {
        let mut clocks = self.lock();
        if clocks
            .get(session_id)
            .is_some_and(|clock| clock.task == task)
        {
            clocks.remove(session_id);
        }
    }
}

/// The next automatic position, if the clock moves at all
/// (`OnProgressTimerCallback`).
fn next_position(info: &PlaybackProgressInfo) -> Option<i64> {
    if info.is_paused {
        return None;
    }
    let position = info.position_ticks.unwrap_or(0).max(0) + INCREMENT;
    let run_time = info.item.as_ref().and_then(|item| item.run_time_ticks);
    if run_time.is_some_and(|run_time| position >= run_time) {
        return None;
    }
    Some(position)
}

/// The clock of `session_id`, until its session is gone (also while it
/// is paused: a session can end without a stop report).
async fn run(state: AppState, session_id: String, mut info: PlaybackProgressInfo) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    loop {
        ticks.tick().await;
        let Some(position) = next_position(&info) else {
            if state.sessions.contains(&session_id) {
                continue;
            }
            break;
        };
        info.position_ticks = Some(position);
        if !session_playback::report_automatic(&state, &session_id, &info) {
            break;
        }
    }
    if let Some(task) = tokio::task::try_id() {
        state.automatic_progress.forget(&session_id, task);
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::BaseItemDto;
    use foxden_model::generated::objects::PlaybackProgressInfo;

    use super::next_position;

    #[test]
    fn the_clock_moves_a_second_unless_paused_or_at_the_end() {
        let mut info = PlaybackProgressInfo {
            position_ticks: Some(-5),
            ..PlaybackProgressInfo::default()
        };
        assert_eq!(next_position(&info), Some(10_000_000), "from 0");
        info.position_ticks = Some(25_000_000);
        info.item = Some(BaseItemDto {
            run_time_ticks: Some(35_000_000),
            ..BaseItemDto::default()
        });
        assert_eq!(next_position(&info), None, "not to the run time");
        info.position_ticks = Some(20_000_000);
        assert_eq!(next_position(&info), Some(30_000_000), "before it");
        info.is_paused = true;
        assert_eq!(next_position(&info), None, "paused");
    }
}
