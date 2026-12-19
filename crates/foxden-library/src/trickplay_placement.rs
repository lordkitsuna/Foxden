//! Where a library keeps its trickplay sets, and so which
//! `<video>.trickplay` folders beside the media are the server's to
//! change (ADR 0070).
//!
//! Folders beside the media belong to the *arr manager. The server
//! writes, moves or deletes a set there only when the library saves
//! trickplay with the media and the server is not locked: only then can it
//! have made the set itself. Otherwise a set found beside the media (left
//! by Jellyfin, say) is read and copied, never changed.

use foxden_core::LibraryOptions;
use foxden_core::TrickplayLocation;
use foxden_os::process_lock;

/// Where `options`' library keeps its sets: beside the media when it saves
/// them there (`SaveTrickplayWithMedia`) and the server is not locked
/// (`foxden_os::process_lock`), else in the server's own folder.
#[must_use]
pub fn location(options: &LibraryOptions) -> TrickplayLocation {
    TrickplayLocation::from_save_with_media(
        options.save_trickplay_with_media && !process_lock::is_active(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_picks_the_place_while_unlocked() {
        let mut options = LibraryOptions::default();
        assert_eq!(location(&options), TrickplayLocation::DataFolder);
        options.save_trickplay_with_media = true;
        assert_eq!(location(&options), TrickplayLocation::WithMedia);
    }
}
