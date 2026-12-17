//! `SystemdNotifier`: systemd's service notifications (`sd_notify`):
//! readiness, the watchdog's keep-alive and the start of a stop, as
//! datagrams to the socket systemd names in `NOTIFY_SOCKET` (a unit
//! with `Type=notify`). Without that variable it does nothing.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::io;
use std::os::unix::net::UnixDatagram;
use std::time::Duration;

/// What the service tells systemd.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// Started and taking requests (`READY=1`).
    Ready,
    /// Still alive, for the watchdog (`WATCHDOG=1`).
    Watchdog,
    /// Shutting down (`STOPPING=1`).
    Stopping,
}

impl Notice {
    const fn message(self) -> &'static str {
        match self {
            Self::Ready => "READY=1",
            Self::Watchdog => "WATCHDOG=1",
            Self::Stopping => "STOPPING=1",
        }
    }
}

/// The notification socket of the service manager running us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemdNotifier {
    socket: OsString,
}

impl SystemdNotifier {
    /// The notifier `NOTIFY_SOCKET` names, if systemd started us with one.
    #[must_use]
    pub fn from_environment() -> Option<Self> {
        std::env::var_os("NOTIFY_SOCKET").and_then(|socket| Self::new(&socket))
    }

    /// A notifier sending to `socket`: a path, or `@name` for a Linux
    /// abstract socket. `None` for an empty name.
    #[must_use]
    pub fn new(socket: &OsStr) -> Option<Self> {
        (!socket.is_empty()).then(|| Self {
            socket: socket.to_owned(),
        })
    }

    /// Sends `notice`.
    ///
    /// # Errors
    /// The socket cannot be reached.
    pub fn send(&self, notice: Notice) -> io::Result<()> {
        let sender = UnixDatagram::unbound()?;
        let message = notice.message().as_bytes();
        let bytes = self.socket.as_encoded_bytes();
        if let Some(name) = bytes.strip_prefix(b"@") {
            send_abstract(&sender, name, message)
        } else {
            sender.send_to(message, &self.socket).map(drop)
        }
    }
}

#[cfg(target_os = "linux")]
fn send_abstract(sender: &UnixDatagram, name: &[u8], message: &[u8]) -> io::Result<()> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;

    let address = SocketAddr::from_abstract_name(name)?;
    sender.send_to_addr(message, &address).map(drop)
}

#[cfg(not(target_os = "linux"))]
fn send_abstract(_sender: &UnixDatagram, _name: &[u8], _message: &[u8]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "abstract sockets are Linux only",
    ))
}

/// How often systemd expects [`Notice::Watchdog`] (`WatchdogSec`), from
/// `WATCHDOG_USEC`, when it is meant for this process (`WATCHDOG_PID`
/// unset or ours).
#[must_use]
pub fn watchdog_interval() -> Option<Duration> {
    let microseconds = std::env::var("WATCHDOG_USEC").ok()?;
    let pid = std::env::var("WATCHDOG_PID").ok();
    watchdog_interval_from(&microseconds, pid.as_deref(), std::process::id())
}

/// [`watchdog_interval`] from the variables' values.
fn watchdog_interval_from(microseconds: &str, pid: Option<&str>, own: u32) -> Option<Duration> {
    if let Some(pid) = pid
        && pid.parse::<u32>().ok() != Some(own)
    {
        return None;
    }
    let microseconds = microseconds
        .parse::<u64>()
        .ok()
        .filter(|&value| value > 0)?;
    Some(Duration::from_micros(microseconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_reach_the_socket() {
        let folder = std::env::temp_dir().join(format!("foxden-notify-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a temporary folder");
        let path = folder.join("notify.sock");
        drop(std::fs::remove_file(&path));
        let receiver = UnixDatagram::bind(&path).expect("the socket binds");
        let notifier = SystemdNotifier::new(path.as_os_str()).expect("a named socket");
        let mut buffer = [0_u8; 64];
        for notice in [Notice::Ready, Notice::Watchdog, Notice::Stopping] {
            notifier.send(notice).expect("the notice is sent");
            let length = receiver.recv(&mut buffer).expect("the notice arrives");
            assert_eq!(&buffer[..length], notice.message().as_bytes(), "{notice:?}");
        }
        drop(std::fs::remove_dir_all(&folder));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn abstract_sockets_are_reached() {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::SocketAddr;

        let name = format!("foxden-notify-test-{}", std::process::id());
        let address = SocketAddr::from_abstract_name(name.as_bytes()).expect("a name");
        let receiver = UnixDatagram::bind_addr(&address).expect("the socket binds");
        let notifier = SystemdNotifier::new(OsStr::new(&format!("@{name}"))).expect("a name");
        notifier.send(Notice::Ready).expect("the notice is sent");
        let mut buffer = [0_u8; 64];
        let length = receiver.recv(&mut buffer).expect("the notice arrives");
        assert_eq!(&buffer[..length], b"READY=1", "the message");
    }

    #[test]
    fn an_empty_socket_name_is_no_notifier() {
        assert_eq!(
            SystemdNotifier::new(OsStr::new("")),
            None,
            "nothing to send to"
        );
    }

    #[test]
    fn the_watchdog_interval_is_ours_only() {
        let interval = Some(Duration::from_secs(30));
        assert_eq!(
            watchdog_interval_from("30000000", None, 7),
            interval,
            "no pid given"
        );
        assert_eq!(
            watchdog_interval_from("30000000", Some("7"), 7),
            interval,
            "our pid"
        );
        assert_eq!(
            watchdog_interval_from("30000000", Some("8"), 7),
            None,
            "another's pid"
        );
        assert_eq!(watchdog_interval_from("0", None, 7), None, "zero is off");
        assert_eq!(watchdog_interval_from("x", None, 7), None, "not a number");
    }
}
