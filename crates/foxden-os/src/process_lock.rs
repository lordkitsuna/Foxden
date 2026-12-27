//! `ProcessLock`: the whole server under Landlock, so that no bug or
//! exploited parser can change the media or start a program dropped on
//! disk. Only writing and executing are restricted: reading stays open
//! (libraries added later need nothing), writes are allowed below the
//! folders named (the server's own) and `/dev`, and programs start only
//! from the system's folders and those named (ffmpeg's, the server's).
//!
//! Landlock binds the calling thread and every thread and child it
//! starts afterwards, and a restriction is never lifted (an `exec` keeps
//! it): apply the lock first thing in `main`, before any other thread
//! exists. Kernels without Landlock (before 5.13, or with it switched
//! off) run unlocked, with a warning.

use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// Set once a lock is in force.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Where system programs and their loaders live.
const SYSTEM_PROGRAMS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/opt",
    "/nix/store",
    "/run/current-system",
];

/// The folders the server may write below and start programs from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessLock {
    writes: Vec<PathBuf>,
    programs: Vec<PathBuf>,
}

/// What `ProcessLock::apply` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockOutcome {
    /// Writes and program starts are restricted (perhaps only some of
    /// the rights, on an older kernel).
    Locked,
    /// The kernel has no Landlock: nothing is restricted.
    Unsupported,
    /// `FOXDEN_SANDBOX=off`.
    Off,
    /// The kernel has Landlock but refused the lock: nothing is
    /// restricted. The error, for the caller to log (the lock comes
    /// before logging starts).
    Failed(String),
}

impl ProcessLock {
    /// A lock allowing writes to the temporary folder and `/dev`, and
    /// programs from the system's folders; add the server's own.
    #[must_use]
    pub fn new() -> Self {
        Self {
            writes: vec![std::env::temp_dir(), PathBuf::from("/dev")],
            programs: SYSTEM_PROGRAMS.iter().map(PathBuf::from).collect(),
        }
    }

    /// Allows writing below `folder`.
    #[must_use]
    pub fn write(mut self, folder: &Path) -> Self {
        self.writes.push(folder.to_path_buf());
        self
    }

    /// Allows starting the programs in the folder of `program` (after
    /// following links, as `exec` does).
    #[must_use]
    pub fn programs_beside(mut self, program: &Path) -> Self {
        let program = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
        if let Some(folder) = program.parent() {
            self.programs.push(folder.to_path_buf());
        }
        self
    }

    /// Locks the calling thread and all it starts from now on; folders
    /// that do not exist are left out. Call it before any other thread
    /// starts. `FOXDEN_SANDBOX=off` skips it.
    #[must_use]
    pub fn apply(&self) -> LockOutcome {
        if std::env::var("FOXDEN_SANDBOX").is_ok_and(|value| value == "off") {
            return LockOutcome::Off;
        }
        self.restrict()
    }

    #[cfg(target_os = "linux")]
    fn restrict(&self) -> LockOutcome {
        use landlock::ABI;
        use landlock::AccessFs;
        use landlock::Ruleset;
        use landlock::RulesetAttr;
        use landlock::RulesetCreatedAttr;
        use landlock::RulesetStatus;

        // The newest ABI checked here; older kernels get what they have.
        // Later ABIs add no write right: only V9's Unix socket resolving,
        // which would cut the server off from a database socket.
        let abi = ABI::V6;
        let write = AccessFs::from_write(abi);
        let restricted = Ruleset::default()
            .handle_access(write | AccessFs::Execute)
            .and_then(Ruleset::create)
            .and_then(|ruleset| {
                ruleset.add_rules(landlock::path_beneath_rules(&self.writes, write))
            })
            .and_then(|ruleset| {
                ruleset.add_rules(landlock::path_beneath_rules(
                    &self.programs,
                    AccessFs::Execute,
                ))
            })
            .and_then(|ruleset| ruleset.restrict_self());
        match restricted {
            Ok(status) if status.ruleset == RulesetStatus::NotEnforced => LockOutcome::Unsupported,
            Ok(_) => {
                ACTIVE.store(true, Ordering::Relaxed);
                LockOutcome::Locked
            }
            Err(error) => LockOutcome::Failed(error.to_string()),
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[expect(clippy::unused_self, reason = "the Linux build uses it")]
    fn restrict(&self) -> LockOutcome {
        LockOutcome::Unsupported
    }
}

/// Whether this process runs under a `ProcessLock`: only its own
/// folders are writable. Nothing decides on it what the server does with
/// the media: the server never writes them either way (ADR 0070), and
/// the lock is the defence in depth.
#[must_use]
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::io;
    use std::process::Command;

    use super::*;

    #[test]
    fn writes_and_programs_stay_where_allowed() {
        let allowed = tempfile_folder("allowed");
        let other = tempfile_folder("other");
        let copied = other.join("true");
        std::fs::copy("/usr/bin/true", &copied).expect("a program to copy");
        let lock = ProcessLock {
            writes: vec![allowed.clone()],
            programs: SYSTEM_PROGRAMS.iter().map(PathBuf::from).collect(),
        };
        // Landlock binds the thread that asks, so a thread of its own
        // keeps the test runner free.
        let (outcome, results) = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let outcome = lock.restrict();
                    let inside = std::fs::write(allowed.join("file"), b"x");
                    let outside = std::fs::write(other.join("file"), b"x");
                    let removed = std::fs::remove_file(&copied);
                    let read = std::fs::read(&copied).map(|_| ());
                    let system = Command::new("/usr/bin/true").status().map(|_| ());
                    let dropped = Command::new(&copied).status().map(|_| ());
                    (outcome, [inside, outside, removed, read, system, dropped])
                })
                .join()
                .expect("the thread ends")
        });
        assert!(
            std::fs::write(other.join("after"), b"x").is_ok(),
            "the caller is not locked"
        );
        drop(std::fs::remove_dir_all(&allowed));
        drop(std::fs::remove_dir_all(&other));
        if outcome != LockOutcome::Locked {
            return;
        }
        let [inside, outside, removed, read, system, dropped] = results;
        let denied = |result: &io::Result<()>| {
            result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
        };
        assert!(inside.is_ok(), "{inside:?}");
        assert!(denied(&outside), "{outside:?}");
        assert!(denied(&removed), "{removed:?}");
        assert!(read.is_ok(), "reading stays open: {read:?}");
        assert!(system.is_ok(), "{system:?}");
        assert!(denied(&dropped), "{dropped:?}");
    }

    fn tempfile_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("foxden-lock-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        folder
    }
}
