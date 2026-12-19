//! The settings pages' fields kept in the browser (`LocalSettings`): the
//! streaming limits, audio channels, transcoding width and audio
//! normalization on the playback page, subtitle burn-in, our text size
//! and the subtitle appearance on the subtitles page, the display
//! language. Rendered with their
//! defaults; the island shows the stored values and stores changes.

use leptos::prelude::*;

use crate::browser_settings;
use crate::browser_settings::MediaKind;
use crate::browser_settings::QualitySlot;
use crate::browser_settings::SubtitleBurnIn;
use crate::caller;
use crate::caller::Caller;
use crate::local_settings::LocalSettings;
use crate::music_gain;
use crate::music_gain::Normalization;
use crate::profile_limits;
use crate::subtitle_style;
use crate::subtitle_style::StyleChoice;
use crate::subtitles;
use crate::subtitles::SubtitleSize;
use crate::translation_table;
use crate::translations::Translations;

/// The fields of the playback page (jellyfin-web's): the audio channels
/// allowed and audio normalization (kept per user), video quality at
/// home and over the internet with the transcoding width, music quality
/// over the internet.
pub fn playback_fields(user_id: &str, text: Translations) -> impl IntoView + use<> {
    let quality = |media: MediaKind, in_network: bool, label: &'static str| {
        let slot = QualitySlot { media, in_network };
        let options = slot
            .qualities()
            .iter()
            .map(|bitrate| {
                view! { <option value=bitrate.to_string()>{browser_settings::quality_name(*bitrate)}</option> }
            })
            .collect_view();
        view! {
            <label class="settings-field">
                {text.get(label)}
                <select data-quality=slot.name()>
                    <option value="" selected=true>{text.get("Auto")}</option>
                    {options}
                </select>
            </label>
        }
    };
    local_section(
        text,
        view! {
            <h2>{text.get("HeaderAudioSettings")}</h2>
            {audio_fields(user_id, text)}
            <h2>{text.get("HeaderVideoQuality")}</h2>
            {quality(MediaKind::Video, true, "LabelHomeNetworkQuality")}
            {quality(MediaKind::Video, false, "LabelInternetQuality")}
            {width_fields(text)}
            {codec_fields(text)}
            <h2>{text.get("HeaderMusicQuality")}</h2>
            {quality(MediaKind::Audio, false, "LabelInternetQuality")}
        },
    )
}

/// The audio channels allowed ("Auto" by default) and the normalization
/// (track gain by default), under the user's keys.
fn audio_fields(user_id: &str, text: Translations) -> impl IntoView + use<> {
    let channel_name = |channels: u32| match channels {
        1 => text.get("LabelSelectMono").to_owned(),
        2 => text.get("LabelSelectStereo").to_owned(),
        6 => format!("5.1 {}", text.get("LabelSelectAudioChannels")),
        _ => format!("7.1 {}", text.get("LabelSelectAudioChannels")),
    };
    let channels = profile_limits::CHANNEL_CHOICES
        .into_iter()
        .map(|channels| view! { <option value=channels.to_string()>{channel_name(channels)}</option> })
        .collect_view();
    let normalizations = Normalization::ALL
        .into_iter()
        .map(|choice| {
            view! { <option value=choice.as_stored() selected=choice == Normalization::default()>{text.get(choice.label_key())}</option> }
        })
        .collect_view();
    view! {
        <label class="settings-field">
            {text.get("LabelAllowedAudioChannels")}
            <select data-key=format!("{user_id}-{}", profile_limits::AUDIO_CHANNELS_KEY)>
                <option value="-1" selected=true>{text.get("Auto")}</option>
                {channels}
            </select>
        </label>
        <label class="settings-field">
            {text.get("LabelSelectAudioNormalization")}
            <select data-key=format!("{user_id}-{}", music_gain::NORMALIZATION_KEY)>{normalizations}</select>
            <span class="settings-hint">{text.get("SelectAudioNormalizationHelp")}</span>
        </label>
    }
}

