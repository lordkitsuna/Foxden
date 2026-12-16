//! `SettingsStore`: the user's settings where jellyfin-web 10.11.11 keeps
//! them on the server: the user's configuration (`/Users/Me`, saved with
//! `POST /Users/Configuration`) and the `usersettings` display
//! preferences' `CustomPrefs` (client `emby`; `home_layout`), and the
//! player's preferences drawn from both (skip lengths, the "Up next"
//! card, playing the next episode).

use foxden_model::generated::objects::DisplayPreferencesDto;
use foxden_model::generated::objects::UserConfiguration;
use foxden_model::generated::objects::UserDto;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::home_layout;
use crate::player::PlayerPreferences;

/// jellyfin-web's skip lengths (seconds) and their defaults.
pub const SKIP_CHOICES: [u32; 6] = [5, 10, 15, 20, 25, 30];
const SKIP_BACK_DEFAULT: u32 = 10;
const SKIP_FORWARD_DEFAULT: u32 = 30;

/// Our copy of the "Up next" choice (see `up_next_card`).
const UP_NEXT_KEY: &str = "rsenablenextvideoinfooverlay";

/// The user's stored settings.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    pub configuration: UserConfiguration,
    pub preferences: DisplayPreferencesDto,
}

impl SettingsStore {
    /// Reads both at once.
    pub async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        let (user, preferences) = futures_util::join!(
            api.get::<UserDto>(caller, "/Users/Me"),
            api.get::<DisplayPreferencesDto>(caller, home_layout::PREFERENCES_PATH),
        );
        Ok(Self {
            configuration: user?.configuration.unwrap_or_default(),
            preferences: preferences?,
        })
    }

    /// Writes the user's configuration back.
    pub async fn save_configuration(
        &self,
        api: &ApiClient,
        caller: &Caller,
    ) -> Result<(), ApiFailure> {
        api.post_ignoring_answer(caller, "/Users/Configuration", &self.configuration)
            .await
    }

    /// Writes the display preferences back.
    pub async fn save_preferences(
        &self,
        api: &ApiClient,
        caller: &Caller,
    ) -> Result<(), ApiFailure> {
        api.post_ignoring_answer(caller, home_layout::PREFERENCES_PATH, &self.preferences)
            .await
    }

    /// A `CustomPrefs` value.
    pub fn pref(&self, key: &str) -> Option<&str> {
        self.preferences
            .custom_prefs
            .get(key)
            .and_then(Option::as_deref)
    }

    /// A boolean `CustomPrefs` value as jellyfin-web reads it
    /// (`toBoolean`: only "true" and "false" count).
    pub fn pref_flag(&self, key: &str, default: bool) -> bool {
        match self.pref(key) {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        }
    }

    /// Whether the "Up next" card shows. The server keeps
    /// `enableNextVideoInfoOverlay` as a typed value it answers as C#
    /// prints booleans ("False" until set), which jellyfin-web's
    /// `toBoolean` reads as its default, on; so our choice is kept beside
    /// it under our own key too (ADR 0037).
    pub fn up_next_card(&self) -> bool {
        match self.pref(UP_NEXT_KEY) {
            Some("true") => true,
            Some("false") => false,
            _ => self.pref_flag("enableNextVideoInfoOverlay", true),
        }
    }

    /// Stores the "Up next" choice under both keys.
    pub fn set_up_next_card(&mut self, on: bool) {
        self.set_pref("enableNextVideoInfoOverlay", on.to_string());
        self.set_pref(UP_NEXT_KEY, on.to_string());
    }

    pub fn set_pref(&mut self, key: &str, value: String) {
        self.preferences
            .custom_prefs
            .insert(key.to_owned(), Some(value));
    }

    /// `skipBackLength` in seconds (stored in ms).
    pub fn skip_back(&self) -> u32 {
        self.skip("skipBackLength", SKIP_BACK_DEFAULT)
    }

    /// `skipForwardLength` in seconds (stored in ms).
    pub fn skip_forward(&self) -> u32 {
        self.skip("skipForwardLength", SKIP_FORWARD_DEFAULT)
    }

    fn skip(&self, key: &str, default: u32) -> u32 {
        self.pref(key)
            .and_then(|value| value.trim().parse::<u32>().ok())
            .map(|milliseconds| milliseconds / 1000)
            .filter(|seconds| *seconds > 0)
            .unwrap_or(default)
    }

    /// What the player needs of these settings.
    pub fn player(&self) -> PlayerPreferences {
        PlayerPreferences {
            skip_back_seconds: f64::from(self.skip_back()),
            skip_forward_seconds: f64::from(self.skip_forward()),
            up_next_card: self.up_next_card(),
            autoplay_next: self.configuration.enable_next_episode_auto_play,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(prefs: &[(&str, &str)]) -> SettingsStore {
        let mut preferences = DisplayPreferencesDto::default();
        for (key, value) in prefs {
            preferences
                .custom_prefs
                .insert((*key).to_owned(), Some((*value).to_owned()));
        }
        SettingsStore {
            configuration: UserConfiguration::default(),
            preferences,
        }
    }

    #[test]
    fn jellyfin_web_defaults_and_values() {
        let defaults = store(&[]).player();
        assert_eq!(
            (defaults.skip_back_seconds, defaults.skip_forward_seconds),
            (10.0, 30.0)
        );
        assert!(defaults.up_next_card, "on unless switched off");
        let set = store(&[
            ("skipBackLength", "5000"),
            ("skipForwardLength", "15000"),
            (UP_NEXT_KEY, "false"),
        ])
        .player();
        assert_eq!(
            (set.skip_back_seconds, set.skip_forward_seconds),
            (5.0, 15.0)
        );
        assert!(!set.up_next_card);
        assert!(
            store(&[("enableNextVideoInfoOverlay", "False")]).up_next_card(),
            "the server's printing of an unset value reads as jellyfin-web's default"
        );
        assert_eq!(store(&[("skipBackLength", "junk")]).skip_back(), 10);
    }
}
