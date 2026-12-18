//! `LibraryDefaults`: the user's audio and subtitle defaults per library
//! (P23.8n, `/foxden/Users/{userId}/LibraryTrackDefaults`), a section
//! under the playback page's form (the audio language) and the subtitle
//! page's (the subtitle language and mode). Each choice starts with "as
//! my settings"; the server takes a set one before the user's own. Only
//! libraries of videos are listed; with the extension switched off the
//! section is left out.

use axum::http::StatusCode;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::CultureDto;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::posted_form::PostedForm;
use crate::translations::Translations;

/// Which page's part of the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultsPart {
    Audio,
    Subtitles,
}

impl DefaultsPart {
    /// Where the part's form posts.
    pub fn action(self) -> &'static str {
        match self {
            Self::Audio => "web/settings/playback/libraries",
            Self::Subtitles => "web/settings/subtitles/libraries",
        }
    }
}

/// A library's defaults as the server keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct StoredDefaults {
    #[serde(skip_serializing)]
    library_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subtitle_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subtitle_mode: Option<String>,
}

/// A library listed: its id and name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ListedLibrary {
    id: String,
    name: String,
}

/// The user's libraries of videos and their defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryDefaults {
    libraries: Vec<ListedLibrary>,
    stored: Vec<StoredDefaults>,
}

impl LibraryDefaults {
    /// The defaults of `user_id` for the libraries among `views`; `None`
    /// when the extension is switched off or no library has videos.
    ///
    /// # Errors
    /// The API call fails otherwise.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        user_id: &str,
        views: &[BaseItemDto],
    ) -> Result<Option<Self>, ApiFailure> {
        let libraries = video_libraries(views);
        if libraries.is_empty() {
            return Ok(None);
        }
        let path = format!("/foxden/Users/{user_id}/LibraryTrackDefaults");
        match api.get::<Vec<StoredDefaults>>(caller, &path).await {
            Ok(stored) => Ok(Some(Self { libraries, stored })),
            Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// The stored defaults of `library` (none set when absent).
    fn of(&self, library: &str) -> StoredDefaults {
        self.stored
            .iter()
            .find(|stored| same_id(&stored.library_id, library))
            .cloned()
            .unwrap_or_default()
    }

    /// The section for `part`: a choice per library and a save button.
    pub fn section(
        &self,
        part: DefaultsPart,
        cultures: &[CultureDto],
        modes: &[(&'static str, &'static str)],
        text: Translations,
    ) -> impl IntoView + use<> {
        let mut rows = Vec::new();
        for library in &self.libraries {
            let stored = self.of(&library.id);
            let fields = match part {
                DefaultsPart::Audio => language_choice(
                    format!("audio-{}", library.id),
                    "LabelAudioLanguagePreference",
                    stored.audio_language.as_deref(),
                    cultures,
                    text,
                )
                .into_any(),
                DefaultsPart::Subtitles => view! {
                    {language_choice(
                        format!("language-{}", library.id),
                        "LabelPreferredSubtitleLanguage",
                        stored.subtitle_language.as_deref(),
                        cultures,
                        text,
                    )}
                    {mode_choice(
                        format!("mode-{}", library.id),
                        stored.subtitle_mode.as_deref(),
                        modes,
                        text,
                    )}
                }
                .into_any(),
            };
            rows.push(view! {
                <fieldset class="library-defaults">
                    <legend>{library.name.clone()}</legend>
                    {fields}
                </fieldset>
            });
        }
        let help = match part {
            DefaultsPart::Audio => "FoxdenLibraryAudioHelp",
            DefaultsPart::Subtitles => "FoxdenLibrarySubtitleHelp",
        };
        view! {
            <form class="settings-form" method="post" action=part.action() data-in-place="">
                <h2>{text.get("FoxdenLibraryDefaults")}</h2>
                <p class="settings-hint">{text.get(help)}</p>
                {rows}
                <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
            </form>
        }
    }

    /// Saves the posted `form` of `part`, keeping the other part's
    /// choices; only libraries whose defaults changed are sent.
    ///
    /// # Errors
    /// An API call fails.
    pub async fn save(
        &self,
        api: &ApiClient,
        caller: &Caller,
        user_id: &str,
        part: DefaultsPart,
        form: &PostedForm,
    ) -> Result<(), ApiFailure> {
        let posted = |name: String| form.text(&name).filter(|value| !value.is_empty());
        for library in &self.libraries {
            let stored = self.of(&library.id);
            let mut wanted = stored.clone();
            match part {
                DefaultsPart::Audio => {
                    wanted.audio_language = posted(format!("audio-{}", library.id));
                }
                DefaultsPart::Subtitles => {
                    wanted.subtitle_language = posted(format!("language-{}", library.id));
                    wanted.subtitle_mode = posted(format!("mode-{}", library.id));
                }
            }
            if wanted != stored {
                let path = format!(
                    "/foxden/Users/{user_id}/LibraryTrackDefaults/{}",
                    library.id
                );
                api.post_ignoring_answer(caller, &path, &wanted).await?;
            }
        }
        Ok(())
    }
}

/// The libraries among `views` that hold videos.
fn video_libraries(views: &[BaseItemDto]) -> Vec<ListedLibrary> {
    views
        .iter()
        .filter(|view| {
            matches!(
                view.collection_type,
                None | Some(
                    CollectionType::Movies
                        | CollectionType::Tvshows
                        | CollectionType::Musicvideos
                        | CollectionType::Homevideos
                        | CollectionType::Unknown
                )
            )
        })
        .map(|view| ListedLibrary {
            id: view.id.to_string(),
            name: view.name.clone().unwrap_or_default(),
        })
        .collect()
}

/// A language choice for a library: "as my settings" first, then the
/// languages by three-letter code (as the user's own choice).
fn language_choice(
    name: String,
    label: &'static str,
    current: Option<&str>,
    cultures: &[CultureDto],
    text: Translations,
) -> impl IntoView + use<> {
    let current = current.unwrap_or_default().to_owned();
    let mut options = Vec::new();
    for culture in cultures {
        let Some(code) = culture.three_letter_iso_language_name.clone() else {
            continue;
        };
        let selected = code == current;
        options.push(
            view! { <option value=code selected=selected>{culture.display_name.clone()}</option> },
        );
    }
    view! {
        <select name=name aria-label=text.get(label)>
            <option value="" selected=current.is_empty()>{text.get("FoxdenUseMySettings")}</option>
            {options}
        </select>
    }
}

/// A subtitle mode choice for a library: "as my settings" first.
fn mode_choice(
    name: String,
    current: Option<&str>,
    modes: &[(&'static str, &'static str)],
    text: Translations,
) -> impl IntoView + use<> {
    let current = current.unwrap_or_default().to_owned();
    let options = modes
        .iter()
        .map(|(value, label)| {
            view! { <option value=*value selected=*value == current>{text.get(label)}</option> }
        })
        .collect_view();
    view! {
        <select name=name aria-label=text.get("LabelSubtitlePlaybackMode")>
            <option value="" selected=current.is_empty()>{text.get("FoxdenUseMySettings")}</option>
            {options}
        </select>
    }
}

/// Whether two ids name the same thing (with or without dashes, any case).
fn same_id(left: &str, right: &str) -> bool {
    let plain = |id: &str| id.replace('-', "").to_ascii_lowercase();
    plain(left) == plain(right)
}
