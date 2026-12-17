//! The background runtime: a tokio runtime of its own whose threads
//! all run at background priority ([`thread_priority`]), for blocking
//! work no one waits on interactively. Its blocking pool grows and
//! shrinks like the main runtime's; the main runtime's threads keep
//! their priority (a lowered thread cannot be raised again).

use std::sync::OnceLock;

use tokio::runtime::Builder;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::thread_priority;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// The runtime, started at first use and never stopped.
fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .thread_name("foxden-background")
            .on_thread_start(thread_priority::lower_current_thread)
            .enable_all()
            .build()
            .expect("the system starts the background runtime's threads")
    })
}

/// `tokio::spawn` on the background runtime: `future` and the blocking
/// work it starts run at background priority. As there, dropping the
/// handle does not stop it. I/O the future opens (sockets, pipes) is
/// driven by the background runtime: keep what requests use apart.
///
/// # Panics
/// The system cannot start the background runtime (at first use).
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(future)
}

/// `tokio::task::spawn_blocking` on a background-priority thread. As
/// there, dropping the handle does not stop the work.
///
/// # Panics
/// The system cannot start the background runtime (at first use).
pub fn spawn_blocking<F, T>(work: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    runtime().spawn_blocking(work)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blocking_work_runs_at_background_priority() {
        let nice = spawn_blocking(|| {
            let thread = rustix::thread::gettid();
            rustix::process::getpriority_process(Some(thread)).expect("own priority")
        })
        .await
        .expect("the work ends");
        assert_eq!(
            nice,
            thread_priority::BACKGROUND_NICE,
            "the pool's thread is lowered"
        );
    }

    #[tokio::test]
    async fn futures_run_at_background_priority() {
        let nice = spawn(async {
            let thread = rustix::thread::gettid();
            rustix::process::getpriority_process(Some(thread)).expect("own priority")
        })
        .await
        .expect("the future ends");
        assert_eq!(
            nice,
            thread_priority::BACKGROUND_NICE,
            "the worker is lowered"
        );
    }
}
