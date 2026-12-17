//! Thread priorities. Background work (scans, probes, pictures,
//! loudness, intro detection) runs at the lowest CPU priority, nice 19,
//! so playback and requests always come first. On Linux a thread's nice
//! value also sets its disk priority while none is set apart
//! (best-effort, level `(nice + 20) / 5`: 7, the lowest), so its reads
//! yield to streams as well. Children inherit both.

use std::io;

use tokio::process::Child;
use tokio::process::Command;

/// The nice value of background threads.
pub const BACKGROUND_NICE: i32 = 19;

/// Lowers the calling thread to [`BACKGROUND_NICE`]. An unprivileged
/// thread cannot raise it again: call it only on threads made for
/// background work. A failure is logged and ignored.
pub fn lower_current_thread() {
    #[cfg(target_os = "linux")]
    {
        // On Linux the nice value is per thread: `setpriority` with a
        // thread id sets that thread's alone.
        let thread = rustix::thread::gettid();
        if let Err(error) = rustix::process::setpriority_process(Some(thread), BACKGROUND_NICE) {
            tracing::debug!(%error, "cannot lower a background thread's priority");
        }
    }
}

/// Runs `work` on a new thread at background priority and waits for it,
/// blocking the caller (`work` may borrow). A panic in `work` is resumed
/// here.
///
/// # Panics
/// The system cannot start a thread.
pub fn run_lowered<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("foxden-background".to_owned())
            .spawn_scoped(scope, || {
                lower_current_thread();
                work()
            })
            .expect("the system starts a thread");
        match thread.join() {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// Starts `command` from a background-priority thread, so the child
/// (ffmpeg) and what it starts run at background priority.
///
/// # Errors
/// The command cannot start.
///
/// # Panics
/// Called outside a tokio runtime (as `Command::spawn` would).
pub fn spawn_lowered(command: &mut Command) -> io::Result<Child> {
    let runtime = tokio::runtime::Handle::current();
    run_lowered(|| {
        let _entered = runtime.enter();
        command.spawn()
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::process::Stdio;

    use super::*;

    fn own_nice() -> i32 {
        let thread = rustix::thread::gettid();
        rustix::process::getpriority_process(Some(thread)).expect("own priority")
    }

    #[test]
    fn work_runs_lowered_and_the_caller_keeps_its_priority() {
        let before = own_nice();
        let inside = run_lowered(own_nice);
        assert_eq!(inside, BACKGROUND_NICE, "the work's thread is lowered");
        assert_eq!(own_nice(), before, "the caller is untouched");
    }

    #[test]
    fn work_may_borrow() {
        let mut seen = Vec::new();
        run_lowered(|| seen.push(1));
        assert_eq!(seen, [1], "the work wrote into the borrowed vector");
    }

    #[test]
    #[should_panic(expected = "inside")]
    fn panics_reach_the_caller() {
        run_lowered(|| panic!("inside"));
    }

    #[tokio::test]
    async fn children_start_lowered() {
        let mut command = Command::new("nice");
        command.stdout(Stdio::piped());
        let output = spawn_lowered(&mut command)
            .expect("nice starts")
            .wait_with_output()
            .await
            .expect("nice ends");
        let niceness = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        assert_eq!(
            niceness,
            BACKGROUND_NICE.to_string(),
            "the child's niceness"
        );
    }
}
