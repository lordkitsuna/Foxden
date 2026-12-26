//! Thread priorities. Background work (scans, probes, pictures,
//! loudness, intro detection) runs at the lowest CPU priority, nice 19,
//! and on Linux in the idle I/O class, so playback and requests always
//! come first. The nice value alone only sets a disk priority within the
//! best-effort class (level `(nice + 20) / 5`, 7), which schedulers that
//! honour classes but not levels (mq-deadline, the default for many
//! disks) ignore; the idle class has the disk only when no one else
//! wants it. Children inherit both. `ioprio_set` is the one unsafe call
//! (ADR 0082): rustix does not wrap it.

/// The nice value of background threads.
pub const BACKGROUND_NICE: i32 = 19;

/// `IOPRIO_WHO_PROCESS`: `who` names a thread (0: the calling one).
#[cfg(target_os = "linux")]
const IOPRIO_WHO_PROCESS: libc::c_int = 1;
/// `who` for the calling thread.
#[cfg(target_os = "linux")]
const CALLING_THREAD: libc::c_int = 0;
/// `IOPRIO_CLASS_SHIFT`: the class sits above the 13 level bits.
#[cfg(target_os = "linux")]
const IOPRIO_CLASS_SHIFT: libc::c_int = 13;
/// `IOPRIO_CLASS_IDLE`.
#[cfg(target_os = "linux")]
const IOPRIO_CLASS_IDLE: libc::c_int = 3;

/// Lowers the calling thread to [`BACKGROUND_NICE`] and, on Linux, the
/// idle I/O class. An unprivileged thread cannot raise either again: call
/// it only on threads made for background work. A failure is logged and
/// ignored.
pub fn lower_current_thread() {
    #[cfg(target_os = "linux")]
    {
        // On Linux the nice value is per thread: `setpriority` with a
        // thread id sets that thread's alone.
        let thread = rustix::thread::gettid();
        if let Err(error) = rustix::process::setpriority_process(Some(thread), BACKGROUND_NICE) {
            tracing::debug!(%error, "cannot lower a background thread's priority");
        }
        if let Err(error) = set_idle_io_class() {
            tracing::debug!(%error, "cannot lower a background thread's disk priority");
        }
    }
}

/// Puts the calling thread in the idle I/O class (any user may).
#[cfg(target_os = "linux")]
#[expect(unsafe_code, reason = "rustix does not wrap ioprio_set")]
fn set_idle_io_class() -> std::io::Result<()> {
    let priority = IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT;
    // SAFETY: ioprio_set takes three integers and reads or writes no
    // memory of the caller's; `who` 0 is the calling thread.
    let result = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            CALLING_THREAD,
            priority,
        )
    };
    if result == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn own_nice() -> i32 {
        let thread = rustix::thread::gettid();
        rustix::process::getpriority_process(Some(thread)).expect("own priority")
    }

    /// The calling thread's I/O priority (class and level).
    #[expect(unsafe_code, reason = "rustix does not wrap ioprio_get")]
    fn own_io_priority() -> libc::c_long {
        // SAFETY: ioprio_get takes two integers and touches no memory of
        // the caller's; `who` 0 is the calling thread.
        let priority =
            unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, CALLING_THREAD) };
        assert!(priority >= 0, "ioprio_get answers: {priority}");
        priority
    }

    #[test]
    fn work_runs_lowered_and_the_caller_keeps_its_priority() {
        let before = own_nice();
        let inside = run_lowered(own_nice);
        assert_eq!(inside, BACKGROUND_NICE, "the work's thread is lowered");
        assert_eq!(own_nice(), before, "the caller is untouched");
    }

    #[test]
    fn work_runs_in_the_idle_io_class() {
        let before = own_io_priority();
        let inside = run_lowered(own_io_priority);
        assert_eq!(
            inside >> IOPRIO_CLASS_SHIFT,
            libc::c_long::from(IOPRIO_CLASS_IDLE),
            "the work's thread is in the idle class: {inside:#x}"
        );
        assert_eq!(own_io_priority(), before, "the caller is untouched");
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
}
