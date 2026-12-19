//! `Confinement`: how a child process (ffmpeg) is started: its CPU
//! priority and, on Linux, a Landlock sandbox. ffmpeg parses media no
//! one vetted; confined, an exploit in it can read only the system's
//! libraries and what the job names (the media's folder, the server's
//! own folders), write only the job's output folder, and open no TCP
//! connection unless the job reads from the network.
//!
//! Landlock confines the thread that asks for it and the processes it
//! starts, for good: the child is started from a thread made for it
//! ([`thread_priority::run_lowered`] for background work), so no thread
//! of the server is ever confined. On a kernel without Landlock (or
//! with `FOXDEN_SANDBOX=off`) the child starts unconfined.

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;

use tokio::process::Child;
use tokio::process::Command;

use crate::thread_priority;

/// The child's CPU priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// As the server: playback, transcodes.
    Normal,
    /// Nice 19: work no one waits on ([`thread_priority`]).
    Background,
}

/// Where the child may read and write, and whether it may use TCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confinement {
    priority: Priority,
    reads: Vec<PathBuf>,
    writes: Vec<PathBuf>,
    network: bool,
}

/// What the system's programs need to run: libraries, configuration,
/// devices (the GPU), `/proc` and `/sys`, and font caches.
const SYSTEM_READS: &[&str] = &[
    "/usr",
    "/lib",
    "/lib32",
    "/lib64",
    "/bin",
    "/sbin",
    "/etc",
    "/opt",
    "/proc",
    "/sys",
    "/var/cache/fontconfig",
    "/nix/store",
    "/run/opengl-driver",
];

/// The devices a child may write to and send ioctls to: `/dev/null`,
/// shared memory and the GPU's nodes (DRM, AMD's compute and DMA buffer
/// nodes, NVIDIA's `/dev/nvidia*`), never disks or terminals.
fn device_writes() -> Vec<PathBuf> {
    let mut devices: Vec<PathBuf> = [
        "/dev/null",
        "/dev/shm",
        "/dev/dri",
        "/dev/kfd",
        "/dev/dma_heap",
        "/dev/udmabuf",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Ok(entries) = std::fs::read_dir("/dev") {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("nvidia") {
                devices.push(entry.path());
            }
        }
    }
    devices
}

impl Confinement {
    /// A child running `program`: it may read the system's files and
    /// the program's own folder, and nothing else yet; no TCP.
    #[must_use]
    pub fn for_program(program: &Path, priority: Priority) -> Self {
        let mut reads: Vec<PathBuf> = SYSTEM_READS.iter().map(PathBuf::from).collect();
        let program = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
        if let Some(folder) = program.parent() {
            reads.push(folder.to_path_buf());
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            reads.push(home.join(".cache/fontconfig"));
            reads.push(home.join(".local/share/fonts"));
            reads.push(home.join(".fonts"));
        }
        Self {
            priority,
            reads,
            writes: Vec::new(),
            network: false,
        }
    }

    /// Lets the child read `path` and what is below it.
    #[must_use]
    pub fn read(mut self, path: impl Into<PathBuf>) -> Self {
        self.reads.push(path.into());
        self
    }

