//! Item names as jellyfin-web's `itemHelper.getDisplayName` writes them:
//! specials as "Special - Name", other episodes with their number.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;

use crate::translations::Translations;

/// Whether an episode's number carries its season ("S1:E2 - Name") or
/// not ("2. Name").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentInfo {
    Include,
    Omit,
}

/// The name `item` is shown by.
pub fn display_name(item: &BaseItemDto, parent_info: ParentInfo, text: Translations) -> String {
    let name = item.name.clone().unwrap_or_default();
    if item.r#type != BaseItemKind::Episode {
        return name;
    }
    if item.parent_index_number == Some(0) {
        return text.format("ValueSpecialEpisodeName", &name);
    }
    let (Some(season), Some(episode)) = (item.parent_index_number, item.index_number) else {
        return name;
    };
    let (mut number, separator) = match parent_info {
        ParentInfo::Include => (format!("S{season}:E{episode}"), " - "),
        ParentInfo::Omit => (episode.to_string(), ". "),
    };
    if let Some(end) = item.index_number_end {
        number = format!("{number}-{end}");
    }
    if name.is_empty() {
        number
    } else {
        format!("{number}{separator}{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episodes_carry_their_numbers() {
        let text = Translations::choose(None, None);
        let mut episode = BaseItemDto {
            r#type: BaseItemKind::Episode,
            name: Some("Pilot".to_owned()),
            parent_index_number: Some(1),
            index_number: Some(2),
            ..BaseItemDto::default()
        };
        assert_eq!(
            display_name(&episode, ParentInfo::Include, text),
            "S1:E2 - Pilot"
        );
        assert_eq!(display_name(&episode, ParentInfo::Omit, text), "2. Pilot");
        episode.index_number_end = Some(3);
        assert_eq!(display_name(&episode, ParentInfo::Omit, text), "2-3. Pilot");
        episode.parent_index_number = Some(0);
        assert_eq!(
            display_name(&episode, ParentInfo::Omit, text),
            "Special - Pilot"
        );
    }
}
