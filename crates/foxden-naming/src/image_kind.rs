//! `ImageKind`: an artwork type as the *arr apps name it in file names.

use core::str::FromStr;

/// Artwork type from a file name (`poster.jpg`, `season01-banner.jpg`,
/// `<file>-thumb.jpg`). Mapping to the API's `ImageType` happens in
/// foxden-library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageKind {
    Poster,
    Banner,
    Fanart,
    Backdrop,
    ClearArt,
    ClearLogo,
    Logo,
    DiscArt,
    KeyArt,
    Landscape,
    Thumb,
}

/// The text is not a known artwork type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownImageKind;

impl FromStr for ImageKind {
    type Err = UnknownImageKind;

    /// Case-insensitive *arr type name (`poster`, `clearlogo`, ...).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const NAMES: &[(&str, ImageKind)] = &[
            ("poster", ImageKind::Poster),
            ("banner", ImageKind::Banner),
            ("fanart", ImageKind::Fanart),
            ("backdrop", ImageKind::Backdrop),
            ("clearart", ImageKind::ClearArt),
            ("clearlogo", ImageKind::ClearLogo),
            ("logo", ImageKind::Logo),
            ("discart", ImageKind::DiscArt),
            ("keyart", ImageKind::KeyArt),
            ("landscape", ImageKind::Landscape),
            ("thumb", ImageKind::Thumb),
        ];
        for (name, kind) in NAMES {
            if name.eq_ignore_ascii_case(text) {
                return Ok(*kind);
            }
        }
        Err(UnknownImageKind)
    }
}