    /// Lets the child read the folder holding `file` (and what is below
    /// it: subtitles and fonts beside the media).
    #[must_use]
    pub fn read_folder_of(self, file: &Path) -> Self {
        match file.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => self.read(folder),
            _ => self.read(file),
        }
    }

    /// Lets the child create, change and delete files below `path`.
    #[must_use]
    pub fn write(mut self, path: impl Into<PathBuf>) -> Self {
        self.writes.push(path.into());
        self
    }

    /// Lets the child use TCP (its input is a URL).
    #[must_use]
    pub const fn with_network(mut self) -> Self {
        self.network = true;
        self
    }

    /// Starts `command` confined.
    ///
    /// # Errors
    /// The command cannot start.
    ///
    /// # Panics
    /// Called outside a tokio runtime (as `Command::spawn` would).
    pub fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        let runtime = tokio::runtime::Handle::current();
        self.on_own_thread(|| {
            let _entered = runtime.enter();
            command.spawn()
        })
    }

    /// Starts a blocking `std` command confined.
    ///
    /// # Errors
    /// The command cannot start.
    pub fn spawn_std(
        &self,
        command: &mut std::process::Command,
    ) -> io::Result<std::process::Child> {
        self.on_own_thread(|| command.spawn())
    }

    /// Runs `start` on a thread made for it, lowered and confined as
    /// this says.
    fn on_own_thread<T: Send>(
        &self,
        start: impl FnOnce() -> io::Result<T> + Send,
    ) -> io::Result<T> {
        let confine = || {
            if sandbox_enabled() {
                self.restrict_current_thread();
            }
            start()
        };
        match self.priority {
            Priority::Background => thread_priority::run_lowered(confine),
            Priority::Normal => std::thread::scope(|scope| {
                let thread = std::thread::Builder::new()
                    .name("foxden-child".to_owned())
                    .spawn_scoped(scope, confine)?;
                match thread.join() {
                    Ok(started) => started,
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }),
        }
    }

    /// Applies the Landlock rules to the calling thread (for good). A
    /// failure is logged, and the child then starts unconfined.
    #[cfg(target_os = "linux")]
    fn restrict_current_thread(&self) {
        match self.landlock() {
            Ok(status) => {
                if status.ruleset == landlock::RulesetStatus::NotEnforced {
                    log_unconfined_once("the kernel has no Landlock");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "cannot confine a child process; it starts unconfined");
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn restrict_current_thread(&self) {
        log_unconfined_once("Landlock is Linux only");
    }

    #[cfg(target_os = "linux")]
    fn landlock(&self) -> Result<landlock::RestrictionStatus, landlock::RulesetError> {
        use landlock::ABI;
        use landlock::Access;
        use landlock::AccessFs;
        use landlock::AccessNet;
        use landlock::Ruleset;
        use landlock::RulesetAttr;
        use landlock::RulesetCreatedAttr;
        use landlock::Scope;

        // The newest ABI checked here; older kernels get what they have.
        // V9 keeps the child from connecting to Unix sockets outside its
        // folders (the database's, a desktop session's), V10 from UDP.
        let abi = ABI::V10;
        let mut ruleset = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))?
            .scope(Scope::from_all(abi))?;
        if !self.network {
            ruleset = ruleset.handle_access(AccessNet::from_all(abi))?;
        }
        let read = AccessFs::from_read(abi);
        let all = AccessFs::from_all(abi);
        ruleset
            .create()?
            .add_rules(landlock::path_beneath_rules(&self.reads, read))?
            // Devices are read (`/dev/urandom`); only the GPU's nodes and
            // `/dev/null` are written to (and take ioctls).
            .add_rules(landlock::path_beneath_rules(["/dev"], read))?
            .add_rules(landlock::path_beneath_rules(device_writes(), all))?
            .add_rules(landlock::path_beneath_rules(&self.writes, all))?
            .restrict_self()
    }
}

/// Whether children are confined: `FOXDEN_SANDBOX=off` turns it off,
/// for a system where a confined ffmpeg fails.
fn sandbox_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let off = std::env::var("FOXDEN_SANDBOX").is_ok_and(|value| value == "off");
        if off {
            tracing::warn!("FOXDEN_SANDBOX=off: ffmpeg runs unconfined");
        }
        !off
    })
}

