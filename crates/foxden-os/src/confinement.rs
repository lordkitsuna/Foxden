//! `Confinement`: how a child process (ffmpeg) is started: its CPU
//! priority, its environment and, on Linux, a Landlock sandbox. ffmpeg
//! parses media no one vetted; confined, an exploit in it can read only
//! the system's libraries and the parts of `/etc` they need, and what the
//! job names (the media's folder, the server's own folders), write only
//! the job's output folder, and open no TCP connection unless the job
//! reads from the network.
//!
//! The child gets only the environment variables ffmpeg, the C library,
//! fontconfig, TLS and the GPU drivers read ([`kept_variable`]), never the
//! server's own (`DATABASE_URL` holds the database password), whether
//! the sandbox is on or not.
//!
//! Landlock confines the thread that asks for it and the processes it
//! starts, for good: the child is started from a thread made for it
//! ([`thread_priority::run_lowered`] for background work), so no thread
//! of the server is ever confined. On a kernel without Landlock (or
//! with `FOXDEN_SANDBOX=off`) the child starts unconfined. What Landlock
//! restricts depends on the kernel: TCP from 6.7 (ABI 4), signals and
//! abstract sockets from 6.12 (ABI 6), Unix sockets by path and UDP only
//! with ABI 9 and 10; a kernel that lacks some is logged once.

use std::ffi::OsStr;
use std::ffi::OsString;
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

/// What the system's programs need to run: libraries, the configuration
/// they read, devices (the GPU), `/proc` and `/sys`, and font caches.
/// Not all of `/etc`: it holds the server's own settings (the packaged
/// environment file with the database password, readable by the
/// server's user).
const SYSTEM_READS: &[&str] = &[
    "/usr",
    "/lib",
    "/lib32",
    "/lib64",
    "/bin",
    "/sbin",
    "/opt",
    "/proc",
    "/sys",
    "/var/cache/fontconfig",
    "/nix/store",
    "/run/opengl-driver",
    // The dynamic loader.
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/ld.so.preload",
    "/etc/alternatives",
    // Names, addresses and accounts (getaddrinfo, getpwuid).
    "/etc/nsswitch.conf",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/host.conf",
    "/etc/gai.conf",
    "/etc/services",
    "/etc/protocols",
    "/etc/passwd",
    "/etc/group",
    // Time zones and locales.
    "/etc/localtime",
    "/etc/timezone",
    "/etc/locale.conf",
    // TLS for network inputs.
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/pki",
    "/etc/gnutls",
    "/etc/crypto-policies",
    // Fonts (subtitle burn-in).
    "/etc/fonts",
    // GPU drivers and their loaders.
    "/etc/vulkan",
    "/etc/OpenCL",
    "/etc/drirc",
    "/etc/libva.conf",
    "/etc/glvnd",
    "/etc/egl",
    "/etc/nvidia",
    "/etc/modprobe.d",
    // NixOS links the files above through here.
    "/etc/static",
];

/// The environment variables a child keeps, by name.
const KEPT_VARIABLES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "LD_LIBRARY_PATH",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
    "FONTCONFIG_SYSROOT",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "XDG_RUNTIME_DIR",
];

/// The environment variables a child keeps, by prefix: locales, ffmpeg's
/// log colours and the GPU drivers' settings.
const KEPT_PREFIXES: &[&str] = &[
    "LC_", "AV_LOG_", "VK_", "LIBVA_", "MESA_", "RADV_", "ANV_", "AMD_", "NVIDIA_", "__NV_",
    "__GL", "__EGL", "CUDA_", "OCL_", "OPENCL_", "INTEL_", "ONEVPL_", "DRI_", "GBM_", "EGL_",
    "VDPAU_", "LIBGL_",
];

/// Whether a child keeps the server's environment variable `name`.
fn kept_variable(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    KEPT_VARIABLES.contains(&name) || KEPT_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

/// Gives `command` only the server's variables that [`kept_variable`]
/// keeps; variables set on `command` itself stay as set.
fn clean_environment(command: &mut std::process::Command) {
    let explicit: Vec<(OsString, Option<OsString>)> = command
        .get_envs()
        .map(|(name, value)| (name.to_owned(), value.map(OsStr::to_owned)))
        .collect();
    command.env_clear();
    for (name, value) in std::env::vars_os() {
        if kept_variable(&name) {
            command.env(name, value);
        }
    }
    for (name, value) in explicit {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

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
        clean_environment(command.as_std_mut());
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
        clean_environment(command);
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
            Ok(status) => match status.ruleset {
                landlock::RulesetStatus::NotEnforced => {
                    log_unconfined_once("the kernel has no Landlock");
                }
                landlock::RulesetStatus::PartiallyEnforced => {
                    log_partly_confined_once(&status.landlock);
                }
                landlock::RulesetStatus::FullyEnforced => {}
            },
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

/// The kernel's Landlock lacks some of what is asked (an ABI before 10):
/// files stay confined, but depending on the version TCP, signals,
/// abstract or path Unix sockets, or UDP are open to the child.
#[cfg(target_os = "linux")]
fn log_partly_confined_once(kernel: &landlock::LandlockStatus) {
    static LOGGED: OnceLock<()> = OnceLock::new();
    LOGGED.get_or_init(|| {
        tracing::warn!(
            ?kernel,
            "ffmpeg is only partly confined: this kernel's Landlock cannot close all of TCP, \
             signals, Unix sockets and UDP to it (Linux 6.7 and newer close more)"
        );
    });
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
    fn children_get_only_the_variables_they_need() {
        // Cargo sets these for every test run; the server's own variables
        // (`DATABASE_URL`, `FOXDEN_*`) go the same way.
        assert!(std::env::var_os("CARGO_PKG_NAME").is_some(), "set by cargo");
        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Normal);
        assert!(
            shell(
                &confinement,
                r#"test -z "$CARGO_PKG_NAME" && test -n "$PATH""#
            ),
            "the server's variables stay with it; PATH is kept"
        );
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", r#"test "$FOXDEN_CHILD" = set"#])
            .env("FOXDEN_CHILD", "set");
        let set = confinement
            .spawn_std(&mut command)
            .expect("sh starts")
            .wait()
            .expect("sh ends")
            .success();
        assert!(set, "a variable set on the command stays");
        for (name, kept) in [
            ("DATABASE_URL", false),
            ("FOXDEN_SANDBOX", false),
            ("PGPASSWORD", false),
            ("LC_ALL", true),
            ("VK_ICD_FILENAMES", true),
            ("LIBVA_DRIVER_NAME", true),
            ("https_proxy", true),
        ] {
            assert_eq!(kept_variable(OsStr::new(name)), kept, "{name}");
        }
    }

    #[test]
    fn etc_is_read_only_where_programs_need_it() {
        let confinement = Confinement::for_program(Path::new("/bin/sh"), Priority::Normal);
        if Path::new("/etc/hosts").exists() {
            assert!(shell(&confinement, "cat /etc/hosts"), "/etc/hosts is read");
        }
        if Path::new("/etc/fstab").exists() && std::fs::read("/etc/fstab").is_ok() {
            let handled = kernel_handles(|ruleset| {
                use landlock::RulesetAttr;

                ruleset.handle_access(landlock::AccessFs::ReadFile)
            });
            if handled && sandbox_enabled() {
                assert!(
                    !shell(&confinement, "cat /etc/fstab"),
                    "the rest of /etc is not"
                );
            }
        }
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
