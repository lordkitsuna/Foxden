//! `ExtractedImage`: a picture embedded in a media file, to save in the
//! cache as an item image (`ImageSource::Embedded`).
//!
//! The bytes come from the probe as stored in the file (what ffmpeg
//! `-c copy` gives); Jellyfin re-encodes video pictures through ffmpeg,
//! which only loses quality.

use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::SubsecRound;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::ItemImage;

/// Whether an existing file is kept or replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Shared by several items (an album's cover): written once.
    Keep,
    /// The item's own: the file was probed again, so its picture may differ.
    Replace,
}

/// A picture to save for one item.
#[derive(Debug)]
pub struct ExtractedImage {
    pub kind: ImageType,
    pub path: PathBuf,
    pub data: Vec<u8>,
    pub existing: Existing,
}

impl ExtractedImage {
    /// Writes the file; the item image, or `None` (logged) when the file
    /// cannot be written or read.
    #[must_use]
    pub fn save(self) -> Option<ItemImage> {
        match write(&self.path, &self.data, self.existing) {
            Ok(modified) => Some(ItemImage {
                source: ImageSource::Embedded,
                ..ItemImage::new(
                    self.kind,
                    self.path.to_string_lossy().into_owned(),
                    Some(modified),
                )
            }),
            Err(error) => {
                tracing::warn!(file = %self.path.display(), %error, "cannot save an embedded picture");
                None
            }
        }
    }
}

/// Writes `data` to `path` (through a temporary file, so a reader never
/// sees half a picture); the file's write time.
fn write(path: &Path, data: &[u8], existing: Existing) -> std::io::Result<DateTime<Utc>> {
    if existing == Existing::Replace || !path.exists() {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, data)?;
        std::fs::rename(&temporary, path)?;
    }
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(DateTime::<Utc>::from(modified).trunc_subsecs(6))
}

#[cfg(test)]
mod tests {
    use foxden_core::ImageType;

    use super::Existing;
    use super::ExtractedImage;

    #[test]
    fn shared_files_are_written_once_and_own_files_replaced() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("a/b.jpg");
        let save = |data: &[u8], existing: Existing| {
            ExtractedImage {
                kind: ImageType::Primary,
                path: path.clone(),
                data: data.to_vec(),
                existing,
            }
            .save()
            .expect("saved")
        };
        let first = save(b"one", Existing::Keep);
        let second = save(b"two", Existing::Keep);
        assert_eq!(first, second, "same file and time");
        assert_eq!(std::fs::read(&path).expect("reads"), b"one");
        save(b"three", Existing::Replace);
        assert_eq!(std::fs::read(&path).expect("reads"), b"three");
        assert_eq!(
            std::fs::read_dir(dir.path().join("a"))
                .expect("lists")
                .count(),
            1,
            "no temporary left"
        );
    }
}
