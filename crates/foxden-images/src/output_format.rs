//! `OutputFormat`: the formats processed images are written in, and how
//! one is chosen (`ImageProcessor.GetOutputFormat`).

use std::path::Path;

/// A format foxden-images encodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputFormat {
    Jpeg,
    Png,
    Webp,
    /// JPEG XL: only when this build has a backend (`jxl_encoder`) and
    /// the client asked for it (ADR 0008).
    Jxl,
}

/// File extensions whose images may be transparent (Jellyfin's
/// `_transparentImageTypes`).
const TRANSPARENT_EXTENSIONS: &[&str] = &["png", "webp", "gif", "svg"];

impl OutputFormat {
    /// The file extension (Jellyfin's `GetExtension`, without the dot).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Jxl => "jxl",
        }
    }

    /// The `Content-Type`.
    #[must_use]
    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Jxl => "image/jxl",
        }
    }

    /// Jellyfin's `ImageFormat` name, used in cache keys.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "Jpg",
            Self::Png => "Png",
            Self::Webp => "Webp",
            Self::Jxl => "Jxl",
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
            "jxl" => Some(Self::Jxl),
            _ => None,
        }
    }

    /// `GetOutputFormat`: JPEG XL when the client takes it and this build
    /// writes it, WebP when the client takes it, PNG for an image that may
    /// be transparent, else the client's first format we write, else JPEG.
    #[must_use]
    pub fn choose(client: &[Self], original: &Path) -> Self {
        if Self::Jxl.is_available() && client.contains(&Self::Jxl) {
            return Self::Jxl;
        }
        if client.contains(&Self::Webp) {
            return Self::Webp;
        }
        if may_be_transparent(original) && client.contains(&Self::Png) {
            return Self::Png;
        }
        client
            .iter()
            .copied()
            .find(|format| format.is_available())
            .unwrap_or(Self::Jpeg)
    }

    /// Whether this build writes the format.
    #[must_use]
    pub fn is_available(self) -> bool {
        self != Self::Jxl || crate::jxl_encoder().is_some()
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
        let with_jxl = [OutputFormat::Jxl, OutputFormat::Webp];
        let expected = if crate::jxl_encoder().is_some() {
            OutputFormat::Jxl
        } else {
            OutputFormat::Webp
        };
        assert_eq!(OutputFormat::choose(&with_jxl, jpg), expected);
        assert_eq!(
            OutputFormat::choose(&[OutputFormat::Jxl], jpg),
            if crate::jxl_encoder().is_some() {
                OutputFormat::Jxl
            } else {
                OutputFormat::Jpeg
            },
            "never a format the build cannot write"
        );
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
