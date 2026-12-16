//! One user's dashboard pages (`/web/dashboard/users/{id}/...`), as
//! jellyfin-web's, with tabs between them: Profile (name and the
//! policy's switches; Live TV, deletion, SyncPlay and login providers
//! left out), Access (libraries and devices), Parental Control (highest
//! rating, unrated items, allowed and blocked tags; access schedules left
//! out) and Password. The policy is edited as the server answers it
//! (`config_form`, `access_list`) and sent back whole.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::DeviceInfoDtoQueryResult;
use foxden_model::generated::objects::ParentalRating;
use foxden_model::generated::objects::UpdateUserPassword;
use foxden_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::access_list;
use crate::access_list::AccessFieldset;
use crate::access_list::AccessList;
use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::sign_in_tab;
use crate::sign_in_tab::SignInTab;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A user's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserTab {
    Profile,
    Access,
    Parental,
    Password,
    SignIn,
}

impl UserTab {
    const ALL: [Self; 5] = [
        Self::Profile,
        Self::Access,
        Self::Parental,
        Self::Password,
        Self::SignIn,
    ];

    fn from_path(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.path() == path)
    }

    fn path(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Access => "access",
            Self::Parental => "parental",
            Self::Password => "password",
            Self::SignIn => "signin",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Access => "TabAccess",
            Self::Parental => "TabParentalControl",
            Self::Password => "HeaderPassword",
            Self::SignIn => "FoxdenSignInTab",
        }
    }
}

/// What a page says after a save (`?saved=`).
#[derive(Debug, Default, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    saved: Option<String>,
}

/// `GET /web/dashboard/users/{id}/{tab}`.
pub async fn show(
    State(state): State<WebState>,
    Path((id, tab)): Path<(String, String)>,
    Query(outcome): Query<Outcome>,
    caller: Caller,
) -> Result<Response, PageError> {
    let Some(tab) = UserTab::from_path(&tab).filter(|_| user_data_change::is_item_id(&id)) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let user: Value = state.api.get(&caller, &format!("/Users/{id}")).await?;
    let text = caller.translations();
    let is_self = shell.user_id.replace('-', "") == id.replace('-', "");
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let action = format!("web/dashboard/users/{id}/{}", tab.path());
    let content = match tab {
        UserTab::Profile => TabContent::Profile(user.clone()),
        UserTab::Access => TabContent::Access(access_lists(&state.api, &caller).await?, policy),
        UserTab::Parental => {
            TabContent::Parental(parental_sections(&state.api, &caller, text).await?, policy)
        }
        UserTab::Password => TabContent::Password {
            is_self,
            local: sign_in_tab::uses_local_password(&user_provider(&policy)),
        },
        UserTab::SignIn => TabContent::SignIn(
            sign_in_tab::load(&state.api, &caller, &id, user_provider(&policy)).await?,
        ),
    };
    let message = outcome.saved.map(|kind| {
        view! { <p class="settings-hint" role="status">{text.get(saved_message(&kind))}</p> }
    });
    let title = title_of(&user);
    let heading = title.clone();
    let tabs = user_tabs(&id, tab, text);
    let spoilers = shell.spoilers;
    let body = move || {
        // Built here, inside the page's owner: components ask for context.
        let form = content.render(&action, text);
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{heading}</h1>
                <DashboardFrame current=DashboardPage::Users>
                    {tabs}
                    {message}
                    {form}
                </DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}

/// What a tab shows, loaded before the page is drawn.
enum TabContent {
    Profile(Value),
    Access(Vec<AccessList>, Value),
    Parental(Vec<ConfigSection>, Value),
    Password { is_self: bool, local: bool },
    SignIn(SignInTab),
}

impl TabContent {
    fn render(self, action: &str, text: Translations) -> AnyView {
        match self {
            Self::Profile(user) => profile_form(&user, action, text).into_any(),
            Self::Access(lists, policy) => access_form(lists, policy, action, text).into_any(),
            Self::Parental(sections, policy) => {
                config_form::render(sections, &policy, action, text).into_any()
            }
            Self::Password { local: false, .. } => view! {
                <p class="settings-hint">{text.get("FoxdenPasswordKeptByProvider")}</p>
            }
            .into_any(),
            Self::Password { is_self, .. } => password_form(action, is_self, text).into_any(),
            Self::SignIn(tab) => sign_in_tab::render(tab, action, text).into_any(),
        }
    }
}

/// The message key for a save's outcome (`?saved=`).
fn saved_message(saved: &str) -> &'static str {
    match saved {
        "mismatch" => "PasswordMatchError",
        "reset" => "PasswordResetComplete",
        "password" => "PasswordSaved",
        other => sign_in_tab::message_key(other).unwrap_or("SettingsSaved"),
    }
}

