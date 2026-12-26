//! `ShellData`: what the app shell around every signed-in page shows:
//! the user's name and libraries.

use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::DisplayPreferencesDto;
use foxden_model::generated::objects::UserConfiguration;
use foxden_model::generated::objects::UserDto;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::asset;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::home_layout;
use crate::home_layout::HomeLayout;
use crate::music_player::MusicLabels;
use crate::music_player::MusicTarget;
use crate::settings_store::SettingsStore;
use crate::spoiler_protection::SpoilerProtection;
use crate::sync_play_bar::SyncPlayLabels;
use crate::sync_play_bar::SyncPlayTarget;
use crate::theme_media::ThemeChoice;

/// The shell's data.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the user policy's independent flags, each read by name"
)]
pub struct ShellData {
    pub user_name: String,
    /// The user's id (32 hex digits), for settings kept per user in the
    /// browser.
    pub user_id: String,
    /// The tag of the user's image, when they have one.
    pub image_tag: Option<String>,
    /// The user's libraries (`/UserViews`), in their order.
    pub views: Vec<BaseItemDto>,
    /// Libraries the user left out of the home page's Latest rows.
    pub latest_excludes: Vec<String>,
    /// Whether the user may open the dashboard.
    pub is_administrator: bool,
    /// Whether the user may upload subtitles (`EnableSubtitleManagement`).
    pub manages_subtitles: bool,
    /// Whether the user may make and fill collections
    /// (`EnableCollectionManagement`).
    pub manages_collections: bool,
    /// Whether the user may delete anywhere or in some libraries
    /// (`EnableContentDeletion`, `EnableContentDeletionFromFolders`).
    pub deletes_content: bool,
    /// The user's spoiler protection (ADR 0039).
    pub spoilers: SpoilerProtection,
    /// The theme media the user wants played.
    pub theme: ThemeChoice,
    /// The user's display settings (page size, banner, Next Up).
    pub display: DisplayChoices,
    /// The home page's sections, from the same display preferences (the
    /// home page reads them here instead of asking again).
    pub home_layout: HomeLayout,
    /// The user's configuration and display preferences as read, for the
    /// player's settings (`playback_target`), which need not ask again.
    pub settings: SettingsStore,
    /// Where the page belongs, highlighted in the drawer.
    pub section: Section,
    /// The music player's props, when the shell shows it (a music page,
    /// or a browser with a queue; ADR 0035).
    pub music: Option<MusicTarget>,
    /// The SyncPlay bar's props, while the browser is in a group.
    pub sync_play: Option<SyncPlayTarget>,
}

/// The drawer entry a page belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    Home,
    Favorites,
    /// A library, by id.
    Library(String),
    /// The administrators' dashboard.
    Dashboard,
    /// Neither (an item's page).
    Other,
}

