//! `ImageFetchers`: whether an image fetcher runs for an item, as
//! Jellyfin's `IsImageFetcherEnabled` decides: the library's type options
//! for the item's type list it, or, where the library has none for that
//! type, the server's metadata options for it do not turn it off.
//!
//! A scan asks it before saving the pictures embedded in a probed file
//! (`EMBEDDED_IMAGE_EXTRACTOR` for videos, `AUDIO_IMAGE_EXTRACTOR` for
//! tracks). Jellyfin's defaults for a new library leave the first off and
//! the second on (`/Libraries/AvailableOptions`).

use foxden_core::LibraryOptions;

/// The pictures embedded in video files (Jellyfin's
/// `EmbeddedImageProvider`).
pub const EMBEDDED_IMAGE_EXTRACTOR: &str = "Embedded Image Extractor";
/// The cover art embedded in audio files (Jellyfin's
/// `AudioImageProvider`).
pub const AUDIO_IMAGE_EXTRACTOR: &str = "Image Extractor";

/// The image fetchers the server turns off for one item type
/// (`ServerConfiguration.MetadataOptions[].DisabledImageFetchers`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisabledImageFetchers {
    /// `MetadataOptions.ItemType`, a `BaseItemKind` name.
    pub item_type: String,
    /// The fetchers' names.
    pub fetchers: Vec<String>,
}

/// Where the choice of image fetchers comes from.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImageFetchers<'a> {
    /// The item's library options (none: only the server's apply).
    pub library: Option<&'a LibraryOptions>,
    /// The server's turned-off fetchers, per item type.
    pub server: &'a [DisabledImageFetchers],
}

impl ImageFetchers<'_> {
    /// `IsImageFetcherEnabled`: whether `fetcher` runs for items of
    /// `item_type` (names compared ignoring case, as Jellyfin does).
    #[must_use]
    pub fn is_enabled(&self, item_type: &str, fetcher: &str) -> bool {
        let named = |name: &String| name.eq_ignore_ascii_case(fetcher);
        if let Some(options) = self
            .library
            .and_then(|library| library.type_options(item_type))
        {
            return options.image_fetchers.iter().any(named);
        }
        let disabled = self
            .server
            .iter()
            .find(|options| options.item_type.eq_ignore_ascii_case(item_type));
        !disabled.is_some_and(|options| options.fetchers.iter().any(named))
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::TypeOptions;

    use super::*;

    fn library_with(item_type: &str, fetchers: &[&str]) -> LibraryOptions {
        let mut options = LibraryOptions::default();
        options.type_options.push(TypeOptions {
            item_type: item_type.to_owned(),
            image_fetchers: fetchers.iter().map(|name| (*name).to_owned()).collect(),
            ..TypeOptions::default()
        });
        options
    }

    #[test]
    fn the_librarys_type_options_decide_where_they_exist() {
        let library = library_with("Movie", &["screen grabber"]);
        let server = [DisabledImageFetchers {
            item_type: "Movie".to_owned(),
            fetchers: vec!["Screen Grabber".to_owned()],
        }];
        let fetchers = ImageFetchers {
            library: Some(&library),
            server: &server,
        };
        assert!(
            !fetchers.is_enabled("Movie", EMBEDDED_IMAGE_EXTRACTOR),
            "not listed: off"
        );
        assert!(
            fetchers.is_enabled("movie", "Screen Grabber"),
            "listed (case ignored): on, whatever the server says"
        );
    }

    #[test]
    fn without_type_options_the_server_decides() {
        let library = library_with("Movie", &[]);
        let server = [DisabledImageFetchers {
            item_type: "audio".to_owned(),
            fetchers: vec!["image extractor".to_owned()],
        }];
        let fetchers = ImageFetchers {
            library: Some(&library),
            server: &server,
        };
        assert!(
            !fetchers.is_enabled("Audio", AUDIO_IMAGE_EXTRACTOR),
            "turned off by the server"
        );
        assert!(
            fetchers.is_enabled("Episode", EMBEDDED_IMAGE_EXTRACTOR),
            "no options for the type anywhere: on"
        );
        assert!(
            ImageFetchers::default().is_enabled("Video", EMBEDDED_IMAGE_EXTRACTOR),
            "no options at all: on"
        );
    }
}
