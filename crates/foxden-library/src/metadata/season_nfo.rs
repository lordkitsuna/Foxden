//! `SeasonNfo`: `season.nfo` (`SeasonNfoParser`).

use foxden_core::dotnet_text;

use crate::metadata::common_fields;
use crate::metadata::nfo_data::NfoData;
use crate::metadata::xml_tree;

/// A season NFO.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeasonNfo {
    pub common: NfoData,
    pub season_number: Option<i32>,
}

/// Reads a `season.nfo` document.
#[must_use]
pub fn read_season(document: &str) -> SeasonNfo {
    let mut season = SeasonNfo::default();
    let roots = xml_tree::parse_roots(document);
    let Some(root) = roots.first() else {
        return season;
    };
    for child in root.elements() {
        match child.name.as_str() {
            "seasonnumber" => {
                if let Some(number) = dotnet_text::parse_int(&child.text()) {
                    season.season_number = Some(number);
                }
            }
            "seasonname" => season.common.names.name = Some(child.trimmed_text()),
            _ => common_fields::apply_common(child, &mut season.common),
        }
    }
    season
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_and_name() {
        let season = read_season(
            "<season><seasonnumber>2</seasonnumber><seasonname> Two </seasonname></season>",
        );
        assert_eq!(season.season_number, Some(2));
        assert_eq!(season.common.names.name.as_deref(), Some("Two"));
    }
}
