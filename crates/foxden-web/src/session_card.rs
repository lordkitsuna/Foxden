//! `SessionCard`: a device on the dashboard as jellyfin-web's
//! `DeviceCard` shows it (device, app, user, what plays and where it
//! is, the transcode's progress), with its buttons: play/pause and stop
//! for a session that plays and takes remote control, how it plays, and
//! a message to its screen. The buttons are forms answered here, back
//! to the dashboard.

use axum::extract::Form;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::PlayMethod;
use foxden_model::generated::objects::MessageCommand;
use foxden_model::generated::objects::SessionInfoDto;
use foxden_model::generated::objects::TranscodingInfo;
use leptos::prelude::*;
use serde::Deserialize;

use crate::caller::Caller;
use crate::dashboard_page;
use crate::icon::Icon;
use crate::icon::IconName;
use crate::item_name;
use crate::item_name::ParentInfo;
use crate::page_error::PageError;
use crate::track_list;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// How long a message stays on the screen (jellyfin-web's 5 seconds).
const MESSAGE_MILLISECONDS: i64 = 5000;

/// jellyfin-web's `getDisplayPlayMethod`: how a session plays, as the
/// dashboard names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPlayMethod {
    DirectPlay,
    Remux,
    DirectStream,
    Transcode,
}

impl DisplayPlayMethod {
    /// How `session` plays; none when nothing does.
    pub fn of(session: &SessionInfoDto) -> Option<Self> {
        session.now_playing_item.as_ref()?;
        let transcoding = session.transcoding_info.as_ref();
        let video_direct = transcoding.is_some_and(|info| info.is_video_direct);
        let audio_direct = transcoding.is_some_and(|info| info.is_audio_direct);
        let no_video = transcoding.is_some_and(|info| info.video_codec.is_none());
        if (video_direct || no_video) && audio_direct {
            return Some(Self::Remux);
        }
        if video_direct {
            return Some(Self::DirectStream);
        }
        match session.play_state.as_ref()?.play_method? {
            PlayMethod::Transcode => Some(Self::Transcode),
            PlayMethod::DirectStream | PlayMethod::DirectPlay => Some(Self::DirectPlay),
        }
    }

    /// The name shown for it.
    const fn title_key(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlaying",
            Self::Remux => "Remuxing",
            Self::DirectStream => "DirectStreaming",
            Self::Transcode => "Transcoding",
        }
    }

    /// What it means, paragraph by paragraph.
    const fn help_keys(self) -> &'static [&'static str] {
        match self {
            Self::DirectPlay => &["DirectPlayHelp"],
            Self::Remux => &["RemuxHelp1", "RemuxHelp2"],
            Self::DirectStream => &["DirectStreamHelp1", "DirectStreamHelp2"],
            Self::Transcode => &["MediaIsBeingConverted"],
        }
    }
}

/// The two lines naming what plays (jellyfin-web's `getNowPlayingName`):
/// artist or series or album above the item's name, or the item's name
/// above its year.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NowPlayingName {
    top: String,
    bottom: String,
}

fn now_playing_name(session: &SessionInfoDto, text: Translations) -> Option<NowPlayingName> {
    let item = session.now_playing_item.as_ref()?;
    let name = item_name::display_name(item, ParentInfo::Include, text);
    let parent = item
        .artists
        .as_ref()
        .and_then(|artists| artists.first().cloned())
        .or_else(|| item.series_name.clone())
        .or_else(|| item.album.clone());
    Some(match parent {
        Some(parent) => NowPlayingName {
            top: parent,
            bottom: name,
        },
        None => NowPlayingName {
            top: name,
            bottom: item
                .production_year
                .map(|year| year.to_string())
                .unwrap_or_default(),
        },
    })
}

