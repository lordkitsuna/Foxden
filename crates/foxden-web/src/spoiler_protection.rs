//! `SpoilerProtection`: the user's spoiler protection (ours, ADR 0039):
//! episodes neither played nor started get their own pictures blurred
//! and their descriptions folded away. Kept in the `usersettings`
//! display preferences (`rsspoilerprotection`), loaded with the shell's
//! data and provided to the page's components.

use std::collections::BTreeMap;

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::item_image::CardImage;

/// Where the setting is kept.
pub const PREF_KEY: &str = "rsspoilerprotection";

/// The blur asked of the server for a protected picture.
const BLUR: u32 = 24;

/// Whether the user protects themselves from spoilers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpoilerProtection {
    pub enabled: bool,
}

impl SpoilerProtection {
    /// The setting in `CustomPrefs`; off unless "true".
    pub fn from_prefs(prefs: &BTreeMap<String, Option<String>>) -> Self {
        Self {
            enabled: prefs.get(PREF_KEY).and_then(Option::as_deref) == Some("true"),
        }
    }

    /// The page's setting (off where none was provided).
    pub fn current() -> Self {
        use_context::<Self>().unwrap_or_default()
    }

    /// Whether `item` is protected: an episode neither played nor
    /// started.
    pub fn hides(self, item: &BaseItemDto) -> bool {
        if !self.enabled || item.r#type != BaseItemKind::Episode {
            return false;
        }
        let Some(data) = item.user_data.as_ref() else {
            return true;
        };
        let started = data.playback_position_ticks > 0
            || data.played_percentage.is_some_and(|percent| percent > 0.0);
        !data.played && !started
    }

    /// `image` of `item`, blurred when it is the protected item's own.
    pub fn image(self, item: &BaseItemDto, image: Option<CardImage>) -> Option<CardImage> {
        let image = image?;
        if self.hides(item) && image.is_of(&item.id) {
            Some(image.blurred(BLUR))
        } else {
            Some(image)
        }
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::JfGuid;
    use foxden_model::generated::objects::UserItemDataDto;

    use super::*;
    use crate::item_image;

    fn episode(played: bool, position: i64) -> BaseItemDto {
        BaseItemDto {
            id: JfGuid::default(),
            r#type: BaseItemKind::Episode,
            image_tags: Some(BTreeMap::from([("Primary".to_owned(), "t".to_owned())])),
            user_data: Some(UserItemDataDto {
                played,
                playback_position_ticks: position,
                ..UserItemDataDto::default()
            }),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn only_unstarted_episodes_are_protected() {
        let on = SpoilerProtection { enabled: true };
        assert!(on.hides(&episode(false, 0)), "not seen yet");
        assert!(!on.hides(&episode(true, 0)), "played");
        assert!(!on.hides(&episode(false, 5_000_000)), "started");
        let movie = BaseItemDto {
            r#type: BaseItemKind::Movie,
            ..episode(false, 0)
        };
        assert!(!on.hides(&movie), "episodes only");
        assert!(
            !SpoilerProtection::default().hides(&episode(false, 0)),
            "off"
        );
    }

    #[test]
    fn own_pictures_are_blurred() {
        let on = SpoilerProtection { enabled: true };
        let item = episode(false, 0);
        let still = on
            .image(&item, item_image::own_primary(&item))
            .expect("a still");
        assert!(still.src(300).contains("&blur=24"), "{}", still.src(300));
        let prefs = BTreeMap::from([(PREF_KEY.to_owned(), Some("true".to_owned()))]);
        assert!(SpoilerProtection::from_prefs(&prefs).enabled);
        assert!(!SpoilerProtection::from_prefs(&BTreeMap::new()).enabled);
    }
}
