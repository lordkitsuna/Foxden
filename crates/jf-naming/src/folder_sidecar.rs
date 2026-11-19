//! `FolderSidecar`: metadata files that belong to a folder (series, season
//! or movie folder) rather than to one video.

use crate::extensions;
use crate::image_kind::ImageKind;
use crate::season_ref::SeasonRef;

/// A folder-level sidecar (docs/arr-layout.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderSidecar {
    /// `tvshow.nfo`.
    SeriesNfo,
    /// `season.nfo`.
    SeasonNfo,
    /// `movie.nfo` (Radarr with "Use Movie Nfo").
    MovieNfo,
    /// `poster.jpg`, `fanart.png`, ...
    Image(ImageKind),
    /// `season01-poster.jpg`, `season-specials-banner.jpg`, ...
    SeasonImage {
        /// The season it shows.
        season: SeasonRef,
        /// The artwork type.
        kind: ImageKind,
    },
}

impl FolderSidecar {
    /// Classifies a file name in a series, season or movie folder.
    #[must_use]
    pub fn from_file_name(file_name: &str) -> Option<Self> {
        if extensions::is_nfo(file_name) {
            let stem = extensions::stem(file_name);
            return [
                ("tvshow", Self::SeriesNfo),
                ("season", Self::SeasonNfo),
                ("movie", Self::MovieNfo),
            ]
            .into_iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(stem))
            .map(|(_, sidecar)| sidecar);
        }
        if !extensions::is_image(file_name) {
            return None;
        }
        let stem = extensions::stem(file_name);
        if let Ok(kind) = stem.parse::<ImageKind>() {
            return Some(Self::Image(kind));
        }
        season_image(stem)
    }
}

/// `season(NN|-specials|-all)-<type>`, case-insensitive (Sonarr
/// `SeasonImagesRegex`).
fn season_image(stem: &str) -> Option<FolderSidecar> {
    let rest = strip_prefix_ignore_case(stem, "season")?;
    let (season, kind) = if let Some(rest) = strip_prefix_ignore_case(rest, "-specials-") {
        (SeasonRef::Number(0), rest)
    } else if let Some(rest) = strip_prefix_ignore_case(rest, "-all-") {
        (SeasonRef::All, rest)
    } else {
        let (number, kind) = rest.split_once('-')?;
        if number.len() < 2 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        (SeasonRef::Number(number.parse::<u32>().ok()?), kind)
    };
    let kind = kind.parse::<ImageKind>().ok()?;
    Some(FolderSidecar::SeasonImage { season, kind })
}

/// `text` without `prefix`, compared ASCII case-insensitively.
pub(crate) fn strip_prefix_ignore_case<'text>(
    text: &'text str,
    prefix: &str,
) -> Option<&'text str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(name: &str) -> Option<FolderSidecar> {
        FolderSidecar::from_file_name(name)
    }

    #[test]
    fn nfos() {
        assert_eq!(classify("tvshow.nfo"), Some(FolderSidecar::SeriesNfo));
        assert_eq!(classify("Season.NFO"), Some(FolderSidecar::SeasonNfo));
        assert_eq!(classify("movie.nfo"), Some(FolderSidecar::MovieNfo));
        assert_eq!(classify("Ant-Man and the Wasp (2018).nfo"), None);
    }

    #[test]
    fn folder_images() {
        assert_eq!(
            classify("poster.jpg"),
            Some(FolderSidecar::Image(ImageKind::Poster))
        );
        assert_eq!(
            classify("fanart.png"),
            Some(FolderSidecar::Image(ImageKind::Fanart))
        );
        assert_eq!(
            classify("clearlogo.png"),
            Some(FolderSidecar::Image(ImageKind::ClearLogo))
        );
        assert_eq!(classify("poster.txt"), None);
        assert_eq!(classify("cover.jpg"), None);
    }

    #[test]
    fn season_images() {
        assert_eq!(
            classify("season01-poster.jpg"),
            Some(FolderSidecar::SeasonImage {
                season: SeasonRef::Number(1),
                kind: ImageKind::Poster
            })
        );
        assert_eq!(
            classify("Season-Specials-Banner.jpg"),
            Some(FolderSidecar::SeasonImage {
                season: SeasonRef::Number(0),
                kind: ImageKind::Banner
            })
        );
        assert_eq!(
            classify("season-all-fanart.jpg"),
            Some(FolderSidecar::SeasonImage {
                season: SeasonRef::All,
                kind: ImageKind::Fanart
            })
        );
        assert_eq!(
            classify("season123-poster.jpg"),
            Some(FolderSidecar::SeasonImage {
                season: SeasonRef::Number(123),
                kind: ImageKind::Poster
            })
        );
        assert_eq!(classify("season1-poster.jpg"), None);
        assert_eq!(classify("season01-cover.jpg"), None);
    }
}
