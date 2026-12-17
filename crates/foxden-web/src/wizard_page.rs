//! The startup wizard (`/web/wizard/...`), as jellyfin-web's: welcome
//! (server name, display language), the first user, the libraries (the
//! dashboard's add form and folder browser), the metadata language and
//! country, remote access, and finish (`POST /Startup/Complete`), then
//! the sign-in page. Until it is finished the sign-in page sends the
//! browser here; once finished these pages send it home. The API lets an
//! unsigned browser make these calls while the wizard is not finished.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::LocalizationOption;
use foxden_model::generated::objects::PublicSystemInfo;
use foxden_model::generated::objects::StartupConfigurationDto;
use foxden_model::generated::objects::StartupRemoteAccessDto;
use foxden_model::generated::objects::StartupUserDto;
use foxden_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::asset;
use crate::caller::Caller;
use crate::config_form::Choice;
use crate::display_choices::DisplayChoices;
use crate::folder_browser::FolderListing;
use crate::libraries_page;
use crate::libraries_page::AddQuery;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::rich_text::RichText;
use crate::server_settings_page;
use crate::spoiler_protection::SpoilerProtection;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A wizard step, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Start,
    User,
    Library,
    Settings,
    Remote,
    Finish,
}

impl Step {
    const ALL: [Self; 6] = [
        Self::Start,
        Self::User,
        Self::Library,
        Self::Settings,
        Self::Remote,
        Self::Finish,
    ];

    fn from_path(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|step| step.path() == path)
    }

    fn path(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::User => "user",
            Self::Library => "library",
            Self::Settings => "settings",
            Self::Remote => "remote",
            Self::Finish => "finish",
        }
    }

    /// The step after this one.
    fn next(self) -> Self {
        let index = Self::ALL.iter().position(|step| *step == self).unwrap_or(0);
        Self::ALL.get(index + 1).copied().unwrap_or(Self::Finish)
    }

    /// The step before this one.
    fn previous(self) -> Option<Self> {
        let index = Self::ALL.iter().position(|step| *step == self)?;
        index
            .checked_sub(1)
            .and_then(|before| Self::ALL.get(before).copied())
    }

    fn title(self) -> &'static str {
        match self {
            Self::Start => "WelcomeToProject",
            Self::User => "TellUsAboutYourself",
            Self::Library => "HeaderSetupLibrary",
            Self::Settings => "HeaderPreferredMetadataLanguage",
            Self::Remote => "HeaderConfigureRemoteAccess",
            Self::Finish => "LabelYoureDone",
        }
    }
}

/// Whether the server's setup is finished.
pub async fn is_completed(api: &ApiClient, caller: &Caller) -> Result<bool, ApiFailure> {
    let info: PublicSystemInfo = api.get(caller, "/System/Info/Public").await?;
    Ok(info.startup_wizard_completed.unwrap_or(true))
}

/// `GET /web/wizard`: the first step.
pub async fn start(caller: Caller) -> Redirect {
    Redirect::to(&caller.base().web("wizard/start"))
}

/// What a step was given in its address (the library step's browser).
pub type StepQuery = AddQuery;