/// The widest video transcodes may make, and whether it limits direct
/// play too (kept for the browser, not per user, as jellyfin-web keeps
/// them), and this browser's custom CSS.
fn width_fields(text: Translations) -> impl IntoView + use<> {
    let widths = profile_limits::WIDTH_CHOICES
        .into_iter()
        .map(|(width, name)| view! { <option value=width.to_string()>{name}</option> })
        .collect_view();
    view! {
        <label class="settings-field">
            {text.get("LabelMaxVideoResolution")}
            <select data-key=profile_limits::MAX_WIDTH_KEY>
                <option value="0" selected=true>{text.get("Auto")}</option>
                <option value=profile_limits::SCREEN_WIDTH>{text.get("ScreenResolution")}</option>
                {widths}
            </select>
        </label>
        <label class="settings-toggle">
            <input type="checkbox" data-key=profile_limits::LIMIT_DIRECT_KEY/>
            {text.get("LimitSupportedVideoResolution")}
        </label>
        <p class="settings-hint">{text.get("LimitSupportedVideoResolutionHelp")}</p>
    }
}

/// The codecs the user would rather have transcodes made in ("Auto" by
/// default; kept for the browser, as jellyfin-web keeps them).
fn codec_fields(text: Translations) -> impl IntoView + use<> {
    let select = |key: &'static str,
                  choices: &'static [(&'static str, &'static str)],
                  label: &'static str,
                  help: &'static str| {
        let options = choices
            .iter()
            .map(|(codec, name)| view! { <option value=*codec>{*name}</option> })
            .collect_view();
        view! {
            <label class="settings-field">
                {text.get(label)}
                <select data-key=key>
                    <option value="" selected=true>{text.get("Auto")}</option>
                    {options}
                </select>
                <span class="settings-hint">{text.get(help)}</span>
            </label>
        }
    };
    view! {
        {select(
            profile_limits::VIDEO_CODEC_KEY,
            &profile_limits::VIDEO_CODEC_CHOICES,
            "LabelSelectPreferredTranscodeVideoCodec",
            "SelectPreferredTranscodeVideoCodecHelp",
        )}
        {select(
            profile_limits::AUDIO_CODEC_KEY,
            &profile_limits::AUDIO_CODEC_CHOICES,
            "LabelSelectPreferredTranscodeVideoAudioCodec",
            "SelectPreferredTranscodeVideoAudioCodecHelp",
        )}
    }
}

/// The fields of the subtitles page: burn-in, burning in whenever the
/// server transcodes, the text size.
pub fn subtitle_fields(text: Translations) -> impl IntoView + use<> {
    let burn_in = SubtitleBurnIn::ALL
        .into_iter()
        .map(|choice| {
            view! { <option value=choice.as_stored() selected=choice == SubtitleBurnIn::Auto>{text.get(choice.label_key())}</option> }
        })
        .collect_view();
    let sizes = SubtitleSize::ALL
        .into_iter()
        .map(|size| {
            view! { <option value=size.as_key() selected=size == SubtitleSize::Normal>{text.get(size.label_key())}</option> }
        })
        .collect_view();
    local_section(
        text,
        view! {
            <label class="settings-field">
                {text.get("LabelBurnSubtitles")}
                <select data-key="subtitleburnin">{burn_in}</select>
                <span class="settings-hint">{text.get("BurnSubtitlesHelp")}</span>
            </label>
            <label class="settings-toggle">
                <input type="checkbox" data-key="alwaysBurnInSubtitleWhenTranscoding"/>
                {text.get("AlwaysBurnInSubtitleWhenTranscoding")}
            </label>
            <h2>{text.get("HeaderSubtitleAppearance")}</h2>
            <label class="settings-field">
                {text.get("LabelTextSize")}
                <select data-key=subtitles::SIZE_KEY>{sizes}</select>
            </label>
            {appearance_fields(text)}
        },
    )
}

/// The text subtitles' appearance (`SubtitleStyle`): a select per
/// choice, the line position as a slider.
fn appearance_fields(text: Translations) -> impl IntoView + use<> {
    let select = |label: &'static str, key: &'static str, choices: &'static [StyleChoice]| {
        let options = choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                view! { <option value=choice.value selected=index == 0>{text.get(choice.label)}</option> }
            })
            .collect_view();
        view! {
            <label class="settings-field">
                {text.get(label)}
                <select data-key=key>{options}</select>
            </label>
        }
    };
    view! {
        {select("LabelFont", subtitle_style::FONT_KEY, &subtitle_style::FONTS)}
        {select("LabelTextWeight", subtitle_style::WEIGHT_KEY, &subtitle_style::WEIGHTS)}
        {select("LabelTextColor", subtitle_style::COLOR_KEY, &subtitle_style::COLORS)}
        {select("LabelTextBackgroundColor", subtitle_style::BACKGROUND_KEY, &subtitle_style::BACKGROUNDS)}
        {select("LabelDropShadow", subtitle_style::SHADOW_KEY, &subtitle_style::SHADOWS)}
        <label class="settings-field">
            {text.get("LabelSubtitleVerticalPosition")}
            <input
                type="range"
                min=subtitle_style::POSITIONS.start().to_string()
                max=subtitle_style::POSITIONS.end().to_string()
                step="1"
                value="-3"
                data-key=subtitle_style::POSITION_KEY
            />
            <span class="settings-hint">{text.get("SubtitleVerticalPositionHelp")}</span>
        </label>
    }
}

