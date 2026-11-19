//! `UnixSocketSettings`: the optional Unix domain socket listener, set up as
//! Jellyfin's `kestrel:socket`, `kestrel:socketPath` and
//! `kestrel:socketPermissions` (`StartupHelpers.cs`).

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use tokio::net::UnixListener;

use crate::SocketFile;

/// Socket file name when no path is configured.
const SOCKET_FILE: &str = "jellyfin.sock";

/// Where and how to listen on a Unix socket.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnixSocketSettings {
    /// A configured path; otherwise `$XDG_RUNTIME_DIR` or the config folder.
    pub path: Option<PathBuf>,
    /// File mode applied after binding (Jellyfin: an octal string).
    pub mode: Option<u32>,
}

impl UnixSocketSettings {
    /// Parses Jellyfin's octal permission string (`"660"`, `"0660"`).
    ///
    /// # Errors
    /// Not an octal number of at most four digits.
    pub fn parse_mode(text: &str) -> Result<u32, String> {
        let digits = text.trim();
        u32::from_str_radix(digits, 8)
            .ok()
            .filter(|mode| *mode <= 0o7777)
            .ok_or_else(|| format!("socket permissions must be octal, e.g. 660: {text:?}"))
    }

    /// The socket path: the configured one, else
    /// `$XDG_RUNTIME_DIR/jellyfin.sock`, else `<config dir>/jellyfin.sock`.
    #[must_use]
    pub fn socket_path(&self, config_dir: &Path) -> PathBuf {
        if let Some(path) = self
            .path
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty())
        {
            return path.clone();
        }
        env::var_os("XDG_RUNTIME_DIR").map_or_else(
            || config_dir.join(SOCKET_FILE),
            |runtime| PathBuf::from(runtime).join(SOCKET_FILE),
        )
    }

    /// Binds the socket, replacing a stale socket file (but never any
    /// other kind of file), then applies the mode. The returned
    /// `SocketFile` removes the file when dropped.
    ///
    /// # Errors
    /// The path holds a file that is not a socket, or binding or setting
    /// the mode fails.
    pub fn bind(&self, config_dir: &Path) -> io::Result<(UnixListener, SocketFile)> {
        let path = self.socket_path(config_dir);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists and is not a socket", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        let file = SocketFile::new(path);
        if let Some(mode) = self.mode {
            fs::set_permissions(file.path(), fs::Permissions::from_mode(mode))?;
        }
        Ok((listener, file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_octal() {
        assert_eq!(UnixSocketSettings::parse_mode("660"), Ok(0o660));
        assert_eq!(UnixSocketSettings::parse_mode(" 0777 "), Ok(0o777));
        assert!(UnixSocketSettings::parse_mode("890").is_err());
        assert!(UnixSocketSettings::parse_mode("17777").is_err());
        assert!(UnixSocketSettings::parse_mode("").is_err());
    }

    #[test]
    fn a_configured_path_wins() {
        let settings = UnixSocketSettings {
            path: Some(PathBuf::from("/run/jf/x.sock")),
            mode: None,
        };
        assert_eq!(
            settings.socket_path(Path::new("/config")),
            Path::new("/run/jf/x.sock")
        );
    }

    #[tokio::test]
    async fn bind_replaces_stale_sockets_sets_mode_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let settings = UnixSocketSettings {
            path: Some(dir.path().join("jf.sock")),
            mode: Some(0o600),
        };
        // A leftover socket from a crashed run.
        let stale = std::os::unix::net::UnixListener::bind(dir.path().join("jf.sock")).unwrap();
        drop(stale);
        let (_listener, file) = settings.bind(dir.path()).unwrap();
        let mode = fs::metadata(file.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
        let path = file.path().to_owned();
        drop(file);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn bind_never_deletes_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jf.sock");
        fs::write(&path, "data").unwrap();
        let settings = UnixSocketSettings {
            path: Some(path.clone()),
            mode: None,
        };
        let error = settings.bind(dir.path()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(path).unwrap(), "data");
    }
}