/// `GET /web/wizard/{step}`.
pub async fn show(
    State(state): State<WebState>,
    Path(step): Path<String>,
    Query(query): Query<StepQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let Some(step) = Step::from_path(&step) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if is_completed(&state.api, &caller).await? {
        return Ok(Redirect::to(&caller.base().web("")).into_response());
    }
    let text = caller.translations();
    let content = StepContent::load(&state.api, &caller, step, query).await?;
    let body = move || {
        let form = content.render(step, text);
        let back = step.previous().map(|previous| {
            view! { <a class="button secondary" href=format!("web/wizard/{}", previous.path())>{text.get("Previous")}</a> }
        });
        view! {
            <div class="login-page">
                <div class="login wizard">
                    <span class="brand">
                        <img src=asset::LOGO.href() alt=""/>
                        <span>"Foxden"</span>
                    </span>
                    <h1>{text.get(step.title())}</h1>
                    {form}
                    {back}
                </div>
            </div>
        }
    };
    let page = Page {
        title: text.get(step.title()),
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    Ok(page_shell::render(page, body))
}

/// What a step shows, loaded before the page is drawn.
enum StepContent {
    Start {
        configuration: StartupConfigurationDto,
        languages: Vec<LocalizationOption>,
    },
    User(StartupUserDto),
    Library {
        libraries: Vec<VirtualFolderInfo>,
        query: AddQuery,
        listing: FolderListing,
    },
    Settings {
        configuration: StartupConfigurationDto,
        languages: Vec<Choice>,
        countries: Vec<Choice>,
    },
    Remote,
    Finish,
}

impl StepContent {
    async fn load(
        api: &ApiClient,
        caller: &Caller,
        step: Step,
        query: AddQuery,
    ) -> Result<Self, ApiFailure> {
        Ok(match step {
            Step::Start => {
                let (configuration, languages) = futures_util::join!(
                    api.get::<StartupConfigurationDto>(caller, "/Startup/Configuration"),
                    api.get::<Vec<LocalizationOption>>(caller, "/Localization/Options"),
                );
                Self::Start {
                    configuration: configuration?,
                    languages: languages?,
                }
            }
            Step::User => Self::User(api.get(caller, "/Startup/User").await?),
            Step::Library => {
                let (libraries, listing) = futures_util::join!(
                    api.get::<Vec<VirtualFolderInfo>>(caller, "/Library/VirtualFolders"),
                    FolderListing::load(api, caller, query.folder()),
                );
                Self::Library {
                    libraries: libraries?,
                    query,
                    listing: listing?,
                }
            }
            Step::Settings => {
                let (configuration, choices) = futures_util::join!(
                    api.get::<StartupConfigurationDto>(caller, "/Startup/Configuration"),
                    server_settings_page::metadata_choices(api, caller),
                );
                let (languages, countries) = choices?;
                Self::Settings {
                    configuration: configuration?,
                    languages,
                    countries,
                }
            }
            Step::Remote => Self::Remote,
            Step::Finish => Self::Finish,
        })
    }

    fn render(self, step: Step, text: Translations) -> AnyView {
        let action = format!("web/wizard/{}", step.path());
        match self {
            Self::Start {
                configuration,
                languages,
            } => start_form(configuration, languages, action, text),
            Self::User(user) => user_form(user, action, text),
            Self::Library {
                libraries,
                query,
                listing,
            } => library_form(libraries, query, listing, text),
            Self::Settings {
                configuration,
                languages,
                countries,
            } => settings_form(configuration, languages, countries, action, text),
            Self::Remote => remote_form(action, text),
            Self::Finish => finish_form(action, text),
        }
    }
}

/// The welcome step: server name and display language.
fn start_form(
    configuration: StartupConfigurationDto,
    languages: Vec<LocalizationOption>,
    action: String,
    text: Translations,
) -> AnyView {
    let current = configuration.ui_culture.unwrap_or_default();
    let options = languages
        .into_iter()
        .filter_map(|option| Some((option.value?, option.name?)))
        .map(|(value, name)| {
            let selected = value == current;
            view! { <option value=value selected=selected>{name}</option> }
        })
        .collect_view();
    view! {
        <p>{text.get("ThisWizardWillGuideYou")}</p>
        <form method="post" action=action>
            <label class="field">
                {text.get("LabelServerName")}
                <input name="server-name" value=configuration.server_name.unwrap_or_default()/>
            </label>
            <label class="field">
                {text.get("LabelPreferredDisplayLanguage")}
                <select name="language">{options}</select>
            </label>
            <button class="button" type="submit">{text.get("Next")}</button>
        </form>
    }
    .into_any()
}

/// The first user.
fn user_form(user: StartupUserDto, action: String, text: Translations) -> AnyView {
    view! {
        <p>{text.get("UserProfilesIntro")}</p>
        <form method="post" action=action>
            <label class="field">
                {text.get("LabelUsername")}
                <input name="name" value=user.name.unwrap_or_default() required=true autocomplete="username"/>
            </label>
            <label class="field">
                {text.get("LabelPassword")}
                <input name="password" type="password" autocomplete="new-password"/>
            </label>
            <label class="field">
                {text.get("LabelPasswordConfirm")}
                <input name="confirm" type="password" autocomplete="new-password"/>
            </label>
            <p class="settings-hint">{text.get("MoreUsersCanBeAddedLater")}</p>
            <button class="button" type="submit">{text.get("Next")}</button>
        </form>
    }
    .into_any()
}

/// The libraries so far and the add form.
fn library_form(
    libraries: Vec<VirtualFolderInfo>,
    query: AddQuery,
    listing: FolderListing,
    text: Translations,
) -> AnyView {
    let names = libraries
        .into_iter()
        .map(|library| {
            let label = text.get(libraries_page::content_type_label(library.collection_type));
            view! { <li><strong>{library.name.unwrap_or_default()}</strong>" · "{label}</li> }
        })
        .collect_view();
    let form = libraries_page::add_library_form(&query, listing, "web/wizard/library", text);
    // Next posts the add form too: a library filled in is added, not lost.
    view! {
        <ul class="wizard-libraries">{names}</ul>
        {form}
        <p class="settings-hint">{text.get("FoxdenWizardLibraryNext")}</p>
        <button class="button" type="submit" form=libraries_page::ADD_FORM formmethod="post"
            name="next" value="1">{text.get("Next")}</button>
    }
    .into_any()
}

/// The metadata language and country.
fn settings_form(
    configuration: StartupConfigurationDto,
    languages: Vec<Choice>,
    countries: Vec<Choice>,
    action: String,
    text: Translations,
) -> AnyView {
    let select = |name: &'static str, choices: Vec<Choice>, current: Option<String>| {
        let current = current.unwrap_or_default();
        let options = choices
            .into_iter()
            .map(|choice| {
                let selected = choice.value == current;
                view! { <option value=choice.value selected=selected>{choice.label}</option> }
            })
            .collect_view();
        view! { <select name=name>{options}</select> }
    };
    view! {
        <p>{text.get("DefaultMetadataLangaugeDescription")}</p>
        <form method="post" action=action>
            <label class="field">
                {text.get("LabelLanguage")}
                {select("language", languages, configuration.preferred_metadata_language)}
            </label>
            <label class="field">
                {text.get("LabelCountry")}
                {select("country", countries, configuration.metadata_country_code)}
            </label>
            <button class="button" type="submit">{text.get("Next")}</button>
        </form>
    }
    .into_any()
}

