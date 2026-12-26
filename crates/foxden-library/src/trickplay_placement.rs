//! Where trickplay sets are kept (ADR 0070): always in the server's
//! trickplay folder (`TrickplayStore`). A library's
//! `SaveTrickplayWithMedia` is accepted and stored, for the clients, but
//! never acted on, whether or not the process lock is in force: folders
//! beside the media belong to the *arr manager. A `<video>.trickplay`
//! folder found there (one Jellyfin left, say) is only read, or copied
//! into the server's folder; it is never written, moved from, pruned or
//! deleted.

use std::path::Path;
use std::path::PathBuf;

/// The `<video>.trickplay` folder beside `media_path` (Jellyfin's
/// `SaveTrickplayWithMedia` place), to read from only.
#[must_use]
pub fn beside_media(media_path: &Path) -> PathBuf {
    media_path.with_extension("trickplay")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beside_the_media_is_jellyfins_place() {
        assert_eq!(
            beside_media(Path::new("/m/Heat (1995).mkv")),
            Path::new("/m/Heat (1995).trickplay")
        );
    }
}
