//! `ThemeMedia`: an item's theme songs or videos, as jellyfin-web's
//! `themeMediaPlayer` picks them: only when the user turned them on
//! (`enableThemeSongs`, `enableThemeVideos`, off by default; kept with
//! the display preferences, so the server knows whether to ask), not for
//! libraries, people, channels or programmes, inherited from the parents
//! (`InheritFromParent`), shuffled, videos before songs. The page carries
//! them as a marker (`ThemeMediaMarker`); the page script plays them,
//! songs on one `<audio>` kept across pages of the same owner, a video
//! behind the hero, and stops them when other media plays.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::AllThemeMediaResult;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::ThemeMediaResult;
use leptos::prelude::*;
use leptos::serde_json;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;

/// The `CustomPrefs` keys jellyfin-web names the settings by.
pub const SONGS_KEY: &str = "enableThemeSongs";
pub const VIDEOS_KEY: &str = "enableThemeVideos";

/// Which theme media the user wants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThemeChoice {
    pub songs: bool,
    pub videos: bool,
}

impl ThemeChoice {
    /// The choice kept in `prefs` (jellyfin-web's `toBoolean`: only
    /// "true" turns one on).
    pub fn from_prefs<'a>(prefs: impl Fn(&str) -> Option<&'a str>) -> Self {
        Self {
            songs: prefs(SONGS_KEY) == Some("true"),
            videos: prefs(VIDEOS_KEY) == Some("true"),
        }
    }
}

/// What plays on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeMedia {
    /// The item the media belong to (a series for its episodes).
    owner: String,
    video: bool,
    /// The stream addresses, in play order.
    sources: Vec<String>,
}

impl ThemeMedia {
    /// The theme media of `item` for a user choosing `choice`; `token`
    /// signs the stream addresses. `None` when nothing plays.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        item: &BaseItemDto,
        choice: ThemeChoice,
        token: &str,
    ) -> Result<Option<Self>, ApiFailure> {
        if !(choice.songs || choice.videos) || !has_theme_media(item) {
            return Ok(None);
        }
        let path = format!(
            "/Items/{}/ThemeMedia?InheritFromParent=true&SortBy=Random",
            item.id
        );
        let all: AllThemeMediaResult = api.get(caller, &path).await?;
        Ok(Self::choose(all, choice, token))
    }

    /// Videos when wanted and there are some, else songs when wanted.
    fn choose(all: AllThemeMediaResult, choice: ThemeChoice, token: &str) -> Option<Self> {
        let videos = all
            .theme_videos_result
            .filter(|result| choice.videos && !result.items.is_empty());
        let (result, video): (ThemeMediaResult, bool) = match videos {
            Some(videos) => (videos, true),
            None => (all.theme_songs_result.filter(|_| choice.songs)?, false),
        };
        let kind = if video { "Videos" } else { "Audio" };
        let sources: Vec<String> = result
            .items
            .iter()
            .map(|item| format!("{kind}/{}/stream?static=true&api_key={token}", item.id))
            .collect();
        (!sources.is_empty()).then(|| Self {
            owner: result.owner_id.to_string(),
            video,
            sources,
        })
    }
}

/// jellyfin-web's `excludeTypes` (its series timers are no items), and
/// no library views.
fn has_theme_media(item: &BaseItemDto) -> bool {
    let excluded = matches!(
        item.r#type,
        BaseItemKind::CollectionFolder
            | BaseItemKind::UserView
            | BaseItemKind::Person
            | BaseItemKind::Program
            | BaseItemKind::TvChannel
            | BaseItemKind::Channel
    );
    !excluded && item.collection_type.is_none()
}

/// The marker the page script reads: owner, kind and the addresses.
#[component]
pub fn ThemeMediaMarker(media: ThemeMedia) -> impl IntoView {
    let sources = serde_json::to_string(&media.sources).unwrap_or_default();
    let kind = if media.video { "video" } else { "audio" };
    view! {
        <div hidden=true data-theme-media=kind data-theme-owner=media.owner data-theme-sources=sources></div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxden_model::JfGuid;

    fn result(owner: &str, ids: &[&str]) -> ThemeMediaResult {
        ThemeMediaResult {
            owner_id: owner.parse::<JfGuid>().expect("guid"),
            items: ids
                .iter()
                .map(|id| BaseItemDto {
                    id: id.parse::<JfGuid>().expect("guid"),
                    ..BaseItemDto::default()
                })
                .collect(),
            ..ThemeMediaResult::default()
        }
    }

    #[test]
    fn videos_come_before_songs_when_both_are_wanted() {
        let owner = "0000000000000000000000000000000a";
        let song = "0000000000000000000000000000000b";
        let video = "0000000000000000000000000000000c";
        let all = || AllThemeMediaResult {
            theme_songs_result: Some(result(owner, &[song])),
            theme_videos_result: Some(result(owner, &[video])),
            ..AllThemeMediaResult::default()
        };
        let both = ThemeChoice {
            songs: true,
            videos: true,
        };
        let chosen = ThemeMedia::choose(all(), both, "t").expect("media");
        assert!(chosen.video);
        assert_eq!(
            chosen.sources,
            [format!("Videos/{video}/stream?static=true&api_key=t")]
        );
        let songs = ThemeChoice {
            songs: true,
            videos: false,
        };
        let chosen = ThemeMedia::choose(all(), songs, "t").expect("media");
        assert!(!chosen.video && chosen.owner == owner);
        assert_eq!(ThemeMedia::choose(all(), ThemeChoice::default(), "t"), None);
        let prefs = |key: &str| (key == SONGS_KEY).then_some("true");
        assert_eq!(ThemeChoice::from_prefs(prefs), songs);
    }
}
