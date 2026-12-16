//! Season folder names: `Season {season:00}` and `Specials`.

use std::sync::LazyLock;

use regex::Regex;

static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^season[\s._-]*(?<number>[0-9]{1,4})$").expect("built-in pattern compiles")
});

/// The season number of a season folder (`Season 01` → 1, `Specials` →
/// 0), or `None` if the name is not a season folder.
#[must_use]
pub fn season_folder_number(folder_name: &str) -> Option<u32> {
    let name = folder_name.trim();
    if name.eq_ignore_ascii_case("specials") {
        return Some(0);
    }
    SEASON
        .captures(name)?
        .name("number")?
        .as_str()
        .parse::<u32>()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn season_folders() {
        assert_eq!(season_folder_number("Season 01"), Some(1));
        assert_eq!(season_folder_number("season 12"), Some(12));
        assert_eq!(season_folder_number("Season 00"), Some(0));
        assert_eq!(season_folder_number("Specials"), Some(0));
        assert_eq!(season_folder_number("Season1"), Some(1));
        assert_eq!(season_folder_number("Seasonal"), None);
        assert_eq!(season_folder_number("Extras"), None);
    }
}
