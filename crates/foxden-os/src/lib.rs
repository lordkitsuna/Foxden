//! Linux facilities the server uses where the kernel offers more than
//! the portable path. Foxden runs as a Linux server: the
//! crate builds on Unix systems, where the Linux-only parts do nothing
//! (Windows is not a server target, user decision 2026-12-17).

pub mod background;
mod confinement;
pub mod folder_move;
pub mod heap_trim;
pub mod journal_stream;
pub mod open_files;
pub mod path_errors;
pub mod process_lock;
pub mod readahead;
mod systemd_notifier;
pub mod thread_priority;

pub use confinement::Confinement;
pub use confinement::Priority;
pub use process_lock::LockOutcome;
pub use process_lock::ProcessLock;
pub use systemd_notifier::Notice;
pub use systemd_notifier::SystemdNotifier;
pub use systemd_notifier::watchdog_interval;
