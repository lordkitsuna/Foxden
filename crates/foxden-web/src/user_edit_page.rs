//! One user's dashboard pages (`/web/dashboard/users/{id}/...`), as
//! jellyfin-web's, with tabs between them: Profile (the image, the name
//! and the policy's switches, SyncPlay and where media may be deleted;
//! Live TV left out, the sign-in provider set by the Sign-in tab, the
//! one password reset provider not offered), Access (libraries and
//! devices), Parental Control (highest rating, unrated items, allowed
//! and blocked tags, access schedules) and Password. The policy is edited as the server answers it
//! (`config_form`, `access_list`) and sent back whole.

use axum::extract::Multipart;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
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
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::profile_settings_page;
use crate::sign_in_tab;
use crate::sign_in_tab::SignInTab;
use crate::translations::Translations;
use crate::uploaded_image::UploadedImage;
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
        UserTab::Profile => {
            TabContent::Profile(user.clone(), deletion_list(&state.api, &caller).await?)
        }
        UserTab::Access => TabContent::Access(access_lists(&state.api, &caller).await?, policy),
        UserTab::Parental => {
            let groups = rating_groups(&state.api, &caller).await?;
            let shown = shown_parental_policy(&groups, &policy);
            TabContent::Parental(parental_sections(&groups, text), shown, id.clone())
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
    let tabs = user_tabs(&id, tab, text);
    let content = move || {
        // Built here, inside the page's owner: components ask for context.
        let form = content.render(&action, text);
        view! {
            {tabs}
            {message}
            {form}
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        &title,
        DashboardPage::Users,
        content,
    ))
}

/// What a tab shows, loaded before the page is drawn.
enum TabContent {
    Profile(Value, AccessList),
    Access(Vec<AccessList>, Value),
    /// The fields, the policy and the user's id (for the schedules).
    Parental(Vec<ConfigSection>, Value, String),
    Password {
        is_self: bool,
        local: bool,
    },
    SignIn(SignInTab),
}