/// The policy's `AuthenticationProviderId`.
fn user_provider(policy: &Value) -> String {
    policy
        .get("AuthenticationProviderId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn title_of(user: &Value) -> String {
    user.get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The tabs between a user's pages.
fn user_tabs(id: &str, current: UserTab, text: Translations) -> impl IntoView + use<> {
    let links = UserTab::ALL
        .into_iter()
        .map(|tab| {
            let href = format!("web/dashboard/users/{id}/{}", tab.path());
            let aria_current = (tab == current).then_some("page");
            view! { <a class="tab" href=href aria-current=aria_current>{text.get(tab.label())}</a> }
        })
        .collect_view();
    view! { <nav class="tabs">{links}</nav> }
}

/// The profile's switches (jellyfin-web's, those we have).
fn profile_sections() -> Vec<ConfigSection> {
    let flag =
        |key: &'static str, label: &'static str| ConfigField::new(key, label, FieldKind::Flag);
    vec![
        ConfigSection {
            title: "HeaderFeatureAccess",
            fields: vec![
                flag("EnableRemoteAccess", "AllowRemoteAccess").with_help("AllowRemoteAccessHelp"),
                flag("IsAdministrator", "OptionAllowUserToManageServer"),
                flag("EnableCollectionManagement", "AllowCollectionManagement"),
                flag("EnableSubtitleManagement", "AllowSubtitleManagement"),
            ],
        },
        ConfigSection {
            title: "HeaderPlayback",
            fields: vec![
                flag("EnableMediaPlayback", "OptionAllowMediaPlayback"),
                flag(
                    "EnableAudioPlaybackTranscoding",
                    "OptionAllowAudioPlaybackTranscoding",
                ),
                flag(
                    "EnableVideoPlaybackTranscoding",
                    "OptionAllowVideoPlaybackTranscoding",
                ),
                flag("EnablePlaybackRemuxing", "OptionAllowVideoPlaybackRemuxing"),
                flag(
                    "ForceRemoteSourceTranscoding",
                    "OptionForceRemoteSourceTranscoding",
                )
                .with_help("OptionAllowMediaPlaybackTranscodingHelp"),
                ConfigField::new(
                    "RemoteClientBitrateLimit",
                    "LabelRemoteClientBitrateLimit",
                    FieldKind::Megabits,
                )
                .with_help("LabelUserRemoteClientBitrateLimitHelp"),
            ],
        },
    ]
    .into_iter()
    .chain(more_profile_sections())
    .collect()
}

/// The profile's remote control and other switches.
fn more_profile_sections() -> Vec<ConfigSection> {
    let flag =
        |key: &'static str, label: &'static str| ConfigField::new(key, label, FieldKind::Flag);
    vec![
        ConfigSection {
            title: "HeaderRemoteControl",
            fields: vec![
                flag(
                    "EnableRemoteControlOfOtherUsers",
                    "OptionAllowRemoteControlOthers",
                ),
                flag(
                    "EnableSharedDeviceControl",
                    "OptionAllowRemoteSharedDevices",
                )
                .with_help("OptionAllowRemoteSharedDevicesHelp"),
            ],
        },
        ConfigSection {
            title: "Other",
            fields: vec![
                flag("EnableContentDownloading", "OptionAllowContentDownload")
                    .with_help("OptionAllowContentDownloadHelp"),
                flag("IsDisabled", "OptionDisableUser").with_help("OptionDisableUserHelp"),
                flag("IsHidden", "OptionHideUser").with_help("OptionHideUserFromLoginHelp"),
                ConfigField::new(
                    "LoginAttemptsBeforeLockout",
                    "LabelUserLoginAttemptsBeforeLockout",
                    FieldKind::Number,
                )
                .with_help("OptionLoginAttemptsBeforeLockoutHelp"),
                ConfigField::new(
                    "MaxActiveSessions",
                    "LabelUserMaxActiveSessions",
                    FieldKind::Number,
                )
                .with_help("OptionMaxActiveSessionsHelp"),
            ],
        },
    ]
}

/// The profile: the name, then the policy's switches.
fn profile_form(user: &Value, action: &str, text: Translations) -> impl IntoView + use<> {
    let name = title_of(user);
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let fields = config_form::fields_view(profile_sections(), &policy, text);
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="Name" value=name required="" autocomplete="off"/>
            </label>
            {fields}
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

/// The access page's lists: the libraries and the known devices.
async fn access_lists(api: &ApiClient, caller: &Caller) -> Result<Vec<AccessList>, ApiFailure> {
    let (libraries, devices) = futures_util::join!(
        api.get::<Vec<VirtualFolderInfo>>(caller, "/Library/VirtualFolders"),
        api.get::<DeviceInfoDtoQueryResult>(caller, "/Devices"),
    );
    let devices = devices?
        .items
        .into_iter()
        .filter_map(|device| {
            let name = device
                .custom_name
                .clone()
                .or(device.name.clone())
                .unwrap_or_default();
            let app = device.app_name.unwrap_or_default();
            Some(Choice {
                value: device.id?,
                label: format!("{name} ({app})"),
            })
        })
        .collect();
    Ok(vec![
        access_list::libraries(crate::users_page::library_choices(libraries?)),
        access_list::devices(devices),
    ])
}

fn access_form(
    lists: Vec<AccessList>,
    policy: Value,
    action: &str,
    text: Translations,
) -> impl IntoView + use<> {
    let fieldsets = lists
        .into_iter()
        .map(|list| view! { <AccessFieldset list=list policy=policy.clone()/> })
        .collect_view();
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            {fieldsets}
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

/// Parental control: the highest rating (the server's ratings, those of
/// one score grouped as jellyfin-web groups them), unrated items, tags.
async fn parental_sections(
    api: &ApiClient,
    caller: &Caller,
    text: Translations,
) -> Result<Vec<ConfigSection>, ApiFailure> {
    let ratings: Vec<ParentalRating> = api.get(caller, "/Localization/ParentalRatings").await?;
    let choices = rating_choices(ratings);
    let unrated = unrated_choices(text);
    Ok(vec![ConfigSection {
        title: "TabParentalControl",
        fields: vec![
            ConfigField::new(
                "MaxParentalRating",
                "LabelMaxParentalRating",
                FieldKind::Choice(choices),
            )
            .with_help("MaxParentalRatingHelp"),
            ConfigField::new(
                "BlockUnratedItems",
                "HeaderBlockItemsWithNoRating",
                FieldKind::Checkboxes(unrated),
            ),
            ConfigField::new("AllowedTags", "LabelAllowContentWithTags", FieldKind::List)
                .with_help("AllowContentWithTagsHelp"),
            ConfigField::new("BlockedTags", "LabelBlockContentWithTags", FieldKind::List)
                .with_help("BlockContentWithTagsHelp"),
        ],
    }])
}

/// The ratings as choices: none first, then one per score, the names of
/// a score joined (jellyfin-web's grouping).
fn rating_choices(ratings: Vec<ParentalRating>) -> Vec<Choice> {
    let mut choices = vec![Choice {
        value: String::new(),
        label: String::new(),
    }];
    for rating in ratings {
        let Some(score) = rating
            .rating_score
            .as_ref()
            .map(|score| score.score)
            .or(rating.value)
        else {
            continue;
        };
        let value = score.to_string();
        match choices.last_mut() {
            Some(last) if last.value == value => {
                last.label = format!("{}/{}", last.label, rating.name)
            }
            _ => choices.push(Choice {
                value,
                label: rating.name,
            }),
        }
    }
    choices
}

/// The kinds of unrated items that can be blocked.
fn unrated_choices(text: Translations) -> Vec<Choice> {
    [
        ("Book", "Books"),
        ("ChannelContent", "Channels"),
        ("LiveTvChannel", "LiveTV"),
        ("Movie", "Movies"),
        ("Music", "TabMusic"),
        ("Trailer", "Trailers"),
        ("Series", "Shows"),
    ]
    .into_iter()
    .map(|(value, label)| Choice {
        value: value.to_owned(),
        label: text.get(label).to_owned(),
    })
    .collect()
}

/// The password form: the current one when the user is the
/// administrator themselves, the new one twice; and Reset Password.
fn password_form(action: &str, is_self: bool, text: Translations) -> impl IntoView + use<> {
    let current = is_self.then(|| {
        view! {
            <label class="settings-field">
                {text.get("LabelCurrentPassword")}
                <input class="text-field" type="password" name="current" autocomplete="current-password"/>
            </label>
        }
    });
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            {current}
            <label class="settings-field">
                {text.get("LabelNewPassword")}
                <input class="text-field" type="password" name="new" autocomplete="new-password"/>
            </label>
            <label class="settings-field">
                {text.get("LabelNewPasswordConfirm")}
                <input class="text-field" type="password" name="confirm" autocomplete="new-password"/>
            </label>
            <div class="dashboard-actions">
                <button class="button" type="submit">{text.get("SavePassword")}</button>
                <button class="button secondary" type="submit" name="reset" value="true">{text.get("ResetPassword")}</button>
            </div>
        </form>
    }
}

/// `POST /web/dashboard/users/{id}/{tab}`.
pub async fn save(
    State(state): State<WebState>,
    Path((id, tab)): Path<(String, String)>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some(tab) = UserTab::from_path(&tab).filter(|_| user_data_change::is_item_id(&id)) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    let saved = match tab {
        UserTab::Password => save_password(&state.api, &caller, &id, &form).await?,
        UserTab::SignIn => sign_in_tab::save(&state.api, &caller, &id, &form).await?,
        _ => {
            save_policy(&state.api, &caller, &id, tab, &form).await?;
            "settings"
        }
    };
    let back = format!("dashboard/users/{id}/{}?saved={saved}", tab.path());
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}

/// Saves the profile, access or parental page.
async fn save_policy(
    api: &ApiClient,
    caller: &Caller,
    id: &str,
    tab: UserTab,
    form: &PostedForm,
) -> Result<(), ApiFailure> {
    let mut user: Value = api.get(caller, &format!("/Users/{id}")).await?;
    let mut policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    match tab {
        UserTab::Profile => {
            config_form::apply(&profile_sections(), &mut policy, form);
            if let (Some(name), Some(object)) = (form.text("Name"), user.as_object_mut())
                && object.get("Name").and_then(Value::as_str) != Some(name.as_str())
            {
                object.insert("Name".to_owned(), Value::String(name));
                api.post_ignoring_answer(caller, &format!("/Users/{id}"), &user)
                    .await?;
            }
        }
        UserTab::Access => {
            for list in access_lists(api, caller).await? {
                access_list::apply(&list, &mut policy, form);
            }
        }
        UserTab::Parental => {
            let sections = parental_sections(api, caller, caller.translations()).await?;
            config_form::apply(&sections, &mut policy, form);
            if let Some(object) = policy.as_object_mut() {
                object.insert("MaxParentalSubRating".to_owned(), Value::Null);
            }
        }
        UserTab::Password | UserTab::SignIn => {}
    }
    api.post_ignoring_answer(caller, &format!("/Users/{id}/Policy"), &policy)
        .await
}

/// Saves or resets the password; what the page then says.
async fn save_password(
    api: &ApiClient,
    caller: &Caller,
    id: &str,
    form: &PostedForm,
) -> Result<&'static str, ApiFailure> {
    let path = format!("/Users/{id}/Password");
    if form.has("reset") {
        let reset = UpdateUserPassword {
            reset_password: true,
            ..UpdateUserPassword::default()
        };
        api.post_ignoring_answer(caller, &path, &reset).await?;
        return Ok("reset");
    }
    let new = form.value("new").unwrap_or_default();
    if new != form.value("confirm").unwrap_or_default() {
        return Ok("mismatch");
    }
    let change = UpdateUserPassword {
        current_pw: form.value("current").map(str::to_owned),
        new_pw: Some(new.to_owned()),
        ..UpdateUserPassword::default()
    };
    api.post_ignoring_answer(caller, &path, &change).await?;
    Ok("password")
}