fn log_unconfined_once(why: &str) {
    static LOGGED: OnceLock<()> = OnceLock::new();
    LOGGED.get_or_init(|| tracing::info!("ffmpeg runs unconfined: {why}"));
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::process::Stdio;

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("foxden-confine-{}-{name}", std::process::id()));
        drop(std::fs::remove_dir_all(&folder));
        std::fs::create_dir_all(&folder).expect("a temporary folder");
        folder
    }

    fn shell(confinement: &Confinement, script: &str) -> bool {
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        confinement
            .spawn_std(&mut command)
            .expect("sh starts")
            .wait()
            .expect("sh ends")
            .success()
    }

    #[test]
    fn reads_and_writes_stay_where_allowed() {
        let media = folder("media");
        let output = folder("output");
        let elsewhere = folder("elsewhere");
        std::fs::write(media.join("video.mkv"), "video").expect("a media file");
        std::fs::write(elsewhere.join("secret"), "secret").expect("a file elsewhere");
        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Normal)
            .read_folder_of(&media.join("video.mkv"))
            .write(&output);
        let media_file = media.join("video.mkv").display().to_string();
        let secret = elsewhere.join("secret").display().to_string();
        assert!(
            shell(&confinement, &format!("cat {media_file}")),
            "the media is readable"
        );
        assert!(
            shell(
                &confinement,
                &format!("echo x > {}/segment.ts", output.display())
            ),
            "the output folder is writable"
        );
        assert!(
            !shell(&confinement, &format!("cat {secret}")),
            "elsewhere is not readable"
        );
        assert!(
            !shell(
                &confinement,
                &format!("echo x > {}/written", media.display())
            ),
            "the media's folder is not writable"
        );
        for path in [&media, &output, &elsewhere] {
            drop(std::fs::remove_dir_all(path));
        }
    }

    #[test]
    fn tcp_needs_the_network_allowed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
        let port = listener.local_addr().expect("its address").port();
        let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
        let bash = Path::new("/bin/bash");
        if !bash.exists() {
            return;
        }
        let run = |confinement: &Confinement| {
            let mut command = std::process::Command::new(bash);
            command
                .args(["-c", &connect])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            confinement
                .spawn_std(&mut command)
                .expect("bash starts")
                .wait()
                .expect("bash ends")
                .success()
        };
        let closed = Confinement::for_program(bash, Priority::Normal);
        assert!(!run(&closed), "no TCP without the network");
        assert!(run(&closed.with_network()), "TCP with the network");
    }

    /// UDP and Unix sockets outside the child's folders are closed to it
    /// (Landlock ABI 9 and 10; skipped on older kernels).
    #[test]
    fn udp_and_unix_sockets_are_closed() {
        use landlock::RulesetAttr;

        let folder = folder("sockets");
        let socket = folder.join("server.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").expect("a UDP socket");
        let port = udp.local_addr().expect("its address").port();
        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Normal);
        let connected = confinement
            .on_own_thread(|| std::os::unix::net::UnixStream::connect(&socket).map(drop));
        if kernel_handles(|ruleset| ruleset.handle_access(landlock::AccessFs::ResolveUnix)) {
            assert!(
                connected.is_err(),
                "Unix socket outside the child's folders"
            );
        }
        let sent = confinement.on_own_thread(|| {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
            socket.send_to(b"x", ("127.0.0.1", port)).map(drop)
        });
        if kernel_handles(|ruleset| ruleset.handle_access(landlock::AccessNet::ConnectSendUdp)) {
            assert!(sent.is_err(), "UDP without the network");
        }
        let allowed = confinement
            .write(&folder)
            .on_own_thread(|| std::os::unix::net::UnixStream::connect(&socket).map(drop));
        assert!(allowed.is_ok(), "a socket in a folder it may write to");
        drop(std::fs::remove_dir_all(&folder));
    }

    #[test]
    fn devices_are_read_and_only_some_written() {
        use landlock::RulesetAttr;

        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Normal);
        assert!(shell(&confinement, "echo x > /dev/null"), "/dev/null");
        assert!(
            shell(&confinement, "head -c 4 /dev/urandom > /dev/null"),
            "/dev/urandom is read"
        );
        if kernel_handles(|ruleset| ruleset.handle_access(landlock::AccessFs::WriteFile)) {
            assert!(
                !shell(&confinement, "echo x > /dev/zero"),
                "other devices are not written"
            );
        }
    }

    /// Whether the running kernel's Landlock can restrict what `handle`
    /// adds to a ruleset.
    fn kernel_handles(
        handle: impl FnOnce(landlock::Ruleset) -> Result<landlock::Ruleset, landlock::RulesetError>,
    ) -> bool {
        use landlock::CompatLevel;
        use landlock::Compatible;
        use landlock::Ruleset;

        handle(Ruleset::default().set_compatibility(CompatLevel::HardRequirement))
            .and_then(Ruleset::create)
            .is_ok()
    }

    #[test]
    fn background_children_are_lowered_and_the_caller_is_not_confined() {
        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Background);
        assert!(
            shell(&confinement, r#"test "$(nice)" = 19"#),
            "the child runs at nice 19"
        );
        let elsewhere = folder("caller");
        std::fs::write(elsewhere.join("file"), "x").expect("the caller still writes anywhere");
        drop(std::fs::remove_dir_all(&elsewhere));
    }
}