/// Remote access.
fn remote_form(action: String, text: Translations) -> AnyView {
    view! {
        <form method="post" action=action>
            <label class="settings-toggle">
                <input type="checkbox" name="remote" value="true" checked=true/>
                {text.get("AllowRemoteAccess")}
            </label>
            <p class="settings-hint">{text.get("AllowRemoteAccessHelp")}</p>
            <button class="button" type="submit">{text.get("Next")}</button>
        </form>
    }
    .into_any()
}

/// The last step.
fn finish_form(action: String, text: Translations) -> AnyView {
    view! {
        <p><RichText text=text.get("WizardCompleted")/></p>
        <form method="post" action=action>
            <button class="button" type="submit">{text.get("LabelFinish")}</button>
        </form>
    }
    .into_any()
}

/// `POST /web/wizard/{step}`: stores the step, then the next one.
pub async fn save(
    State(state): State<WebState>,
    Path(step): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some(step) = Step::from_path(&step) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if is_completed(&state.api, &caller).await? {
        return Ok(Redirect::to(&caller.base().web("")).into_response());
    }
    let form = PostedForm::parse(&body);
    let next = apply(&state.api, &caller, step, &form).await?;
    Ok(Redirect::to(&caller.base().web(&next)).into_response())
}

/// Sends one step's answers; where the browser goes next.
async fn apply(
    api: &ApiClient,
    caller: &Caller,
    step: Step,
    form: &PostedForm,
) -> Result<String, ApiFailure> {
    let next = format!("wizard/{}", step.next().path());
    match step {
        Step::Start | Step::Settings => {
            let mut configuration: StartupConfigurationDto =
                api.get(caller, "/Startup/Configuration").await?;
            if step == Step::Start {
                configuration.server_name = form.text("server-name");
                configuration.ui_culture = form.text("language");
            } else {
                configuration.preferred_metadata_language = form.text("language");
                configuration.metadata_country_code = form.text("country");
            }
            api.post_ignoring_answer(caller, "/Startup/Configuration", &configuration)
                .await?;
        }
        Step::User => {
            if form.value("password") != form.value("confirm") {
                return Ok("wizard/user".to_owned());
            }
            let user = StartupUserDto {
                name: form.text("name"),
                password: form.value("password").map(str::to_owned),
            };
            api.post_ignoring_answer(caller, "/Startup/User", &user)
                .await?;
        }
        Step::Library => {
            if libraries_page::library_name(form).is_some() {
                libraries_page::create_library(api, caller, form).await?;
            }
            // "Next" moves on; "OK" stays to add another.
            let next = if form.has("next") {
                "wizard/settings"
            } else {
                "wizard/library"
            };
            return Ok(next.to_owned());
        }
        Step::Remote => {
            let remote = StartupRemoteAccessDto {
                enable_remote_access: form.has("remote"),
                enable_automatic_port_mapping: false,
            };
            api.post_ignoring_answer(caller, "/Startup/RemoteAccess", &remote)
                .await?;
        }
        Step::Finish => {
            api.post_empty(caller, "/Startup/Complete").await?;
            return Ok("login".to_owned());
        }
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_follow_jellyfin_webs_order() {
        let order: Vec<&str> = Step::ALL.into_iter().map(Step::path).collect();
        assert_eq!(
            order,
            ["start", "user", "library", "settings", "remote", "finish"]
        );
        assert_eq!(Step::Library.next(), Step::Settings);
        assert_eq!(Step::Start.previous(), None);
        assert_eq!(Step::Finish.next(), Step::Finish);
        assert_eq!(Step::from_path("remote"), Some(Step::Remote));
    }
}