/// What a transcode makes (jellyfin-web's
/// `getSessionNowPlayingStreamInfo`): frame rate, then bit rate,
/// container and codecs.
fn transcode_lines(info: &TranscodingInfo, text: Translations) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(framerate) = info.framerate.filter(|rate| *rate > 0.0) {
        lines.push(format!("{}: {framerate}fps", text.get("Framerate")));
    }
    let mut parts = Vec::new();
    if let Some(bitrate) = info.bitrate.filter(|rate| *rate > 0) {
        parts.push(if bitrate > 1_000_000 {
            format!("{:.1} Mbps", f64::from(bitrate) / 1_000_000.0)
        } else {
            format!("{} Kbps", bitrate / 1000)
        });
    }
    if let Some(container) = &info.container {
        parts.push(container.to_uppercase());
    }
    if let Some(video) = &info.video_codec {
        parts.push(video.to_uppercase());
    }
    if let Some(audio) = info
        .audio_codec
        .as_ref()
        .filter(|audio| Some(*audio) != info.container.as_ref())
    {
        parts.push(audio.to_uppercase());
    }
    if !parts.is_empty() {
        lines.push(parts.join(" "));
    }
    lines
}

/// The paragraphs explaining how `session` plays: what the method
/// means, and for a transcode what it makes and why.
fn play_method_text(
    session: &SessionInfoDto,
    method: DisplayPlayMethod,
    text: Translations,
) -> Vec<String> {
    let mut paragraphs: Vec<String> = method
        .help_keys()
        .iter()
        .map(|key| text.get(key).to_owned())
        .collect();
    if method == DisplayPlayMethod::Transcode
        && let Some(info) = &session.transcoding_info
    {
        paragraphs.extend(transcode_lines(info, text));
        if !info.transcode_reasons.is_empty() {
            let reasons: Vec<String> = info
                .transcode_reasons
                .iter()
                .map(|reason| text.get(reason.as_str()).to_owned())
                .collect();
            paragraphs.push(format!(
                "{} {}",
                text.get("LabelReasonForTranscoding"),
                reasons.join(", ")
            ));
        }
    }
    paragraphs
}

/// The share of the item played and transcoded, in percent.
#[expect(clippy::cast_precision_loss, reason = "ticks are far below 2^52")]
fn progress(session: &SessionInfoDto) -> Option<(f64, f64)> {
    let runtime = session.now_playing_item.as_ref()?.run_time_ticks?;
    let position = session.play_state.as_ref()?.position_ticks?;
    if runtime <= 0 {
        return None;
    }
    let played = (position as f64 / runtime as f64 * 100.0).clamp(0.0, 100.0);
    let transcoded = session
        .transcoding_info
        .as_ref()
        .and_then(|info| info.completion_percentage)
        .unwrap_or(0.0)
        .clamp(0.0, 100.0);
    Some((played, transcoded))
}

