//! `AttachmentExtractor.ExtractAllAttachments` without ffmpeg: a Matroska
//! file's attached files (fonts above all; not images, which Jellyfin
//! leaves out as `mjpeg`) written under their names into the media
//! source's attachment folder, for `subtitles=`'s `fontsdir` when text
//! subtitles are burnt in. Files already there are kept; a name that is
//! not a plain leaf is reduced to its leaf (Jellyfin's
//! `GetSafeLeafFileName`), and skipped when nothing is left.

use std::fs;
use std::fs::File;
use std::io;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

use foxden_probe::MatroskaAttachment;

/// The largest attachment written.
const ATTACHMENT_LIMIT: u64 = 256 * 1024 * 1024;

/// Writes the attached files of the Matroska file at `media` missing from
/// `folder`; how many were written. Other containers have none.
///
/// # Errors
/// The file cannot be read or the folder written.
pub fn extract_attachments(media: &Path, folder: &Path) -> io::Result<usize> {
    let file = File::open(media)?;
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut head = [0_u8; 4];
    if reader.read_exact(&mut head).is_err() || head != [0x1A, 0x45, 0xDF, 0xA3] {
        return Ok(0);
    }
    let attachments = foxden_probe::matroska_attachments(&mut reader, size)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let mut written = 0;
    for attachment in &attachments {
        let Some(name) = leaf_name(attachment) else {
            continue;
        };
        let target = folder.join(name);
        if target.exists() {
            continue;
        }
        if attachment.data_size > ATTACHMENT_LIMIT {
            tracing::warn!(
                name,
                size = attachment.data_size,
                "attachment too large to extract"
            );
            continue;
        }
        fs::create_dir_all(folder)?;
        reader.seek(SeekFrom::Start(attachment.data_start))?;
        if write_attachment(&mut reader, attachment.data_size, &target)? {
            written += 1;
        } else {
            tracing::warn!(
                name,
                size = attachment.data_size,
                "attachment runs past the end of the file; not extracted"
            );
        }
    }
    Ok(written)
}

/// Writes the next `size` bytes of `reader` to `target`, through a
/// `.partial` file renamed once complete; `false` (nothing written) when
/// the reader ends first (a truncated file), so that a cut-off font is
/// not kept as if whole.
fn write_attachment(reader: &mut impl Read, size: u64, target: &Path) -> io::Result<bool> {
    // Copied in pieces: an attachment may be hundreds of megabytes.
    let partial = target.with_extension("partial");
    let mut file = fs::File::create(&partial)?;
    let copied = io::copy(&mut reader.take(size), &mut file);
    drop(file);
    match copied {
        Ok(copied) if copied == size => {
            fs::rename(&partial, target)?;
            Ok(true)
        }
        Ok(_) => {
            fs::remove_file(&partial)?;
            Ok(false)
        }
        Err(error) => {
            let _ = fs::remove_file(&partial);
            Err(error)
        }
    }
}

/// The name an attachment is written under: its file name's leaf; none
/// for images and for names with no usable leaf.
fn leaf_name(attachment: &MatroskaAttachment) -> Option<&str> {
    let is_image = attachment
        .mime_type
        .as_deref()
        .is_some_and(|mime| mime.starts_with("image/"));
    if is_image {
        return None;
    }
    let name = attachment.file_name.as_deref()?;
    let leaf = name.rsplit(['/', '\\']).next()?;
    (!leaf.is_empty() && leaf != "." && leaf != "..").then_some(leaf)
}

#[cfg(test)]
mod tests {
    use foxden_probe::MatroskaAttachment;

    fn named(name: &str, mime: &str) -> MatroskaAttachment {
        MatroskaAttachment {
            file_name: Some(name.to_owned()),
            mime_type: Some(mime.to_owned()),
            ..MatroskaAttachment::default()
        }
    }

    #[test]
    fn names() {
        assert_eq!(
            super::leaf_name(&named("Font.ttf", "font/ttf")),
            Some("Font.ttf")
        );
        assert_eq!(
            super::leaf_name(&named("../../etc/passwd", "text/plain")),
            Some("passwd")
        );
        assert_eq!(
            super::leaf_name(&named("dir\\x.otf", "font/otf")),
            Some("x.otf")
        );
        assert_eq!(super::leaf_name(&named("..", "text/plain")), None);
        assert_eq!(
            super::leaf_name(&named("cover.jpg", "image/jpeg")),
            None,
            "images are left out"
        );
    }

    #[test]
    fn a_truncated_attachment_is_not_kept() {
        let temp = tempfile::tempdir().expect("temp dir");
        let whole = temp.path().join("whole.ttf");
        let written = super::write_attachment(&mut &b"font data"[..], 9, &whole).expect("writes");
        assert!(written);
        assert_eq!(std::fs::read(&whole).expect("written"), b"font data");
        let cut = temp.path().join("cut.ttf");
        let written = super::write_attachment(&mut &b"font"[..], 9, &cut).expect("reads");
        assert!(!written, "the file ends before the attachment does");
        assert!(!cut.exists());
        assert!(!temp.path().join("cut.partial").exists());
    }
}
