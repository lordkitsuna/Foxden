//! `OutputFormat`: the formats processed images are written in, and how
//! one is chosen (`ImageProcessor.GetOutputFormat`).

use std::path::Path;

/// A format jf-images encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputFormat {
    Jpeg,
    Png,
    Webp,
}

/// File extensions whose images may be transparent (Jellyfin's
/// `_transparentImageTypes`).
const TRANSPARENT_EXTENSIONS: &[&str] = &["png", "webp", "gif", "svg"];

impl OutputFormat {
    /// Every format, in the order Jellyfin's encoder lists them.
    pub const ALL: [Self; 3] = [Self::Webp, Self::Jpeg, Self::Png];

    /// The file extension (Jellyfin's `GetExtension`, without the dot).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    /// The `Content-Type`.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    /// Jellyfin's `ImageFormat` name, used in cache keys.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "Jpg",
            Self::Png => "Png",
            Self::Webp => "Webp",
        }
    }

    /// The format a file's extension names (`.jpeg` counts as `.jpg`).
    #[must_use]
    pub fn of_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    /// `GetOutputFormat`: WebP when the client takes it, PNG for an image
    /// that may be transparent, else the client's first format we write,
    /// else JPEG.
    #[must_use]
    pub fn choose(client: &[Self], original: &Path) -> Self {
        if client.contains(&Self::Webp) {
            return Self::Webp;
        }
        if may_be_transparent(original) && client.contains(&Self::Png) {
            return Self::Png;
        }
        client.first().copied().unwrap_or(Self::Jpeg)
    }
}

/// Whether the file's extension is one of a format with transparency.
#[must_use]
pub fn may_be_transparent(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            TRANSPARENT_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::OutputFormat;

    #[test]
    fn the_format_follows_the_client_and_transparency() {
        let jpg = Path::new("/m/poster.jpg");
        let png = Path::new("/m/logo.PNG");
        let all = [OutputFormat::Jpeg, OutputFormat::Png, OutputFormat::Webp];
        assert_eq!(OutputFormat::choose(&all, jpg), OutputFormat::Webp);
        let classic = [OutputFormat::Jpeg, OutputFormat::Png];
        assert_eq!(OutputFormat::choose(&classic, jpg), OutputFormat::Jpeg);
        assert_eq!(OutputFormat::choose(&classic, png), OutputFormat::Png);
        assert_eq!(
            OutputFormat::choose(&[OutputFormat::Jpeg], png),
            OutputFormat::Jpeg
        );
        assert_eq!(OutputFormat::choose(&[], png), OutputFormat::Jpeg);
    }

    #[test]
    fn extensions() {
        assert_eq!(
            OutputFormat::of_path(Path::new("a.JPEG")),
            Some(OutputFormat::Jpeg)
        );
        assert_eq!(
            OutputFormat::of_path(Path::new("a.webp")),
            Some(OutputFormat::Webp)
        );
        assert_eq!(OutputFormat::of_path(Path::new("a.gif")), None);
        assert_eq!(OutputFormat::of_path(Path::new("a")), None);
    }
}
