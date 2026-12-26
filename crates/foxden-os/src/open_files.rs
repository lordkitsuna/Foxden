//! The open-files limit (`RLIMIT_NOFILE`). Linux starts processes with a
//! soft limit of 1024, the number of connections the server serves at
//! once, and every connection, media file, ffmpeg pipe and database
//! connection takes a descriptor. The hard limit (systemd sets 524288,
//! the unit file asks for 65536) is the process's to take, so the server
//! raises the soft limit to it at startup (audit, 2026-12-25).

use std::io;

use rustix::process::Resource;
use rustix::process::Rlimit;

/// The open-files limit, as raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFilesLimit {
    /// The limit in force; `None` for no limit.
    pub soft: Option<u64>,
    /// What it may be raised to; `None` for no limit.
    pub hard: Option<u64>,
}

/// Raises the soft open-files limit to the hard one, and says what it is
/// now. A hard limit of "unlimited" leaves the soft one as it was (Linux
/// refuses an unlimited count of descriptors).
///
/// # Errors
/// The kernel refused the new limit; the old one stays.
pub fn raise_limit() -> io::Result<OpenFilesLimit> {
    let limit = rustix::process::getrlimit(Resource::Nofile);
    if let Some(hard) = limit.maximum
        && limit.current.is_some_and(|soft| soft < hard)
    {
        let raised = Rlimit {
            current: Some(hard),
            maximum: Some(hard),
        };
        rustix::process::setrlimit(Resource::Nofile, raised)?;
    }
    let limit = rustix::process::getrlimit(Resource::Nofile);
    Ok(OpenFilesLimit {
        soft: limit.current,
        hard: limit.maximum,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_soft_limit_reaches_the_hard_one() {
        let limit = raise_limit().expect("raising to the hard limit is allowed");
        if let Some(hard) = limit.hard {
            assert_eq!(limit.soft, Some(hard), "raised: {limit:?}");
        }
    }
}
