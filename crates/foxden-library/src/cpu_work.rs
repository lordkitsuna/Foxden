//! `cpu_bound`: CPU-bound scan work off the async worker threads.

use foxden_os::thread_priority;
use tokio::runtime::Handle;
use tokio::runtime::RuntimeFlavor;

/// Runs CPU-bound `work` at background priority (a thread of its own,
/// `thread_priority::run_lowered`) without holding up the other tasks
/// of an async worker thread (`block_in_place` on a multi-threaded
/// runtime; directly on a current-thread one, where that is not
/// allowed).
pub(crate) fn cpu_bound<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let multi_threaded = Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread);
    if multi_threaded {
        tokio::task::block_in_place(|| thread_priority::run_lowered(work))
    } else {
        thread_priority::run_lowered(work)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn cpu_bound_work_runs_on_either_runtime() {
        let multi = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .expect("runtime");
        let on_multi =
            multi.block_on(async { tokio::spawn(async { super::cpu_bound(|| 6 * 7) }).await });
        assert_eq!(on_multi.expect("the task ends"), 42, "multi-threaded");
        let single = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        assert_eq!(
            single.block_on(async { super::cpu_bound(|| 6 * 7) }),
            42,
            "current-thread"
        );
        assert_eq!(super::cpu_bound(|| 6 * 7), 42, "no runtime");
    }
}