impl ShellData {
    /// Loads the user and their libraries.
    pub async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        let (user, views, preferences) = futures_util::join!(
            api.get::<UserDto>(caller, "/Users/Me"),
            api.get::<BaseItemDtoQueryResult>(caller, "/UserViews"),
            api.get::<DisplayPreferencesDto>(caller, home_layout::PREFERENCES_PATH),
        );
        let (user, views) = (user?, views?);
        let preferences = preferences.ok();
        let (spoilers, theme, display, home_layout) = preferences
            .as_ref()
            .map(|preferences| {
                let prefs = &preferences.custom_prefs;
                let pref = |key: &str| prefs.get(key).and_then(Option::as_deref);
                (
                    SpoilerProtection::from_prefs(prefs),
                    ThemeChoice::from_prefs(pref),
                    DisplayChoices::from_prefs(pref),
                    HomeLayout::from_prefs(prefs),
                )
            })
            .unwrap_or_default();
        let configuration = user.configuration.clone().unwrap_or_default();
        let latest_excludes = configuration
            .latest_items_excludes
            .iter()
            .map(ToString::to_string)
            .collect();
        let settings = SettingsStore {
            configuration,
            preferences: preferences.unwrap_or_default(),
        };
        let user_id = user.id.to_string();
        let is_administrator = user
            .policy
            .as_ref()
            .is_some_and(|policy| policy.is_administrator);
        let manages_subtitles = user
            .policy
            .as_ref()
            .is_some_and(|policy| policy.enable_subtitle_management);
        let manages_collections = user
            .policy
            .as_ref()
            .is_some_and(|policy| policy.enable_collection_management);
        let deletes_content = user.policy.as_ref().is_some_and(|policy| {
            policy.enable_content_deletion
                || policy
                    .enable_content_deletion_from_folders
                    .as_ref()
                    .is_some_and(|folders| !folders.is_empty())
        });
        // A SyncPlay group may play tracks (P21.6).
        let wants_music = caller.has_music_queue() || caller.sync_play_group().is_some();
        let music = wants_music
            .then(|| music_target(caller, &user_id))
            .flatten();
        let sync_play = caller
            .sync_play_group()
            .and_then(|group_id| sync_play_target(caller, group_id));
        Ok(Self {
            latest_excludes,
            music,
            sync_play,
            user_id,
            image_tag: user.primary_image_tag,
            user_name: user.name.unwrap_or_default(),
            views: views.items,
            is_administrator,
            manages_subtitles,
            manages_collections,
            deletes_content,
            spoilers,
            theme,
            display,
            home_layout,
            settings,
            section: Section::Home,
        })
    }

    /// A guest's shell (P21.5), without asking the API (a guest may not
    /// read users or libraries): no libraries, the SyncPlay bar, and the
    /// music player for a group playing tracks.
    #[must_use]
    pub fn guest(caller: &Caller) -> Self {
        let sync_play = caller
            .sync_play_group()
            .and_then(|group_id| sync_play_target(caller, group_id));
        let music = sync_play
            .is_some()
            .then(|| music_target(caller, ""))
            .flatten()
            .map(|music| MusicTarget {
                reports: false,
                ..music
            });
        Self {
            user_name: String::new(),
            user_id: String::new(),
            image_tag: None,
            views: Vec::new(),
            latest_excludes: Vec::new(),
            is_administrator: false,
            manages_subtitles: false,
            manages_collections: false,
            deletes_content: false,
            spoilers: SpoilerProtection::default(),
            theme: ThemeChoice::default(),
            display: DisplayChoices::default(),
            home_layout: HomeLayout::default(),
            settings: SettingsStore {
                configuration: UserConfiguration::default(),
                preferences: DisplayPreferencesDto::default(),
            },
            section: Section::Other,
            music,
            sync_play,
        }
    }

    /// The same, with the music player (a music page).
    #[must_use]
    pub fn with_music_player(mut self, caller: &Caller) -> Self {
        if self.music.is_none() {
            self.music = music_target(caller, &self.user_id);
        }
        self
    }

    /// The same, belonging to `section`.
    #[must_use]
    pub fn in_section(self, section: Section) -> Self {
        Self { section, ..self }
    }
}

/// The SyncPlay bar's props for `caller` (signed in) in `group_id`.
fn sync_play_target(caller: &Caller, group_id: &str) -> Option<SyncPlayTarget> {
    let token = caller.token()?;
    let text = caller.translations();
    let label = |key: &'static str| text.get(key).to_owned();
    let cookie_path = caller.base().web("");
    Some(SyncPlayTarget {
        api: BrowserApi::new(caller.authorization()),
        group_id: group_id.to_owned(),
        device_id: caller.device_id().to_owned(),
        api_key: token.to_owned(),
        cookie_path: cookie_path.trim_end_matches('/').to_owned(),
        guest: caller.is_guest(),
        labels: SyncPlayLabels {
            title: label("ButtonSyncPlay"),
            leave: label("LabelSyncPlayLeaveGroup"),
            user_joined: label("MessageSyncPlayUserJoined"),
            user_left: label("MessageSyncPlayUserLeft"),
            group_missing: label("MessageSyncPlayGroupDoesNotExist"),
            access_denied: label("MessageSyncPlayLibraryAccessDenied"),
        },
    })
}

/// The music player's props for `caller` (signed in).
fn music_target(caller: &Caller, user_id: &str) -> Option<MusicTarget> {
    let token = caller.token()?;
    let text = caller.translations();
    let label = |key: &'static str| text.get(key).to_owned();
    Some(MusicTarget {
        api: BrowserApi::new(caller.authorization()),
        device_id: caller.device_id().to_owned(),
        api_key: token.to_owned(),
        user_id: user_id.to_owned(),
        icons: asset::ICONS.href(),
        reports: true,
        labels: MusicLabels {
            play: label("Play"),
            pause: label("ButtonPause"),
            previous: label("ButtonPreviousTrack"),
            next: label("ButtonNextTrack"),
            mute: label("Mute"),
            unmute: label("Unmute"),
            failed: label("HeaderPlaybackError"),
            shuffle: label("Shuffle"),
            repeat: label("Repeat"),
            repeat_all: label("RepeatAll"),
            repeat_one: label("RepeatOne"),
            next_up: label("NextUp"),
            history: label("HeaderRecentlyPlayed"),
            remove: label("ButtonRemove"),
            close: label("ButtonClose"),
            crossfade: label("FoxdenCrossfade"),
            off: label("Off"),
            lyrics: label("Lyrics"),
            add_to_playlist: label("AddToPlaylist"),
        },
    })
}
