//! `read`: an ID3v1 tag (the last 128 bytes of a file, `ff_id3v1_read`).

use crate::id3v1_genres::GENRES;
use crate::metadata::Metadata;

/// Adds the tag's fields to `metadata` when `tail` (the file's last 128
/// bytes) is one.
pub fn read(tail: &[u8], metadata: &mut Metadata) {
    if !is_tag(tail) {
        return;
    }
    for (key, at, length) in [
        ("title", 3, 30),
        ("artist", 33, 30),
        ("album", 63, 30),
        ("date", 93, 4),
        ("comment", 97, 30),
    ] {
        let text = field(&tail[at..at + length]);
        if !text.is_empty() {
            metadata.set(key, Some(&text));
        }
    }
    if tail[125] == 0 && tail[126] != 0 {
        metadata.set("track", Some(&tail[126].to_string()));
    }
    if let Some(genre) = GENRES.get(usize::from(tail[127])) {
        metadata.set("genre", Some(genre));
    }
}

/// Whether `tail` (the file's last 128 bytes) is an ID3v1 tag.
#[must_use]
pub fn is_tag(tail: &[u8]) -> bool {
    tail.len() == 128 && tail.starts_with(b"TAG")
}

/// Up to the first NUL, with trailing spaces removed.
fn field(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..end]);
    text.trim_end_matches(' ').to_owned()
}
