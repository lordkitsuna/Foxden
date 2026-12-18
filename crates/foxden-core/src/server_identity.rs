//! `ServerIdentity`: the server's id, product name and version as clients
//! see them (`/System/Info`, API-key sessions).

use std::fs;
use std::io;
use std::path::Path;

use uuid::Uuid;

/// File below the data folder holding the server id (Jellyfin's
/// `DeviceId`, so an imported data folder keeps its id).
const ID_FILE: &str = "device.txt";

/// Who this server says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIdentity {
    /// 32 lowercase hex digits (Jellyfin `SystemId`).
    pub id: String,
    /// Jellyfin's product name: clients compare it.
    pub name: String,
    /// The Jellyfin version whose API we serve: clients gate features on it.
    pub version: String,
}

impl ServerIdentity {
    /// The product name Jellyfin reports.
    pub const PRODUCT_NAME: &str = "Jellyfin Server";
    /// The API version we implement.
    pub const VERSION: &str = "10.11.11";

    /// Reads `<data_dir>/device.txt`, or writes a new random id there when
    /// it is missing or not a GUID (as Jellyfin does; the text is kept as
    /// written, without the byte order mark Jellyfin writes before it and
    /// drops when reading, so clients see the id they know).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn load_or_create(data_dir: &Path) -> io::Result<Self> {
        let path = data_dir.join(ID_FILE);
        let text = fs::read_to_string(&path).map(|text| {
            text.strip_prefix('\u{feff}')
                .map(str::to_owned)
                .unwrap_or(text)
        });
        let id = match text {
            Ok(text) if Uuid::try_parse(text.trim()).is_ok() => text,
            _ => {
                let id = Uuid::new_v4().simple().to_string();
                fs::create_dir_all(data_dir)?;
                fs::write(&path, &id)?;
                id
            }
        };
        Ok(Self::with_id(id))
    }

    /// An identity with `id` and our name and version.
    #[must_use]
    pub fn with_id(id: String) -> Self {
        Self {
            id,
            name: Self::PRODUCT_NAME.to_owned(),
            version: Self::VERSION.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_then_keeps_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let first = ServerIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(first.id.len(), 32);
        assert!(first.id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let second = ServerIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn reads_jellyfins_file_without_its_byte_order_mark() {
        let dir = tempfile::tempdir().unwrap();
        let id = "98a603668873401fb450cbd2871bf469";
        fs::write(dir.path().join(ID_FILE), format!("\u{feff}{id}")).unwrap();
        let identity = ServerIdentity::load_or_create(dir.path()).unwrap();
        assert_eq!(identity.id, id);
    }

    #[test]
    fn replaces_an_invalid_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(ID_FILE), "not a guid").unwrap();
        let identity = ServerIdentity::load_or_create(dir.path()).unwrap();
        assert_ne!(identity.id, "not a guid");
    }
}