/// The display page's fields: the language, kept as jellyfin-web keeps
/// it (`{user id}-language`) and in the cookie our pages are rendered
/// by, and the screensaver (`{user id}-screensaver`, its idle time and
/// the backdrops' interval, as jellyfin-web's; the page script reads
/// them).
pub fn display_fields(caller: &Caller, user_id: &str, text: Translations) -> impl IntoView + use<> {
    let options = translation_table::LANGUAGE_CHOICES
        .iter()
        .map(|(value, name)| view! { <option value=*value>{*name}</option> })
        .collect_view();
    let path = caller.base().web("");
    let path = path.trim_end_matches('/').to_owned();
    local_section(
        text,
        view! {
            <label class="settings-field">
                {text.get("LabelDisplayLanguage")}
                <select
                    data-key=format!("{user_id}-language")
                    data-cookie=caller::LANGUAGE_COOKIE
                    data-cookie-path=path
                >
                    <option value="" selected=true>{text.get("Auto")}</option>
                    {options}
                </select>
                <span class="settings-hint">{text.get("LabelDisplayLanguageHelp")}</span>
            </label>
            {screensaver_fields(user_id, text)}
            {custom_css_fields(user_id, text)}
        },
    )
}

/// jellyfin-web's custom CSS for this browser (`{user id}-customCss`)
/// and the switch that leaves out the server's
/// (`{user id}-disableCustomCss`); navigation.js applies both.
fn custom_css_fields(user_id: &str, text: Translations) -> impl IntoView + use<> {
    view! {
        <label class="settings-toggle">
            <input type="checkbox" data-key=format!("{user_id}-disableCustomCss")/>
            {text.get("DisableCustomCss")}
        </label>
        <span class="settings-hint">{text.get("LabelDisableCustomCss")}</span>
        <label class="settings-field">
            {text.get("LabelCustomCss")}
            <textarea class="text-field code-field" rows="6" spellcheck="false" data-key=format!("{user_id}-customCss")></textarea>
            <span class="settings-hint">{text.get("LabelLocalCustomCss")}</span>
        </label>
    }
}

/// jellyfin-web's screensaver choice (none by default), idle time (180
/// seconds) and backdrop interval (5 seconds).
fn screensaver_fields(user_id: &str, text: Translations) -> impl IntoView + use<> {
    let savers = [
        ("none", "None"),
        ("backdropscreensaver", "BackdropScreensaver"),
        ("logoscreensaver", "LogoScreensaver"),
    ]
    .into_iter()
    .map(|(value, label)| view! { <option value=value>{text.get(label)}</option> })
    .collect_view();
    view! {
        <label class="settings-field">
            {text.get("LabelScreensaver")}
            <select data-key=format!("{user_id}-screensaver")>{savers}</select>
        </label>
        <label class="settings-field">
            {text.get("LabelScreensaverTime")}
            <input type="number" min="5" max="86400" step="1" value="180" data-key=format!("{user_id}-screensaverTime")/>
            <span class="settings-hint">{text.get("LabelScreensaverTimeHelp")}</span>
        </label>
        <label class="settings-field">
            {text.get("LabelBackdropScreensaverInterval")}
            <input type="number" min="1" max="3600" step="1" value="5" data-key=format!("{user_id}-backdropScreensaverInterval")/>
            <span class="settings-hint">{text.get("LabelBackdropScreensaverIntervalHelp")}</span>
        </label>
    }
}

/// The fields' container, with the note that they stay in this browser
/// and the island.
pub fn local_section(text: Translations, fields: impl IntoView) -> impl IntoView {
    view! {
        <section class="settings-form local-settings" id="local-settings">
            <p class="settings-hint">{text.get("FoxdenKeptInThisBrowser")}</p>
            {fields}
            <LocalSettings/>
        </section>
    }
}