/// One device.
#[component]
pub fn SessionCard(session: SessionInfoDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let id = session.id.clone().unwrap_or_default();
    let app = [session.client.clone(), session.application_version.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<String>>()
        .join(" ");
    let playing = now_playing_name(&session, text);
    let can_control = session.server_id.is_some() && session.supports_remote_control;
    let paused = session
        .play_state
        .as_ref()
        .is_some_and(|state| state.is_paused);
    let times = session.now_playing_item.as_ref().map(|item| {
        let position = session
            .play_state
            .as_ref()
            .and_then(|state| state.position_ticks)
            .unwrap_or(0);
        format!(
            "{} / {}",
            track_list::running_time(position),
            track_list::running_time(item.run_time_ticks.unwrap_or(0))
        )
    });
    let bar = progress(&session).map(|(played, transcoded)| {
        view! {
            <span class="session-progress" aria-hidden="true">
                <span class="transcoded" style=format!("width: {transcoded:.1}%")></span>
                <span class="played" style=format!("width: {played:.1}%")></span>
            </span>
        }
    });
    let method = DisplayPlayMethod::of(&session).map(|method| {
        let paragraphs = play_method_text(&session, method, text);
        view! {
            <details class="session-info">
                <summary>{text.get(method.title_key())}</summary>
                {paragraphs.into_iter().map(|paragraph| view! { <p>{paragraph}</p> }).collect_view()}
            </details>
        }
    });
    let playstate = format!("web/dashboard/sessions/{id}/playstate");
    let controls = (can_control && playing.is_some()).then(|| {
        let (icon, label) = if paused {
            (IconName::Play, "Play")
        } else {
            (IconName::Pause, "ButtonPause")
        };
        view! {
            <form method="post" action=playstate.clone()>
                <input type="hidden" name="command" value="PlayPause"/>
                <button type="submit" class="icon-button" title=text.get(label) aria-label=text.get(label)>
                    <Icon name=icon/>
                </button>
            </form>
            <form method="post" action=playstate>
                <input type="hidden" name="command" value="Stop"/>
                <button type="submit" class="icon-button" title=text.get("ButtonStop") aria-label=text.get("ButtonStop")>
                    <Icon name=IconName::Stop/>
                </button>
            </form>
        }
    });
    let message = can_control.then(|| {
        view! {
            <details class="session-message">
                <summary>{text.get("HeaderSendMessage")}</summary>
                <form method="post" action=format!("web/dashboard/sessions/{id}/message")>
                    <label>
                        <span>{text.get("LabelMessageText")}</span>
                        <input name="text" required=true/>
                    </label>
                    <button type="submit" class="button">{text.get("ButtonSend")}</button>
                </form>
            </details>
        }
    });
    view! {
        <li class="session">
            <span class="session-device">
                <strong>{session.device_name.clone().unwrap_or_default()}</strong>
                <span class="muted">{app}</span>
                <span>{session.user_name.clone().unwrap_or_default()}</span>
            </span>
            {playing.map(|name| view! {
                <span class="session-playing">
                    <span>{name.top}</span>
                    <span class="muted">{name.bottom}</span>
                    {times.map(|times| view! { <span class="session-time">{times}</span> })}
                </span>
            })}
            {bar}
            <span class="session-actions">{controls}{method}{message}</span>
        </li>
    }
}

/// Whether `id` can be a session id (hex digits), so that it is put into
/// an API path as it is.
fn is_session_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// A play state button's form.
#[derive(Debug, Deserialize)]
pub struct PlayStateForm {
    command: String,
}

/// `POST /web/dashboard/sessions/{id}/playstate`: pauses, resumes or
/// stops the session.
pub async fn play_state(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Form(form): Form<PlayStateForm>,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !matches!(form.command.as_str(), "PlayPause" | "Stop") || !is_session_id(&session_id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let path = format!("/Sessions/{session_id}/Playing/{}", form.command);
    state.api.post_empty(&caller, &path).await?;
    Ok(Redirect::to(&caller.base().web("dashboard")).into_response())
}

/// The message form.
#[derive(Debug, Deserialize)]
pub struct MessageForm {
    text: String,
}

/// `POST /web/dashboard/sessions/{id}/message`: shows the text on the
/// session's screen for a few seconds.
pub async fn message(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Form(form): Form<MessageForm>,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !is_session_id(&session_id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let text = form.text.trim();
    if !text.is_empty() {
        let body = MessageCommand {
            header: None,
            text: text.to_owned(),
            timeout_ms: Some(MESSAGE_MILLISECONDS),
        };
        let path = format!("/Sessions/{session_id}/Message");
        state
            .api
            .post_ignoring_answer(&caller, &path, &body)
            .await?;
    }
    Ok(Redirect::to(&caller.base().web("dashboard")).into_response())
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::objects::BaseItemDto;
    use foxden_model::generated::objects::PlayerStateInfo;

    use super::*;

    fn playing(method: PlayMethod, transcoding: Option<TranscodingInfo>) -> SessionInfoDto {
        SessionInfoDto {
            now_playing_item: Some(BaseItemDto::default()),
            play_state: Some(PlayerStateInfo {
                play_method: Some(method),
                ..PlayerStateInfo::default()
            }),
            transcoding_info: transcoding,
            ..SessionInfoDto::default()
        }
    }

    #[test]
    fn play_methods_are_named_as_jellyfin_web_names_them() {
        let copied = TranscodingInfo {
            is_video_direct: true,
            is_audio_direct: true,
            video_codec: Some("h264".to_owned()),
            ..TranscodingInfo::default()
        };
        let audio_only = TranscodingInfo {
            is_audio_direct: false,
            ..copied.clone()
        };
        let converted = TranscodingInfo {
            video_codec: Some("h264".to_owned()),
            ..TranscodingInfo::default()
        };
        let cases = [
            (
                playing(PlayMethod::Transcode, Some(copied)),
                DisplayPlayMethod::Remux,
            ),
            (
                playing(PlayMethod::Transcode, Some(audio_only)),
                DisplayPlayMethod::DirectStream,
            ),
            (
                playing(PlayMethod::Transcode, Some(converted)),
                DisplayPlayMethod::Transcode,
            ),
            (
                playing(PlayMethod::DirectStream, None),
                DisplayPlayMethod::DirectPlay,
            ),
            (
                playing(PlayMethod::DirectPlay, None),
                DisplayPlayMethod::DirectPlay,
            ),
        ];
        for (session, method) in cases {
            assert_eq!(DisplayPlayMethod::of(&session), Some(method));
        }
        assert_eq!(
            DisplayPlayMethod::of(&SessionInfoDto::default()),
            None,
            "idle"
        );
    }

    #[test]
    fn a_transcode_says_what_it_makes() {
        let info = TranscodingInfo {
            framerate: Some(23.976),
            bitrate: Some(8_400_000),
            container: Some("ts".to_owned()),
            video_codec: Some("h264".to_owned()),
            audio_codec: Some("aac".to_owned()),
            ..TranscodingInfo::default()
        };
        let lines = transcode_lines(&info, Translations::choose(None, None));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("8.4 Mbps TS H264 AAC")
        );
        let audio = TranscodingInfo {
            bitrate: Some(320_000),
            container: Some("mp3".to_owned()),
            audio_codec: Some("mp3".to_owned()),
            ..TranscodingInfo::default()
        };
        assert_eq!(
            transcode_lines(&audio, Translations::choose(None, None)),
            ["320 Kbps MP3"]
        );
    }

    #[test]
    fn progress_is_the_share_played_and_transcoded() {
        let mut session = playing(
            PlayMethod::Transcode,
            Some(TranscodingInfo {
                completion_percentage: Some(60.0),
                ..TranscodingInfo::default()
            }),
        );
        session.now_playing_item = Some(BaseItemDto {
            run_time_ticks: Some(1_000),
            ..BaseItemDto::default()
        });
        if let Some(state) = session.play_state.as_mut() {
            state.position_ticks = Some(250);
        }
        assert_eq!(progress(&session), Some((25.0, 60.0)));
    }

    /// The card's HTML.
    fn card(session: SessionInfoDto) -> String {
        let owner = Owner::new();
        owner.with(|| {
            provide_context(Translations::choose(None, None));
            view! { <SessionCard session/> }.to_html()
        })
    }

    #[test]
    fn a_controllable_session_gets_its_buttons() {
        let mut session = playing(
            PlayMethod::Transcode,
            Some(TranscodingInfo {
                video_codec: Some("h264".to_owned()),
                ..TranscodingInfo::default()
            }),
        );
        session.id = Some("ab12".to_owned());
        session.server_id = Some("server".to_owned());
        session.supports_remote_control = true;
        session.now_playing_item = Some(BaseItemDto {
            name: Some("Heat".to_owned()),
            run_time_ticks: Some(72_000_000_000),
            production_year: Some(1995),
            ..BaseItemDto::default()
        });
        if let Some(state) = session.play_state.as_mut() {
            state.is_paused = true;
            state.position_ticks = Some(600_000_000);
        }
        let html = card(session.clone());
        for expected in [
            "action=\"web/dashboard/sessions/ab12/playstate\"",
            "value=\"PlayPause\"",
            "#play\"",
            "value=\"Stop\"",
            "<summary>Transcoding</summary>",
            "action=\"web/dashboard/sessions/ab12/message\"",
            "1:00 / 2:00:00",
            "1995",
        ] {
            assert!(html.contains(expected), "{expected}: {html}");
        }
        session.supports_remote_control = false;
        let html = card(session);
        assert!(!html.contains("<form"), "no remote control: {html}");
        assert!(html.contains("<summary>Transcoding</summary>"), "{html}");
    }
}
