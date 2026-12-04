//! `LibraryType`: what a library holds (Jellyfin `CollectionTypeOptions`).

use std::fmt;
use std::str::FromStr;

use crate::UnknownName;

/// The content type chosen for a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LibraryType {
    Movies,
    TvShows,
    Music,
    MusicVideos,
    HomeVideos,
    BoxSets,
    Books,
    Mixed,
}

impl LibraryType {
    /// Every variant, in Jellyfin's order.
    pub const ALL: &'static [Self] = &[
        Self::Movies,
        Self::TvShows,
        Self::Music,
        Self::MusicVideos,
        Self::HomeVideos,
        Self::BoxSets,
        Self::Books,
        Self::Mixed,
    ];

    /// The API and database name (lowercase, as Jellyfin writes it).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Movies => "movies",
            Self::TvShows => "tvshows",
            Self::Music => "music",
            Self::MusicVideos => "musicvideos",
            Self::HomeVideos => "homevideos",
            Self::BoxSets => "boxsets",
            Self::Books => "books",
            Self::Mixed => "mixed",
        }
    }
}

impl fmt::Display for LibraryType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for LibraryType {
    type Err = UnknownName;

    /// The exact name, as `as_str` writes it.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        for variant in Self::ALL {
            if variant.as_str() == text {
                return Ok(*variant);
            }
        }
        Err(UnknownName {
            type_name: "LibraryType",
            value: text.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for variant in LibraryType::ALL {
            assert_eq!(
                variant.as_str().parse::<LibraryType>(),
                Ok(*variant),
                "{variant}"
            );
        }
        assert!(
            "TvShows".parse::<LibraryType>().is_err(),
            "names are exact (lowercase)"
        );
    }
}