impl TabContent {
    fn render(self, action: &str, text: Translations) -> AnyView {
        match self {
            Self::Profile(user, deletion) => profile_form(&user, deletion, action, text).into_any(),
            Self::Access(lists, policy) => access_form(lists, policy, action, text).into_any(),
            Self::Parental(sections, policy, id) => view! {
                {config_form::render(sections, &policy, action, text)}
                {schedule_section(&id, &policy, text)}
            }
            .into_any(),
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
        "wrong-current" => "FoxdenWrongCurrentPassword",
        "schedule-error" => "ErrorStartHourGreaterThanEnd",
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
fn profile_sections(text: Translations) -> Vec<ConfigSection> {
    let flag =
        |key: &'static str, label: &'static str| ConfigField::new(key, label, FieldKind::Flag);
    let sync_play = [
        (
            "CreateAndJoinGroups",
            "LabelSyncPlayAccessCreateAndJoinGroups",
        ),
        ("JoinGroups", "LabelSyncPlayAccessJoinGroups"),
        ("None", "LabelSyncPlayAccessNone"),
    ]
    .into_iter()
    .map(|(value, label)| Choice {
        value: value.to_owned(),
        label: text.get(label).to_owned(),
    })
    .collect();
    vec![
        ConfigSection {
            title: "HeaderFeatureAccess",
            fields: vec![
                flag("EnableRemoteAccess", "AllowRemoteAccess").with_help("AllowRemoteAccessHelp"),
                flag("IsAdministrator", "OptionAllowUserToManageServer"),
                flag("EnableCollectionManagement", "AllowCollectionManagement"),
                flag("EnableSubtitleManagement", "AllowSubtitleManagement"),
                ConfigField::new(
                    "SyncPlayAccess",
                    "LabelSyncPlayAccess",
                    FieldKind::Choice(sync_play),
                )
                .with_help("SyncPlayAccessHelp"),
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

/// The profile: the user's image, then a form with the name, the
/// policy's switches and where they may delete media.
fn profile_form(
    user: &Value,
    deletion: AccessList,
    action: &str,
    text: Translations,
) -> impl IntoView + use<> {
    let name = title_of(user);
    let policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let fields = config_form::fields_view(profile_sections(text), &policy, text);
    let id = user.get("Id").and_then(Value::as_str).unwrap_or_default();
    let tag = user.get("PrimaryImageTag").and_then(Value::as_str);
    let image = profile_settings_page::image_section(id, tag, &image_action(id), text);
    view! {
        {image}
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="Name" value=name required="" autocomplete="off"/>
            </label>
            {fields}
            <AccessFieldset list=deletion policy=policy/>
            <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
        </form>
    }
}

/// Where a user's image form posts.
fn image_action(id: &str) -> String {
    format!("web/dashboard/users/{id}/image")
}

/// Where the user may delete media: all libraries, or those ticked.
async fn deletion_list(api: &ApiClient, caller: &Caller) -> Result<AccessList, ApiFailure> {
    let libraries: Vec<VirtualFolderInfo> = api.get(caller, "/Library/VirtualFolders").await?;
    Ok(access_list::deletion(crate::users_page::library_choices(
        libraries,
    )))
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
            <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
        </form>
    }
}

/// The highest rating a user may watch: a score and its sub-score
/// (`MaxParentalRating`, `MaxParentalSubRating`). The server reads no
/// sub-score as 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RatingLimit {
    score: i32,
    sub_score: Option<i32>,
}

impl RatingLimit {
    /// The limit as a choice's value: `17`, or `17:1` with a sub-score.
    fn to_choice_value(self) -> String {
        match self.sub_score {
            Some(sub_score) => format!("{}:{sub_score}", self.score),
            None => self.score.to_string(),
        }
    }

    /// The limit a choice's value names.
    fn from_choice_value(text: &str) -> Option<Self> {
        let (score, sub_score) = match text.split_once(':') {
            Some((score, sub_score)) => (score, Some(sub_score.parse::<i32>().ok()?)),
            None => (text, None),
        };
        Some(Self {
            score: score.parse::<i32>().ok()?,
            sub_score,
        })
    }

    /// The order the server compares limits in.
    fn rank(self) -> (i32, i32) {
        (self.score, self.sub_score.unwrap_or(0))
    }
}

/// The ratings of one score and sub-score, as one choice.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RatingGroup {
    limit: RatingLimit,
    /// The ratings' names, joined with `/`.
    label: String,
}

/// The server's ratings, those of one score and sub-score in a row
/// grouped as jellyfin-web groups them.
async fn rating_groups(api: &ApiClient, caller: &Caller) -> Result<Vec<RatingGroup>, ApiFailure> {
    let ratings: Vec<ParentalRating> = api.get(caller, "/Localization/ParentalRatings").await?;
    Ok(grouped_ratings(ratings))
}

fn grouped_ratings(ratings: Vec<ParentalRating>) -> Vec<RatingGroup> {
    let mut groups: Vec<RatingGroup> = Vec::new();
    for rating in ratings {
        let limit = match (&rating.rating_score, rating.value) {
            (Some(score), _) => RatingLimit {
                score: score.score,
                sub_score: score.sub_score,
            },
            (None, Some(score)) => RatingLimit {
                score,
                sub_score: None,
            },
            (None, None) => continue,
        };
        match groups.last_mut() {
            Some(last) if last.limit == limit => {
                last.label = format!("{}/{}", last.label, rating.name);
            }
            _ => groups.push(RatingGroup {
                limit,
                label: rating.name,
            }),
        }
    }
    groups
}

/// The choice `policy`'s limit shows as: the group with its score and
/// sub-score, else (a limit no rating has) the highest group within it.
fn chosen_limit(groups: &[RatingGroup], policy: &Value) -> Option<RatingLimit> {
    let number = |key: &str| {
        policy
            .get(key)
            .and_then(Value::as_i64)
            .and_then(|number| i32::try_from(number).ok())
    };
    let wanted = RatingLimit {
        score: number("MaxParentalRating")?,
        sub_score: number("MaxParentalSubRating"),
    };
    if groups.iter().any(|group| group.limit == wanted) {
        return Some(wanted);
    }
    let mut within = None;
    for group in groups {
        if group.limit.rank() <= wanted.rank() {
            within = Some(group.limit);
        }
    }
    within
}

/// `policy` as the parental tab's form shows it: the limit as its
/// choice's value.
fn shown_parental_policy(groups: &[RatingGroup], policy: &Value) -> Value {
    let mut shown = policy.clone();
    if let Some(object) = shown.as_object_mut() {
        let chosen = chosen_limit(groups, policy)
            .map_or(Value::Null, |limit| Value::String(limit.to_choice_value()));
        object.insert("MaxParentalRating".to_owned(), chosen);
    }
    shown
}

/// Writes the posted limit into `policy`, its score and sub-score (both
/// null for none); a limit that is not a choice changes neither.
fn apply_rating_limit(groups: &[RatingGroup], policy: &mut Value, form: &PostedForm) {
    let Some(posted) = form.value("MaxParentalRating") else {
        return;
    };
    let limit = if posted.is_empty() {
        None
    } else {
        let Some(known) = RatingLimit::from_choice_value(posted)
            .filter(|limit| groups.iter().any(|group| group.limit == *limit))
        else {
            return;
        };
        Some(known)
    };
    let Some(object) = policy.as_object_mut() else {
        return;
    };
    let score = limit.map_or(Value::Null, |limit| Value::from(limit.score));
    let sub_score = limit
        .and_then(|limit| limit.sub_score)
        .map_or(Value::Null, Value::from);
    object.insert("MaxParentalRating".to_owned(), score);
    object.insert("MaxParentalSubRating".to_owned(), sub_score);
}

/// Parental control: the highest rating (`groups`), unrated items, tags.
fn parental_sections(groups: &[RatingGroup], text: Translations) -> Vec<ConfigSection> {
    let choices = rating_choices(groups);
    let unrated = unrated_choices(text);
    vec![ConfigSection {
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
    }]
}

/// The rating groups as choices, after none.
fn rating_choices(groups: &[RatingGroup]) -> Vec<Choice> {
    let mut choices = vec![Choice {
        value: String::new(),
        label: String::new(),
    }];
    for group in groups {
        choices.push(Choice {
            value: group.limit.to_choice_value(),
            label: group.label.clone(),
        });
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
    body: String,
) -> Result<Response, PageError> {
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
            config_form::apply(&profile_sections(caller.translations()), &mut policy, form);
            access_list::apply(&deletion_list(api, caller).await?, &mut policy, form);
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
            let groups = rating_groups(api, caller).await?;
            let sections = parental_sections(&groups, caller.translations());
            config_form::apply(&sections, &mut policy, form);
            // After the form's fields: the limit's choice names a score
            // and a sub-score, which the form alone cannot write.
            apply_rating_limit(&groups, &mut policy, form);
        }
        UserTab::Password | UserTab::SignIn => {}
    }
    api.post_ignoring_answer(caller, &format!("/Users/{id}/Policy"), &policy)
        .await
}

/// jellyfin-web's access schedule days: values and labels.
const SCHEDULE_DAYS: [(&str, &str); 10] = [
    ("Sunday", "Sunday"),
    ("Monday", "Monday"),
    ("Tuesday", "Tuesday"),
    ("Wednesday", "Wednesday"),
    ("Thursday", "Thursday"),
    ("Friday", "Friday"),
    ("Saturday", "Saturday"),
    ("Everyday", "OptionEveryday"),
    ("Weekday", "OptionWeekdays"),
    ("Weekend", "OptionWeekends"),
];

/// The hours a schedule can start or end at: every half hour of a day.
fn schedule_hours() -> impl Iterator<Item = f64> {
    (0..=48).map(|half_hours| f64::from(half_hours) / 2.0)
}

/// `hours` as a time of day ("08:30"; the day's end is "24:00").
fn hour_label(hours: f64) -> String {
    let minutes = (hours * 60.0).round();
    #[expect(clippy::cast_possible_truncation, reason = "at most 24 hours")]
    let minutes = minutes as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The parental tab's access schedules (jellyfin-web's): each with a
/// form removing it, and a form adding one.
fn schedule_section(id: &str, policy: &Value, text: Translations) -> impl IntoView + use<> {
    let day_label = |day: &str| {
        SCHEDULE_DAYS
            .iter()
            .find(|(value, _)| *value == day)
            .map_or_else(|| day.to_owned(), |(_, label)| text.get(label).to_owned())
    };
    let action = format!("web/dashboard/users/{id}/parental/schedule");
    let schedules = policy
        .get("AccessSchedules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = Vec::new();
    for (index, schedule) in schedules.iter().enumerate() {
        let day = day_label(schedule["DayOfWeek"].as_str().unwrap_or_default());
        let start = hour_label(schedule["StartHour"].as_f64().unwrap_or_default());
        let end = hour_label(schedule["EndHour"].as_f64().unwrap_or_default());
        let remove = format!("{action}/remove");
        rows.push(view! {
            <li class="schedule">
                <span>{format!("{day}: {start} – {end}")}</span>
                <form method="post" action=remove>
                    <input type="hidden" name="index" value=index.to_string()/>
                    <button class="button secondary" type="submit">{text.get("Delete")}</button>
                </form>
            </li>
        });
    }
    let days = SCHEDULE_DAYS
        .iter()
        .map(|(value, label)| view! { <option value=*value>{text.get(label)}</option> })
        .collect_view();
    let hours = |selected: f64| {
        schedule_hours()
            .map(|hour| {
                view! { <option value=hour.to_string() selected=hour == selected>{hour_label(hour)}</option> }
            })
            .collect_view()
    };
    view! {
        <section class="settings-form">
            <h2>{text.get("HeaderAccessSchedule")}</h2>
            <p class="settings-hint">{text.get("HeaderAccessScheduleHelp")}</p>
            <ul class="schedule-list">{rows}</ul>
            <form class="schedule-add" method="post" action=action>
                <label class="settings-field">
                    {text.get("LabelAccessDay")}
                    <select name="day">{days}</select>
                </label>
                <label class="settings-field">
                    {text.get("LabelAccessStart")}
                    <select name="start">{hours(0.0)}</select>
                </label>
                <label class="settings-field">
                    {text.get("LabelAccessEnd")}
                    <select name="end">{hours(24.0)}</select>
                </label>
                <button class="button" type="submit">{text.get("Add")}</button>
            </form>
        </section>
    }
}

/// `POST /web/dashboard/users/{id}/parental/schedule`: adds an access
/// schedule; one ending before it starts is refused, as jellyfin-web
/// refuses it.
pub async fn add_schedule(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    let hour = |name: &str| {
        form.value(name)
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|hour| schedule_hours().any(|known| known == *hour))
    };
    let day = form
        .value("day")
        .filter(|day| SCHEDULE_DAYS.iter().any(|(value, _)| value == day));
    let (Some(day), Some(start), Some(end)) = (day, hour("start"), hour("end")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let saved = if start < end {
        let schedule = serde_json::json!({
            "DayOfWeek": day,
            "StartHour": start,
            "EndHour": end,
            "Id": 0,
            "UserId": id,
        });
        change_schedules(&state.api, &caller, &id, |schedules| {
            schedules.push(schedule)
        })
        .await?;
        "settings"
    } else {
        "schedule-error"
    };
    let back = format!("dashboard/users/{id}/parental?saved={saved}");
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}

/// `POST /web/dashboard/users/{id}/parental/schedule/remove`.
pub async fn remove_schedule(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    if let Some(index) = form
        .value("index")
        .and_then(|text| text.parse::<usize>().ok())
    {
        change_schedules(&state.api, &caller, &id, |schedules| {
            if index < schedules.len() {
                schedules.remove(index);
            }
        })
        .await?;
    }
    let back = format!("dashboard/users/{id}/parental?saved=settings");
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}

/// Changes the user's access schedules and saves the policy.
async fn change_schedules(
    api: &ApiClient,
    caller: &Caller,
    id: &str,
    change: impl FnOnce(&mut Vec<Value>),
) -> Result<(), ApiFailure> {
    let user: Value = api.get(caller, &format!("/Users/{id}")).await?;
    let mut policy = user.get("Policy").cloned().unwrap_or(Value::Null);
    let Some(object) = policy.as_object_mut() else {
        return Ok(());
    };
    let mut schedules = object
        .get("AccessSchedules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    change(&mut schedules);
    object.insert("AccessSchedules".to_owned(), Value::Array(schedules));
    api.post_ignoring_answer(caller, &format!("/Users/{id}/Policy"), &policy)
        .await
}

/// `POST /web/dashboard/users/{id}/image`: the posted file as the
/// user's image.
pub async fn upload_image(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    mut multipart: Multipart,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    if let Some(image) = UploadedImage::read(&mut multipart).await {
        let path = format!("/UserImage?userId={id}");
        let result = state
            .api
            .post_text(&caller, &path, &image.content_type, image.base64)
            .await;
        accept_refused_image(result)?;
    }
    let back = format!("dashboard/users/{id}/profile");
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}

/// `POST /web/dashboard/users/{id}/image/delete`.
pub async fn delete_image(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let result = state
        .api
        .delete(&caller, &format!("/UserImage?userId={id}"))
        .await;
    accept_refused_image(result)?;
    let back = format!("dashboard/users/{id}/profile");
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}

/// A refused image (not an image, say) leaves the page as it was.
fn accept_refused_image(result: Result<(), ApiFailure>) -> Result<(), ApiFailure> {
    match result {
        Ok(()) | Err(ApiFailure::Status(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND)) => Ok(()),
        Err(failure) => Err(failure),
    }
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
    // A wrong current password (an administrator changing their own) is
    // a 403: said on the page, not an error page.
    match api.post_ignoring_answer(caller, &path, &change).await {
        Ok(()) => Ok("password"),
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => Ok("wrong-current"),
        Err(failure) => Err(failure),
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::ParentalRatingScore;

    use super::*;

    fn rating(name: &str, score: i32, sub_score: Option<i32>) -> ParentalRating {
        ParentalRating {
            name: name.to_owned(),
            rating_score: Some(ParentalRatingScore { score, sub_score }),
            value: Some(score),
        }
    }

    /// Part of the United States' ratings, as the server lists them.
    fn us_ratings() -> Vec<RatingGroup> {
        grouped_ratings(vec![
            rating("TV-14", 14, Some(0)),
            rating("TV-14-D", 14, Some(1)),
            rating("TV-14-L", 14, Some(1)),
            rating("R", 17, Some(0)),
            rating("NC-17", 17, Some(1)),
            rating("TV-MA", 17, Some(1)),
        ])
    }

    #[test]
    fn ratings_of_one_score_and_sub_score_share_a_choice() {
        let choices = rating_choices(&us_ratings());
        let shown: Vec<(&str, &str)> = choices
            .iter()
            .map(|choice| (choice.value.as_str(), choice.label.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("", ""),
                ("14:0", "TV-14"),
                ("14:1", "TV-14-D/TV-14-L"),
                ("17:0", "R"),
                ("17:1", "NC-17/TV-MA"),
            ]
        );
        assert_eq!(
            RatingLimit::from_choice_value("17"),
            Some(RatingLimit {
                score: 17,
                sub_score: None
            })
        );
        assert_eq!(RatingLimit::from_choice_value("17:x"), None);
    }

    #[test]
    fn the_shown_limit_is_the_stored_one_or_the_highest_within_it() {
        let groups = us_ratings();
        let shown =
            |policy: Value| shown_parental_policy(&groups, &policy)["MaxParentalRating"].clone();
        let exact = serde_json::json!({ "MaxParentalRating": 17, "MaxParentalSubRating": 1 });
        assert_eq!(shown(exact), "17:1");
        // No sub-score is read as 0 by the server: R, not NC-17.
        let no_sub = serde_json::json!({ "MaxParentalRating": 17, "MaxParentalSubRating": null });
        assert_eq!(shown(no_sub), "17:0");
        let between = serde_json::json!({ "MaxParentalRating": 15 });
        assert_eq!(shown(between), "14:1");
        let none = serde_json::json!({ "MaxParentalRating": null });
        assert_eq!(shown(none), Value::Null);
    }

    #[test]
    fn a_saved_limit_keeps_its_sub_score() {
        let groups = us_ratings();
        let sections = parental_sections(&groups, Translations::choose(None, None));
        let mut policy = serde_json::json!({
            "MaxParentalRating": 14, "MaxParentalSubRating": 0, "BlockedTags": [],
        });
        let form = PostedForm::parse("MaxParentalRating=17%3A1&BlockedTags=gore");
        config_form::apply(&sections, &mut policy, &form);
        apply_rating_limit(&groups, &mut policy, &form);
        assert_eq!(policy["MaxParentalRating"], 17);
        assert_eq!(policy["MaxParentalSubRating"], 1);
        let unknown = PostedForm::parse("MaxParentalRating=99%3A0");
        apply_rating_limit(&groups, &mut policy, &unknown);
        assert_eq!(policy["MaxParentalRating"], 17, "not a choice: kept");
        let cleared = PostedForm::parse("MaxParentalRating=");
        config_form::apply(&sections, &mut policy, &cleared);
        apply_rating_limit(&groups, &mut policy, &cleared);
        assert_eq!(policy["MaxParentalRating"], Value::Null);
        assert_eq!(policy["MaxParentalSubRating"], Value::Null);
    }

    #[test]
    fn a_wrong_current_password_has_its_own_message() {
        assert_eq!(saved_message("wrong-current"), "FoxdenWrongCurrentPassword");
    }
}
