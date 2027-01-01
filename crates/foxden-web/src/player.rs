//! `Player`: the player island's state and actions (ADR 0034): starting
//! (resume or from the beginning), asking `PlaybackInfo` and playing the
//! file or HLS (natively or through `hls_loader`), changing the audio or
//! subtitle stream (asked again at the same position, as jellyfin-web's
//! `changeStream`), and the OSD's controls: play/pause, seeking, volume,
//! speed, fullscreen, the theatre view and the controls hiding after 3 s.
//! Compiled on the server too (islands are), where nothing runs.

use std::rc::Rc;
use std::time::Duration;

use leptos::html::Div;
use leptos::html::Video;
use leptos::prelude::*;
use web_sys::HtmlElement;
use web_sys::HtmlMediaElement;
use web_sys::KeyboardEvent;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

use crate::app_fullscreen;
use crate::app_fullscreen::APP_FULLSCREEN;
use crate::audio_only_switch;
use crate::audio_only_switch::AudioOnlySwitch;
use crate::base_url;
use crate::browser_api::BrowserApi;
use crate::browser_settings;
use crate::browser_settings::BrowserSettings;
use crate::browser_settings::MediaKind;
use crate::browser_time;
use crate::device_profile::DeviceProfile;
use crate::equalizer_chain;
use crate::equalizer_chain::EqualizerChain;
use crate::fallback_fonts::FallbackFonts;
use crate::gap_verdict::GapQuestion;
use crate::gap_verdict::GapVerdict;
use crate::group_follow;
use crate::group_follow::FollowOutcome;
use crate::group_follow::GroupFollow;
use crate::hls_loader;
use crate::hls_loader::LoaderError;
use crate::media_play;
use crate::media_session;
use crate::media_session::MediaAction;
use crate::media_support::MediaSupport;
use crate::music_queue::QueueEntry;
use crate::native_group_media::NativeGroupMedia;
use crate::native_player::NativeEvent;
use crate::native_player::NativeMedia;
use crate::native_player::NativePlayer;
use crate::playback_info::PlayMethod;
use crate::playback_info::PlaybackInfoAnswer;
use crate::playback_info::PlaybackInfoRequest;
use crate::playback_info::PlaybackPlan;
use crate::playback_info::RequestProfile;
use crate::playback_info::StreamAnswer;
use crate::playback_info::StreamCaller;
use crate::playback_report::PlaybackEvent;
use crate::playback_session::PlaybackSession;
use crate::player_keys;
use crate::player_keys::KeyAction;
use crate::player_stats::StatsLabels;
use crate::remote_command;
use crate::remote_command::RemoteCommand;
use crate::segment_skipper::SegmentSkipper;
use crate::sleep_timer::AtEnd;
use crate::sleep_timer::SleepTimer;
use crate::subtitles::OFFSET_STEP;
use crate::subtitles::ShowOutcome;
use crate::subtitles::Subtitles;
use crate::sync_play_follower::PlayerStep;
use crate::sync_play_link;
use crate::sync_play_link::GroupRequest;
use crate::sync_play_link::PlayerHandle;
use crate::ticks;
use crate::trickplay::TrickplaySheet;
use crate::up_next::UpNext;

/// How long the controls stay after the last movement.
const CONTROLS_LINGER: Duration = Duration::from_secs(3);

/// How long the end of an episode waits for Denkeeper's word on the gap
/// before the next one, when it has not answered yet: then the numbers
/// decide (the next episode does not start by itself).
const GAP_WAIT_MILLISECONDS: i32 = 2000;

/// Between two looks at whether Denkeeper answered, while waiting.
const GAP_POLL_MILLISECONDS: i32 = 100;

/// What the player needs from the page.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackTarget {
    pub item_id: String,
    /// The media source played: the item's own, or one of its other
    /// versions' (ADR 0080), chosen on the item's page.
    pub media_source_id: String,
    pub title: String,
    /// The API as the page's user, for `PlaybackInfo` and the reports.
    pub api: BrowserApi,
    /// Where to resume, in ticks.
    pub start_ticks: i64,
    /// The item's length in seconds, until the media says.
    pub run_time_seconds: f64,
    pub chapters: Vec<ChapterMark>,
    /// The trickplay thumbnails' resolutions (of the media source
    /// played).
    pub trickplay: Vec<TrickplaySheet>,
    /// The browser's device id and token, for the stream addresses.
    pub device_id: String,
    pub api_key: String,
    /// The backdrop shown before playback.
    pub poster: Option<String>,
    /// The icon sprite's address (it is content-hashed).
    pub icons: String,
    /// The user's id, for the skip choices kept in the browser.
    pub user_id: String,
    /// The item's media segments, in time order.
    pub segments: Vec<SkipSegment>,
    /// The episode after this one, for "Up next".
    pub next: Option<NextEpisode>,
    pub preferences: PlayerPreferences,
    /// Whether playback is reported (`Sessions/Playing`); not for guests
    /// (P21.5), whom the server refuses.
    pub reports: bool,
    pub labels: PlayerLabels,
}

/// The user's player settings (P15.12c, as jellyfin-web keeps them).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlayerPreferences {
    /// What the rewind and fast-forward keys and buttons skip.
    pub skip_back_seconds: f64,
    pub skip_forward_seconds: f64,
    /// Whether the "Up next" card shows.
    pub up_next_card: bool,
    /// Whether the next episode plays when one ends.
    pub autoplay_next: bool,
}

/// A media segment the player can skip.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkipSegment {
    /// The segment type as the API names it (`Intro`, `Outro`, ...).
    pub kind: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// "Skip Intro", in the page's language.
    pub label: String,
}

/// The episode "Up next" offers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NextEpisode {
    /// Its page, relative to `<base href>`.
    pub href: String,
    pub title: String,
    pub image: Option<String>,
    /// What seems to be missing before it by the numbers (P23.8o): the
    /// card says so and it does not play by itself, unless Denkeeper
    /// says otherwise (`gap`).
    pub missing: Option<String>,
    /// What the player asks Denkeeper about that gap (ADR 0081), at
    /// playback start: the page does not wait for it.
    pub gap: Option<GapQuestion>,
    /// The words of the search for missing episodes, offered to
    /// administrators when Denkeeper says episodes in the gap are
    /// missing (ADR 0081).
    pub search: Option<EpisodeSearch>,
}

/// The words of a search Denkeeper can run for missing episodes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EpisodeSearch {
    /// "Search for it".
    pub start: String,
    pub searching: String,
    pub found: String,
    pub nothing_found: String,
    pub finished: String,
    pub failed: String,
}

/// What is known of the gap before the next episode (ADR 0081).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GapState {
    /// Not asked: no gap, or playback has not started.
    NotAsked,
    /// Denkeeper is being asked; the numbers' warning shows meanwhile.
    Asking,
    /// The verdict: `None` when nothing in the gap stops autoplay.
    Known(Option<GapVerdict>),
}

/// A chapter on the seek bar.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChapterMark {
    pub start_seconds: f64,
    pub name: String,
}

/// A buffered stretch of the media, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BufferedRange {
    pub start: f64,
    pub end: f64,
}

/// The player's words, in the page's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlayerLabels {
    pub play: String,
    pub pause: String,
    pub rewind: String,
    pub fast_forward: String,
    pub mute: String,
    pub unmute: String,
    pub fullscreen: String,
    pub exit_fullscreen: String,
    pub picture_in_picture: String,
    /// "Audio only" (P37.2).
    pub audio_only: String,
    /// The card after the page left the screen (P37.3): "Playing audio
    /// only", "Back to video", "Keep listening".
    pub audio_only_playing: String,
    pub back_to_video: String,
    pub keep_listening: String,
    pub audio: String,
    pub subtitles: String,
    pub off: String,
    pub speed: String,
    /// "Quality", its menu.
    pub quality: String,
    pub auto: String,
    pub back: String,
    pub text_size: String,
    /// The subtitle sizes, smallest first (`SubtitleSize::ALL`).
    pub sizes: Vec<String>,
    pub subtitle_offset: String,
    /// "Next Episode Playing in {0}".
    pub next_in: String,
    /// "Next Episode", over the card that asks.
    pub next_episode: String,
    /// "{0} Seconds".
    pub seconds: String,
    pub start_now: String,
    /// "Sleep timer", "After this episode", "After {0} episodes".
    pub sleep_timer: String,
    pub sleep_after_this: String,
    pub sleep_after: String,
    pub hide: String,
    /// No delivery the browser can play.
    pub no_stream: String,
    /// The server could not be asked.
    pub failed: String,
    pub stats: StatsLabels,
}

/// Where the player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Loading,
    Ready,
    NoStream,
    Failed,
}

/// Where playback starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAt {
    /// The resume position, if any.
    Resume,
    Beginning,
    /// A position another client asked for (P23.7a), in ticks.
    Ticks(i64),
}

/// A track menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Audio,
    Subtitles,
    Speed,
    /// The streaming limit ("Auto" or a bitrate).
    Quality,
    /// The sleep timer (ADR 0038).
    Sleep,
}

/// The streams to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamChoice {
    pub audio: Option<i32>,
    /// `-1` for none.
    pub subtitle: Option<i32>,
}

/// The player's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct Player {
    pub video: NodeRef<Video>,
    pub frame: NodeRef<Div>,
    pub state: RwSignal<PlayerState>,
    pub plan: RwSignal<Option<PlaybackPlan>>,
    pub target: StoredValue<PlaybackTarget>,
    pub session: PlaybackSession,
    /// What the OSD shows, synced from the media element's events.
    pub position: RwSignal<f64>,
    pub duration: RwSignal<f64>,
    pub paused: RwSignal<bool>,
    pub muted: RwSignal<bool>,
    pub volume: RwSignal<f64>,
    pub speed: RwSignal<f64>,
    /// The streaming limit the stream was asked with (`None`: "Auto").
    pub limit: RwSignal<Option<u32>>,
    /// "Playback Info" shows over the video (`PlayerStats`).
    pub stats: RwSignal<bool>,
    pub buffered: RwSignal<Vec<BufferedRange>>,
    pub controls: RwSignal<bool>,
    pub menu: RwSignal<Option<Menu>>,
    pub subtitles: Subtitles,
    pub skipper: SegmentSkipper,
    pub up_next: UpNext,
    /// What Denkeeper says of the gap before the next episode.
    pub gap: RwSignal<GapState>,
    pub sleep: SleepTimer,
    /// A desktop app's mpv, once connected (ADR 0034 notes, P15.9f).
    native: StoredValue<Option<NativePlayer>, LocalStorage>,
    /// Bumped for every new stream: an older MSE loader stops.
    generation: StoredValue<u32>,
    /// Its page went (`leave`).
    left: StoredValue<bool>,
    /// Where the next media to load should start.
    resume_at: StoredValue<f64>,
    /// The player in a SyncPlay group (P21.3c).
    pub group: GroupFollow,
    /// Our ASS renderer failed: ASS is burned in from then on.
    ass_failed: StoredValue<bool>,
    /// The browser could not play a direct play or stream: transcoded
    /// from then on.
    direct_failed: StoredValue<bool>,
    hide_timer: StoredValue<Option<TimeoutHandle>>,
    /// This device's equalizer profile (P23.8p), and whether the video's
    /// sound goes through it (an element is routed once, for good).
    equalizer: EqualizerChain,
    audio_routed: StoredValue<bool>,
    /// The sound alone is played (P37.2): the item's audio HLS, the
    /// poster in place of the picture.
    pub audio_only: RwSignal<bool>,
    /// The subtitle shown before the sound alone, shown again with the
    /// picture (`None` until the button's first press: the server's
    /// default).
    video_subtitle: StoredValue<Option<Option<i32>>>,
    /// The sound alone while the page is off the screen (P37.3).
    pub away: AudioOnlySwitch,
}

impl Player {
    pub fn new(target: PlaybackTarget) -> Self {
        let video = NodeRef::new();
        let plan = RwSignal::new(None);
        let position = RwSignal::new(0.0);
        Self {
            video,
            frame: NodeRef::new(),
            state: RwSignal::new(PlayerState::Idle),
            plan,
            duration: RwSignal::new(target.run_time_seconds),
            target: StoredValue::new(target),
            session: PlaybackSession::new(video, position, plan),
            position,
            paused: RwSignal::new(true),
            muted: RwSignal::new(false),
            volume: RwSignal::new(1.0),
            speed: RwSignal::new(1.0),
            limit: RwSignal::new(None),
            stats: RwSignal::new(false),
            buffered: RwSignal::new(Vec::new()),
            controls: RwSignal::new(true),
            menu: RwSignal::new(None),
            subtitles: Subtitles::new(),
            skipper: SegmentSkipper::new(),
            up_next: UpNext::new(),
            gap: RwSignal::new(GapState::NotAsked),
            sleep: SleepTimer::new(),
            native: StoredValue::new_local(None),
            generation: StoredValue::new(0),
            left: StoredValue::new(false),
            resume_at: StoredValue::new(0.0),
            group: GroupFollow::new(),
            ass_failed: StoredValue::new(false),
            direct_failed: StoredValue::new(false),
            hide_timer: StoredValue::new(None),
            equalizer: EqualizerChain::new(),
            audio_routed: StoredValue::new(false),
            audio_only: RwSignal::new(false),
            video_subtitle: StoredValue::new(None),
            away: AudioOnlySwitch::new(),
        }
    }

    /// Starts playback (only from the idle state) in the theatre view.
    pub fn start(self, at: StartAt) {
        if self.state.get_untracked() != PlayerState::Idle {
            return;
        }
        let ticks = match at {
            StartAt::Resume => self.target.with_value(|target| target.start_ticks),
            StartAt::Beginning => 0,
            StartAt::Ticks(ticks) => ticks.max(0),
        };
        self.resume_at.set_value(ticks::to_seconds(ticks));
        self.state.set(PlayerState::Loading);
        self.set_theatre(true);
        self.load(StreamChoice {
            audio: None,
            subtitle: None,
        });
        self.ask_gap();
    }

    /// Asks Denkeeper, once and in the background, about the gap the
    /// numbers show before the next episode (ADR 0081).
    fn ask_gap(self) {
        if self.gap.get_untracked() != GapState::NotAsked {
            return;
        }
        let Some(question) = self
            .target
            .with_value(|target| target.next.as_ref().and_then(|next| next.gap.clone()))
        else {
            return;
        };
        self.gap.set(GapState::Asking);
        let api = self.target.with_value(|target| target.api.clone());
        leptos::task::spawn_local(async move {
            let verdict = GapVerdict::ask(&api, &question).await;
            if !self.left.get_value() {
                self.gap.set(GapState::Known(verdict));
            }
        });
    }

    /// The warning before the next episode as known now (tracked):
    /// Denkeeper's once it answered, else the numbers'.
    pub fn gap_warning(self) -> Option<String> {
        self.gap.with(|gap| self.warning_for(gap))
    }

    /// Denkeeper's ids of the missing episodes the viewer may search for
    /// (tracked); empty until it answered.
    pub fn gap_search_ids(self) -> Vec<i64> {
        self.gap.with(|gap| match gap {
            GapState::Known(Some(verdict)) => verdict.search_ids.clone(),
            GapState::NotAsked | GapState::Asking | GapState::Known(None) => Vec::new(),
        })
    }

    fn warning_for(self, gap: &GapState) -> Option<String> {
        let numbers = self
            .target
            .with_value(|target| target.next.as_ref().and_then(|next| next.missing.clone()))?;
        match gap {
            GapState::Known(verdict) => verdict.as_ref().map(|verdict| verdict.warning.clone()),
            GapState::NotAsked | GapState::Asking => Some(numbers),
        }
    }

    /// Whether the next episode may start by itself at the end: nothing
    /// seems to be missing before it.
    fn next_plays_by_itself(self) -> bool {
        self.gap
            .with_untracked(|gap| self.warning_for(gap))
            .is_none()
    }

    /// Whether the player has let go of its page (`leave`).
    pub fn has_left(self) -> bool {
        self.left.get_value()
    }

    /// Plays another audio or subtitle stream from where playback is. A
    /// subtitle delivered apart is swapped in place; anything else asks
    /// `PlaybackInfo` again at the same position.
    pub fn change_streams(self, choice: StreamChoice) {
        self.menu.set(None);
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        let wanted = StreamChoice {
            audio: choice.audio.or(plan.audio_stream_index),
            subtitle: choice
                .subtitle
                .or(plan.subtitle_stream_index)
                .filter(|index| *index >= 0),
        };
        if wanted.audio == plan.audio_stream_index && wanted.subtitle == plan.subtitle_stream_index
        {
            return;
        }
        if wanted.audio == plan.audio_stream_index && swaps_in_place(&plan, wanted.subtitle) {
            let stream = plan
                .streams
                .iter()
                .find(|stream| Some(stream.index) == wanted.subtitle)
                .cloned();
            self.plan.update(|plan| {
                if let Some(plan) = plan {
                    plan.subtitle_stream_index = wanted.subtitle;
                }
            });
            if let Some(element) = self.video.get_untracked() {
                let element: HtmlMediaElement = element.into();
                leptos::task::spawn_local(async move {
                    let fallback = self.fallback_fonts();
                    let shown = self
                        .subtitles
                        .show(&element, stream.as_ref(), &plan.fonts, &fallback)
                        .await;
                    if shown == ShowOutcome::RendererFailed {
                        self.resume_at.set_value(self.position.get_untracked());
                        self.target.with_value(|target| self.session.stop(target));
                        self.burn_in_ass(wanted);
                    }
                });
            }
            return;
        }
        self.resume_at.set_value(self.position.get_untracked());
        self.target.with_value(|target| self.session.stop(target));
        self.load(StreamChoice {
            audio: wanted.audio,
            subtitle: Some(wanted.subtitle.unwrap_or(-1)),
        });
    }

    /// Saves `limit` as the streaming limit (`None`: "Auto") and asks for
    /// the stream again from where playback is: a limit below the
    /// source's bitrate makes the server transcode.
    pub fn choose_quality(self, limit: Option<u32>) {
        self.menu.set(None);
        if limit == self.limit.get_untracked() {
            return;
        }
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        let api = self.target.with_value(|target| target.api.clone());
        leptos::task::spawn_local(async move {
            if !browser_settings::choose_limit(&api, MediaKind::Video, limit).await {
                return;
            }
            self.resume_at.set_value(self.position.get_untracked());
            self.target.with_value(|target| self.session.stop(target));
            self.load(StreamChoice {
                audio: plan.audio_stream_index,
                subtitle: Some(plan.subtitle_stream_index.unwrap_or(-1)),
            });
        });
    }

    /// Plays the sound alone (`on`) or the video again, from where
    /// playback is, as the same playback asked for again (P37.2). Not
    /// with a desktop app's mpv, which plays the file itself.
    pub fn set_audio_only(self, on: bool) {
        self.menu.set(None);
        self.away.settle();
        self.switch_audio_only(on);
    }

    /// `set_audio_only` without settling why.
    fn switch_audio_only(self, on: bool) {
        if on == self.audio_only.get_untracked() || NativePlayer::is_present() {
            return;
        }
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        let subtitle = if on {
            self.video_subtitle
                .set_value(Some(plan.subtitle_stream_index));
            Some(-1)
        } else {
            self.video_subtitle
                .get_value()
                .map(|shown| shown.unwrap_or(-1))
        };
        self.audio_only.set(on);
        self.resume_at.set_value(self.position.get_untracked());
        self.target.with_value(|target| self.session.stop(target));
        self.load(StreamChoice {
            audio: plan.audio_stream_index,
            subtitle,
        });
    }

    /// The page left the screen (`visibilitychange`, P37.3): a video
    /// playing goes on as its sound alone, which phones let play in the
    /// background. Not paused, in a SyncPlay group, in a picture-in-
    /// picture window or with a desktop app's mpv.
    pub fn page_hidden(self) {
        let playing = self.state.get_untracked() == PlayerState::Ready
            && !self.paused.get_untracked()
            && !self.audio_only.get_untracked();
        if !playing || self.group.is_active() || in_picture_in_picture() {
            return;
        }
        if NativePlayer::is_present() {
            return;
        }
        self.away.went_away();
        self.switch_audio_only(true);
    }

    /// The page is on the screen again: the card offers the video, when
    /// leaving started the sound alone.
    pub fn page_shown(self) {
        if self.audio_only.get_untracked() {
            self.away.came_back();
        }
    }

    /// Asks `PlaybackInfo` for `choice` and plays the answer.
    fn load(self, choice: StreamChoice) {
        let target = self.target.get_value();
        let start = self.resume_at.get_value();
        let transcode_only = self.direct_failed.get_value();
        leptos::task::spawn_local(async move {
            let mut support = MediaSupport::detect();
            if self.ass_failed.get_value() {
                support.ass_subtitles = false;
            }
            let native = NativePlayer::is_present()
                .then(NativePlayer::device_profile)
                .flatten();
            let is_native = native.is_some();
            let profile = match native {
                Some(profile) => RequestProfile::Native(profile),
                None => RequestProfile::Browser(DeviceProfile::for_browser(
                    &support,
                    browser_settings::profile_limits(),
                )),
            };
            let limit = browser_settings::chosen_limit(&target.api, MediaKind::Video).await;
            self.limit.set(limit);
            let asked = Asked {
                choice,
                start,
                limit,
                transcode_only,
            };
            let answer = ask_server(&target, profile, asked).await;
            let answer = match answer {
                Ok(Some(plan)) if !is_native && self.audio_only.get_untracked() => {
                    let caller = StreamCaller {
                        media_path: "Videos",
                        item_id: &target.item_id,
                        device_id: &target.device_id,
                        api_key: &target.api_key,
                    };
                    Ok(Some(plan.sound_alone(caller, uses_loader(&support))))
                }
                answer => answer,
            };
            let next = match answer {
                Ok(Some(plan))
                    if !is_native && plan.is_hls && uses_loader(&support) && !support.mse_fmp4 =>
                {
                    PlayerState::NoStream
                }
                Ok(Some(plan)) if is_native => {
                    let state = self.play_native(&plan, start).await;
                    self.plan.set(Some(plan));
                    state
                }
                Ok(Some(plan)) => {
                    // Known before the element can fail on it.
                    self.plan.set(Some(plan.clone()));
                    self.play_plan(&plan, &support).await;
                    PlayerState::Ready
                }
                Ok(None) => PlayerState::NoStream,
                Err(()) => PlayerState::Failed,
            };
            self.state.set(next);
        });
    }

    /// Points the media element at `plan` (or hands it to our loader) and
    /// plays once its subtitles, if delivered apart, have loaded: the
    /// first frame waits for them (ADR 0021).
    async fn play_plan(self, plan: &PlaybackPlan, support: &MediaSupport) {
        let Some(element) = self.video.get_untracked() else {
            return;
        };
        let element: HtmlMediaElement = element.into();
        let generation = self.generation.get_value().wrapping_add(1);
        self.generation.set_value(generation);
        self.skipper.reset();
        if self.group.is_active() {
            // Loaded ahead, played when the group starts.
            element.set_preload("auto");
        }
        if plan.is_hls && uses_loader(support) {
            let url = plan.url.clone();
            let media = element.clone();
            let current = move || self.generation.try_get_value() == Some(generation);
            leptos::task::spawn_local(async move {
                match hls_loader::play(media, url, current).await {
                    Ok(()) | Err(LoaderError::Stopped) => {}
                    Err(error) => {
                        leptos::logging::warn!("HLS loader stopped: {error:?}");
                        if current() {
                            self.fail();
                        }
                    }
                }
            });
        } else {
            element.set_src(&plan.url);
        }
        let fallback = self.fallback_fonts();
        let shown = self
            .subtitles
            .show(&element, plan.external_subtitle(), &plan.fonts, &fallback)
            .await;
        if self.generation.try_get_value() != Some(generation) {
            return;
        }
        if shown == ShowOutcome::RendererFailed {
            drop(element.remove_attribute("src"));
            self.burn_in_ass(StreamChoice {
                audio: plan.audio_stream_index,
                subtitle: plan.subtitle_stream_index,
            });
            return;
        }
        if !self.group.is_active() {
            media_play::play(&element);
        }
    }

    /// The media element could not play its source (`MediaError` 2 to 4:
    /// the network, a file the browser cannot decode, a type it turned
    /// down after all). A direct play or stream is asked for again as a
    /// transcode, from where it stopped (jellyfin-web's retry); a failed
    /// transcode shows the error instead of a frozen picture.
    pub fn media_failed(self, code: u16) {
        const MEDIA_ERR_ABORTED: u16 = 1;
        if code == MEDIA_ERR_ABORTED {
            return;
        }
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        if plan.play_method == PlayMethod::Transcode || self.direct_failed.get_value() {
            self.fail();
            return;
        }
        leptos::logging::warn!(
            "the browser could not play the direct stream ({code}): transcoding"
        );
        self.direct_failed.set_value(true);
        self.resume_at.set_value(self.position.get_untracked());
        self.target.with_value(|target| self.session.stop(target));
        self.load(StreamChoice {
            audio: plan.audio_stream_index,
            subtitle: Some(plan.subtitle_stream_index.unwrap_or(-1)),
        });
    }

    /// Where the ASS renderer asks for the server's fallback fonts: the
    /// API as the page's user.
    fn fallback_fonts(self) -> FallbackFonts {
        self.target
            .with_value(|target| FallbackFonts::new(target.api.clone(), target.api_key.clone()))
    }

    /// Asks again for `choice` with ASS burned in by the server, after
    /// our renderer failed (jellyfin-web's retry without its renderer).
    fn burn_in_ass(self, choice: StreamChoice) {
        self.ass_failed.set_value(true);
        self.load(StreamChoice {
            audio: choice.audio,
            subtitle: Some(choice.subtitle.unwrap_or(-1)),
        });
    }

    /// The media is ready: start where asked (once per load).
    pub fn loaded(self) {
        let Some(element) = self.video.get_untracked() else {
            return;
        };
        let start = self.resume_at.get_value();
        if start > 0.0 && element.current_time() < 0.5 {
            element.set_current_time(start);
        }
        let track = self
            .plan
            .with_untracked(|plan| plan.as_ref().and_then(PlaybackPlan::audio_track_position));
        if let Some(position) = track {
            select_audio_track(&element, position);
        }
        self.resume_at.set_value(0.0);
        self.sync();
        media_session::set_metadata(&self.media_entry());
    }

    /// What the system's media controls show: the title and the poster.
    fn media_entry(self) -> QueueEntry {
        self.target.with_value(|target| QueueEntry {
            id: target.item_id.clone(),
            name: target.title.clone(),
            artists: String::new(),
            album: String::new(),
            image: target.poster.clone(),
            seconds: target.run_time_seconds,
            has_lyrics: None,
            gain: None,
            album_id: None,
        })
    }

    /// An action of the system's media controls (the lock screen, the
    /// Android app's notification, a headset's keys).
    pub fn media_action(self, action: MediaAction) {
        let paused = self.paused.get_untracked();
        match action {
            MediaAction::Play if paused => self.toggle_play(),
            MediaAction::Pause | MediaAction::Stop if !paused => self.toggle_play(),
            MediaAction::PlayPause => self.toggle_play(),
            MediaAction::Previous => self.seek_to(0.0),
            MediaAction::Next if self.target.with_value(|target| target.next.is_some()) => {
                self.play_next();
            }
            MediaAction::SeekTo(seconds) => self.seek_to(seconds),
            MediaAction::SeekBy(seconds) => self.seek_by(seconds),
            MediaAction::Play | MediaAction::Pause | MediaAction::Stop | MediaAction::Next => {}
        }
    }

    /// Copies the media element's state into the OSD's signals.
    pub fn sync(self) {
        if self.native.with_value(Option::is_some) {
            return;
        }
        let Some(element) = self.video.get_untracked() else {
            return;
        };
        self.position.set(element.current_time());
        let duration = element.duration();
        if duration.is_finite() && duration > 0.0 {
            self.duration.set(duration);
        }
        self.paused.set(element.paused());
        self.muted.set(element.muted());
        self.volume.set(element.volume());
        self.speed.set(element.playback_rate());
        let mut ranges = Vec::new();
        let buffered = element.buffered();
        for index in 0..buffered.length() {
            if let (Ok(start), Ok(end)) = (buffered.start(index), buffered.end(index)) {
                ranges.push(BufferedRange { start, end });
            }
        }
        self.buffered.set(ranges);
    }

    pub fn toggle_play(self) {
        let paused = self.paused.get_untracked();
        if self.group.is_active() {
            let request = if paused {
                GroupRequest::Unpause
            } else {
                GroupRequest::Pause
            };
            sync_play_link::request(request);
            self.poke();
            return;
        }
        if self.with_native(|native| {
            if paused {
                native.play()
            } else {
                native.pause()
            }
        }) {
            self.poke();
            return;
        }
        if let Some(element) = self.video.get_untracked() {
            if element.paused() {
                media_play::play(&element);
            } else {
                drop(element.pause());
            }
        }
        self.poke();
    }

    pub fn seek_to(self, seconds: f64) {
        let end = self.duration.get_untracked().max(0.0);
        let to = seconds.clamp(0.0, end);
        if self.group.is_active() {
            sync_play_link::request(GroupRequest::Seek(to));
            self.poke();
            return;
        }
        if self.with_native(|native| native.seek_to(to)) {
            self.position.set(to);
        } else if let Some(element) = self.video.get_untracked() {
            element.set_current_time(to);
        }
        self.poke();
    }

    /// Playback moved on: offers or skips segments and shows "Up next".
    pub fn watch(self) {
        let position = self.position.get_untracked();
        let duration = self.duration.get_untracked();
        let warns = !self.next_plays_by_itself();
        let seek = self.target.with_value(|target| {
            // In a group the queue decides what comes next (its Next button).
            // A warning shows even with the card switched off (P23.8o).
            let card = target
                .next
                .as_ref()
                .is_some_and(|_| target.preferences.up_next_card || warns);
            if card && !self.sleep.ends_here() && !self.group.is_active() {
                self.up_next.at(position, duration, &target.segments);
            }
            self.skipper.at(position, &target.segments, &target.user_id)
        });
        // In a group, every member skipping would be a seek each.
        if let Some(seconds) = seek
            && !self.group.is_active()
        {
            self.seek_to(seconds);
        }
    }

    /// The viewer pressed the offered "Skip" button.
    pub fn skip_offered(self) {
        let Some(index) = self.skipper.offered.get_untracked() else {
            return;
        };
        let end = self.target.with_value(|target| {
            target
                .segments
                .get(index)
                .map(|segment| segment.end_seconds)
        });
        self.skipper.offered.set(None);
        if let Some(end) = end {
            self.seek_to(end);
        }
    }

    /// The media ended: reported, then, with "play next episode
    /// automatically" (off by default), the next episode (a group's next
    /// entry) unless the viewer hid "Up next", the sleep timer ran out
    /// (ADR 0038) or episodes seem to be missing before it (P23.8o; when
    /// Denkeeper has not answered yet, its word is waited for a moment).
    /// Otherwise the card stays, asking.
    pub fn ended(self) {
        self.target.with_value(|target| self.session.stop(target));
        if self.group.is_active() {
            if self
                .target
                .with_value(|target| target.preferences.autoplay_next)
            {
                sync_play_link::request(GroupRequest::NextItem);
            }
            return;
        }
        let is_episode_with_next = self.target.with_value(|target| target.next.is_some());
        let at_end = if is_episode_with_next {
            self.sleep.episode_ended()
        } else {
            AtEnd::Continue
        };
        // The user's "play next episode automatically" (jellyfin-web's
        // `EnableNextEpisodeAutoPlay`).
        let wants_next = at_end == AtEnd::Continue
            && self
                .target
                .with_value(|target| target.preferences.autoplay_next && target.next.is_some());
        if !wants_next || !self.up_next.plays_next() {
            return;
        }
        if self.gap.get_untracked() != GapState::Asking {
            if self.next_plays_by_itself() {
                self.open_next();
            }
            return;
        }
        let ended_at = self.position.get_untracked();
        leptos::task::spawn_local(async move {
            let mut waited = 0;
            while waited < GAP_WAIT_MILLISECONDS && self.gap.get_untracked() == GapState::Asking {
                browser_time::sleep(GAP_POLL_MILLISECONDS).await;
                waited += GAP_POLL_MILLISECONDS;
            }
            // Still at the end of this episode (not played again or
            // sought back), with no other choice made.
            let still_ended = (self.position.get_untracked() - ended_at).abs() < 0.5;
            if self.has_left() || !still_ended || !self.up_next.plays_next() {
                return;
            }
            // No answer yet: the numbers' warning decides, and stops.
            if self.gap.get_untracked() != GapState::Asking && self.next_plays_by_itself() {
                self.open_next();
            }
        });
    }

    /// The viewer asked for the next episode ("Start now", the key): it
    /// plays, using one episode of the sleep timer.
    pub fn play_next(self) {
        if self.target.with_value(|target| target.next.is_none()) {
            return;
        }
        self.sleep.moved_on();
        self.open_next();
    }

    /// Plays the next episode: this playback stops and its page opens through `navigation.js`, which starts its player
    /// (`data-autoplay`).
    fn open_next(self) {
        let Some(next) = self.target.with_value(|target| target.next.clone()) else {
            return;
        };
        if self.audio_only.get_untracked() {
            audio_only_switch::carry(&next.href, self.away);
        }
        self.target.with_value(|target| self.session.stop(target));
        self.with_native(NativePlayer::stop);
        self.generation
            .update_value(|generation| *generation = generation.wrapping_add(1));
        self.subtitles.hide();
        if let Some(element) = self.video.get_untracked() {
            drop(element.pause());
            drop(element.remove_attribute("src"));
            element.load();
        }
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let (Some(body), Ok(link)) = (document.body(), document.create_element("a")) else {
            return;
        };
        drop(link.set_attribute("href", &next.href));
        drop(link.set_attribute("data-autoplay", ""));
        if body.append_child(&link).is_ok()
            && let Ok(link) = link.dyn_into::<HtmlElement>()
        {
            link.click();
            link.remove();
        }
    }

    /// Loads this device's equalizer profile (P23.8p); again whenever the
    /// settings page changes it. A guest has none.
    pub fn load_equalizer(self) {
        let (api, user_id) = self
            .target
            .with_value(|target| (target.api.clone(), target.user_id.clone()));
        if user_id.is_empty() {
            return;
        }
        leptos::task::spawn_local(async move {
            let profile = equalizer_chain::load_active(&api, &user_id).await;
            self.equalizer.set(profile);
            self.route_audio().await;
        });
    }

    /// Whether `event` changed this user's equalizer profile.
    pub fn is_equalizer_change(self, event: &web_sys::Event) -> bool {
        self.target
            .with_value(|target| equalizer_chain::is_change(event, &target.user_id))
    }

    /// Routes the video's sound through the equalizer, when a profile is
    /// active and the audio context runs (after the viewer's first
    /// click); `play` tries again.
    pub async fn route_audio(self) {
        if self.audio_routed.get_value() || !self.equalizer.is_active() {
            return;
        }
        let Some(element) = self.video.get_untracked() else {
            return;
        };
        let element: web_sys::HtmlMediaElement = element.into();
        if !equalizer_chain::plays_from_here(&element) {
            return;
        }
        let Some(context) = self.equalizer.running_context().await else {
            return;
        };
        if self.audio_routed.get_value() {
            return;
        }
        let Ok(source) = context.create_media_element_source(&element) else {
            return;
        };
        self.audio_routed.set_value(true);
        if let Some(input) = self.equalizer.input(&context) {
            drop(source.connect_with_audio_node(&input));
        }
    }

    /// Starts playback if the page was opened to play (`data-autoplay` on
    /// its content, set by `navigation.js`: empty, or the seconds to start
    /// at that another client asked for).
    pub fn autoplay(self) {
        let Some(frame) = self.frame.get_untracked() else {
            return;
        };
        if let Ok(Some(main)) = frame.closest("main[data-autoplay]") {
            let at = main
                .get_attribute("data-autoplay")
                .and_then(|seconds| seconds.parse::<f64>().ok())
                .filter(|seconds| seconds.is_finite() && *seconds > 0.0);
            drop(main.remove_attribute("data-autoplay"));
            let item_id = self.target.with_value(|target| target.item_id.clone());
            if let Some(away) = audio_only_switch::take(&item_id) {
                self.audio_only.set(true);
                if away {
                    self.away.went_away();
                    if page_visible() {
                        self.away.came_back();
                    }
                }
            }
            match sync_play_link::take_pending() {
                Some(pending) if pending.item_id == item_id => {
                    self.start_in_group(pending.position)
                }
                _ => self.start(at.map_or(StartAt::Beginning, |seconds| {
                    StartAt::Ticks(ticks::from_seconds(seconds))
                })),
            }
        }
    }

    /// Starts the SyncPlay group's entry at `position` seconds, paused
    /// until the group starts it (P21.3c).
    pub fn start_in_group(self, position: f64) {
        if self.state.get_untracked() != PlayerState::Idle {
            return;
        }
        let item_id = self.target.with_value(|target| target.item_id.clone());
        self.group.begin(item_id);
        sync_play_link::attach_player(PlayerHandle {
            media: Rc::new(move || {
                if self.native.with_value(Option::is_some) {
                    return Some(group_follow::media_state(&self.native_media()));
                }
                let element: HtmlMediaElement = self.video.get_untracked()?.into();
                Some(group_follow::media_state(&element))
            }),
            step: Rc::new(move |step| self.group_step(step)),
        });
        self.resume_at.set_value(position);
        self.state.set(PlayerState::Loading);
        self.set_theatre(true);
        self.load(StreamChoice {
            audio: None,
            subtitle: None,
        });
        self.ask_gap();
    }

    /// A step of the group's, for mpv when it plays, else the element.
    fn group_step(self, step: PlayerStep) {
        let Some(element) = self.video.get_untracked() else {
            return;
        };
        let element: HtmlMediaElement = element.into();
        let outcome = if self.native.with_value(Option::is_some) {
            self.group.step(&self.native_media(), step)
        } else {
            self.group.step(&element, step)
        };
        match outcome {
            FollowOutcome::Done => {}
            FollowOutcome::OpenItem(pending) => {
                self.group.end();
                self.target.with_value(|target| self.session.stop(target));
                drop(element.remove_attribute("src"));
                element.load();
                // Detached now: a track goes to the music player.
                sync_play_link::hand(PlayerStep::Load {
                    item_id: pending.item_id,
                    entry: pending.entry,
                    position: pending.position,
                });
            }
            FollowOutcome::Stop => self.group.end(),
        }
    }

    /// A command from another client (P23.7a); none while idle.
    pub fn remote(self, command: RemoteCommand) {
        if self.state.get_untracked() == PlayerState::Idle {
            return;
        }
        let (paused, muted) = (self.paused.get_untracked(), self.muted.get_untracked());
        let volume = self.volume.get_untracked();
        match command {
            RemoteCommand::Pause if !paused => self.toggle_play(),
            RemoteCommand::Unpause if paused => self.toggle_play(),
            RemoteCommand::PlayPause => self.toggle_play(),
            RemoteCommand::Stop => self.stop(),
            RemoteCommand::NextTrack => self.play_next(),
            RemoteCommand::PreviousTrack => self.seek_to(0.0),
            RemoteCommand::Seek(seconds) => self.seek_to(seconds),
            RemoteCommand::Rewind => self.skip(false),
            RemoteCommand::FastForward => self.skip(true),
            RemoteCommand::SetVolume(to) => self.set_volume(to),
            RemoteCommand::VolumeUp => self.set_volume(volume + remote_command::VOLUME_STEP),
            RemoteCommand::VolumeDown => self.set_volume(volume - remote_command::VOLUME_STEP),
            RemoteCommand::Mute if !muted => self.toggle_mute(),
            RemoteCommand::Unmute if muted => self.toggle_mute(),
            RemoteCommand::ToggleMute => self.toggle_mute(),
            RemoteCommand::SetAudioStream(index) => self.change_streams(StreamChoice {
                audio: Some(index),
                subtitle: None,
            }),
            RemoteCommand::SetSubtitleStream(index) => self.change_streams(StreamChoice {
                audio: None,
                subtitle: Some(index),
            }),
            _ => {}
        }
    }

    /// Playback stops (another client's `Stop`): paused, reported as
    /// stopped, and out of the theatre view.
    pub fn stop(self) {
        if let Some(element) = self.video.get_untracked() {
            drop(element.pause());
        }
        self.target.with_value(|target| self.session.stop(target));
        self.set_theatre(false);
    }

    /// The page goes (navigation.js): playback stops, and the player lets
    /// go of everything, as islands are not dropped with their page: the
    /// HLS loader (which would go on fetching), the media and its
    /// buffers, the subtitle overlay and its fonts, the statistics poll,
    /// and the SyncPlay group's steps. It is idle from then on, so its
    /// window listeners (keys, remote commands) do nothing; only the
    /// first `foxden-leave` counts, as every later page change sends one.
    pub fn leave(self) {
        if self.left.get_value() {
            return;
        }
        self.left.set_value(true);
        self.stop();
        self.stop_native();
        self.generation
            .update_value(|generation| *generation = generation.wrapping_add(1));
        self.subtitles.hide();
        self.stats.set(false);
        if let Some(element) = self.video.get_untracked() {
            drop(element.remove_attribute("src"));
            element.load();
        }
        if self.group.is_active() {
            self.group.end();
        }
        self.state.set(PlayerState::Idle);
    }

    /// The stream cannot be played: the error shows, and the playback
    /// is reported as stopped, as jellyfin-web stops on a fatal error,
    /// rather than left playing on the dashboard.
    fn fail(self) {
        self.target.with_value(|target| self.session.stop(target));
        self.state.set(PlayerState::Failed);
    }

    pub fn seek_by(self, seconds: f64) {
        self.seek_to(self.position.get_untracked() + seconds);
    }

    pub fn toggle_mute(self) {
        let muted = !self.muted.get_untracked();
        if self.with_native(|native| native.set_muted(muted)) {
            self.muted.set(muted);
        } else if let Some(element) = self.video.get_untracked() {
            element.set_muted(!element.muted());
        }
    }

    pub fn set_volume(self, volume: f64) {
        let volume = volume.clamp(0.0, 1.0);
        if self.with_native(|native| {
            native.set_volume(volume);
            native.set_muted(volume <= 0.0);
        }) {
            self.volume.set(volume);
            self.muted.set(volume <= 0.0);
        } else if let Some(element) = self.video.get_untracked() {
            element.set_volume(volume);
            element.set_muted(volume <= 0.0);
        }
    }

    pub fn set_speed(self, speed: f64) {
        if self.with_native(|native| native.set_rate(speed)) {
            self.speed.set(speed);
        } else if let Some(element) = self.video.get_untracked() {
            element.set_playback_rate(speed);
        }
        self.menu.set(None);
    }

    /// Fills the window with the player, or returns it to the page (out
    /// of fullscreen too). mpv
    /// draws over the whole window, so leaving the theatre view stops it.
    /// In a SyncPlay room the player stays in the page, beside the group
    /// (fullscreen still fills the screen).
    pub fn set_theatre(self, on: bool) {
        if let Some(frame) = self.frame.get_untracked() {
            let on = on && !self.in_room();
            drop(frame.class_list().toggle_with_force("theatre", on));
            if !on && frame.class_list().contains(APP_FULLSCREEN) {
                drop(frame.class_list().remove_1(APP_FULLSCREEN));
                app_fullscreen::set(false);
            }
        }
        if !on {
            // The ← in fullscreen: the theatre view was left behind the
            // fullscreen frame, so nothing seemed to happen.
            if let Some(document) = web_sys::window().and_then(|window| window.document())
                && document.fullscreen_element().is_some()
            {
                document.exit_fullscreen();
            }
            self.stop_native();
        }
    }

    /// Whether the player is in a SyncPlay room's page.
    fn in_room(self) -> bool {
        self.frame
            .get_untracked()
            .is_some_and(|frame| frame.closest(".room").ok().flatten().is_some())
    }

    fn in_theatre(self) -> bool {
        self.frame
            .get_untracked()
            .is_some_and(|frame| frame.class_list().contains("theatre"))
    }

    pub fn toggle_fullscreen(self) {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        if let Some(frame) = self.frame.get_untracked()
            && app_fullscreen::is_available()
        {
            // The Jellyfin Android app: its WebView has no fullscreen
            // of its own; its shell turns the phone to landscape and
            // hides the system bars, the theatre view fills the rest.
            let on = !frame.class_list().contains(APP_FULLSCREEN);
            if on {
                self.set_theatre(true);
            }
            drop(frame.class_list().toggle_with_force(APP_FULLSCREEN, on));
            app_fullscreen::set(on);
            return;
        }
        if document.fullscreen_element().is_some() {
            document.exit_fullscreen();
        } else if let Some(frame) = self.frame.get_untracked() {
            drop(frame.request_fullscreen());
        }
    }

    /// Whether the browser can show the video in its own window
    /// (`document.pictureInPictureEnabled`; not Firefox, whose own
    /// button does it) and the video plays here (not in a desktop app's
    /// mpv).
    pub fn picture_in_picture_available(self) -> bool {
        let enabled = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| {
                Reflect::get(&document, &JsValue::from_str("pictureInPictureEnabled")).ok()
            })
            .is_some_and(|enabled| enabled.is_truthy());
        enabled && self.native.with_value(Option::is_none)
    }

    /// Moves the video into a picture-in-picture window, or back
    /// (`requestPictureInPicture`, `exitPictureInPicture`; web-sys has
    /// them only among its unstable APIs).
    pub fn toggle_picture_in_picture(self) {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let current = Reflect::get(&document, &JsValue::from_str("pictureInPictureElement"))
            .is_ok_and(|element| element.is_truthy());
        if current {
            call_method(&document, "exitPictureInPicture");
        } else if let Some(video) = self.video.get_untracked() {
            call_method(&video, "requestPictureInPicture");
        }
    }

    /// Shows the controls and hides them again after a while of playback.
    pub fn poke(self) {
        self.controls.set(true);
        if let Some(Some(handle)) = self.hide_timer.try_get_value() {
            handle.clear();
        }
        let hide = move || {
            if !self.paused.get_untracked() && self.menu.get_untracked().is_none() {
                self.controls.set(false);
            }
        };
        self.hide_timer
            .set_value(set_timeout_with_handle(hide, CONTROLS_LINGER).ok());
    }

    /// The keyboard while the player fills the window: space, arrows,
    /// F, M and Escape (jellyfin-web's video OSD keys).
    pub fn key(self, event: &KeyboardEvent) {
        if !(self.in_theatre() || self.in_room())
            || self.state.get_untracked() != PlayerState::Ready
            || event.ctrl_key()
            || event.alt_key()
            || event.meta_key()
            || is_typing(event)
            || popover_open()
        {
            return;
        }
        let Some(action) = player_keys::action(&event.key(), event.shift_key()) else {
            return;
        };
        event.prevent_default();
        self.perform(action);
        self.poke();
    }

    /// Does what a key asks.
    fn perform(self, action: KeyAction) {
        let position = self.position.get_untracked();
        match action {
            KeyAction::TogglePlay => self.toggle_play(),
            KeyAction::Rewind => self.skip(false),
            KeyAction::FastForward => self.skip(true),
            KeyAction::VolumeUp | KeyAction::VolumeDown => {
                let step = if action == KeyAction::VolumeUp {
                    player_keys::VOLUME_STEP
                } else {
                    -player_keys::VOLUME_STEP
                };
                self.set_volume(self.volume.get_untracked() + step);
            }
            KeyAction::Fullscreen => self.toggle_fullscreen(),
            KeyAction::Mute => self.toggle_mute(),
            KeyAction::NextEpisode => self.play_next(),
            KeyAction::SeekTenths(tenths) => {
                self.seek_to(self.duration.get_untracked() * f64::from(tenths) / 10.0);
            }
            KeyAction::Faster | KeyAction::Slower => self.set_speed(player_keys::step_speed(
                self.speed.get_untracked(),
                action == KeyAction::Faster,
            )),
            KeyAction::NextChapter | KeyAction::PreviousChapter => {
                let starts: Vec<f64> = self.target.with_value(|target| {
                    target
                        .chapters
                        .iter()
                        .map(|chapter| chapter.start_seconds)
                        .collect()
                });
                let next = action == KeyAction::NextChapter;
                if let Some(start) = player_keys::chapter_target(&starts, position, next) {
                    self.seek_to(start);
                }
            }
            KeyAction::SubtitlesEarlier => self.subtitles.shift(-OFFSET_STEP),
            KeyAction::SubtitlesLater => self.subtitles.shift(OFFSET_STEP),
            KeyAction::FrameBack | KeyAction::FrameForward if self.paused.get_untracked() => {
                let step = if action == KeyAction::FrameForward {
                    1.0
                } else {
                    -1.0
                };
                self.seek_by(step * player_keys::FRAME_SECONDS);
            }
            KeyAction::FrameBack | KeyAction::FrameForward => {}
            KeyAction::NextSubtitleTrack => self.cycle_track(StreamKind::Subtitle),
            KeyAction::NextAudioTrack => self.cycle_track(StreamKind::Audio),
            KeyAction::Close if self.menu.get_untracked().is_some() => self.menu.set(None),
            KeyAction::Close => self.set_theatre(false),
        }
    }

    /// Skips forward or back by the user's lengths.
    pub fn skip(self, forward: bool) {
        let preferences = self.target.with_value(|target| target.preferences);
        if forward {
            self.seek_by(preferences.skip_forward_seconds);
        } else {
            self.seek_by(-preferences.skip_back_seconds);
        }
    }

    /// Plays the next subtitle stream (then none) or audio stream.
    fn cycle_track(self, kind: StreamKind) {
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        let type_name = match kind {
            StreamKind::Audio => "Audio",
            StreamKind::Subtitle => "Subtitle",
        };
        let indexes: Vec<i32> = plan
            .streams
            .iter()
            .filter(|stream| stream.r#type == type_name)
            .map(|stream| stream.index)
            .collect();
        match kind {
            StreamKind::Audio => {
                let next = player_keys::next_in_cycle(&indexes, plan.audio_stream_index, false);
                self.change_streams(StreamChoice {
                    audio: next,
                    subtitle: None,
                });
            }
            StreamKind::Subtitle => {
                let next = player_keys::next_in_cycle(&indexes, plan.subtitle_stream_index, true);
                self.change_streams(StreamChoice {
                    audio: None,
                    subtitle: Some(next.unwrap_or(-1)),
                });
            }
        }
    }
}

/// The stream kinds keys cycle through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Audio,
    Subtitle,
}

/// Whether a popover (the shortcut list, a menu) is open: keys are its
/// own then, and Escape closes it.
/// Whether the player's video is in a picture-in-picture window
/// (`document.pictureInPictureElement`).
fn in_picture_in_picture() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| {
            Reflect::get(&document, &JsValue::from_str("pictureInPictureElement")).ok()
        })
        .is_some_and(|element| element.is_truthy())
}

/// Whether the page is on the screen (`document.visibilityState`).
pub fn page_visible() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .is_none_or(|document| document.visibility_state() == web_sys::VisibilityState::Visible)
}

fn popover_open() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.query_selector(":popover-open").ok().flatten())
        .is_some()
}

/// Whether a key went to a text field (keys then type, not act).
pub fn is_typing(event: &KeyboardEvent) -> bool {
    let Some(target) = event
        .target()
        .and_then(|target| target.dyn_into::<HtmlElement>().ok())
    else {
        return false;
    };
    matches!(target.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
        || target.is_content_editable()
}

/// Whether `plan` can show subtitle stream `subtitle` (or none) without
/// a new stream: neither it nor the current one is burned in.
fn swaps_in_place(plan: &PlaybackPlan, subtitle: Option<i32>) -> bool {
    let delivered_apart = |index: Option<i32>| {
        index.is_none_or(|index| {
            plan.streams
                .iter()
                .any(|stream| stream.index == index && stream.external_url().is_some())
        })
    };
    delivered_apart(subtitle) && delivered_apart(plan.subtitle_stream_index)
}

/// Calls `target`'s method `name` without arguments, leaving its promise
/// (the browser refuses quietly, e.g. without a user gesture).
fn call_method(target: &JsValue, name: &str) {
    let method = Reflect::get(target, &JsValue::from_str(name));
    if let Ok(method) = method.and_then(JsCast::dyn_into::<web_sys::js_sys::Function>) {
        drop(method.call0(target));
    }
}

/// Enables the file's audio track at `position` and disables the others
/// (`audioTracks`, where the browser has it).
fn select_audio_track(element: &HtmlMediaElement, position: usize) {
    let Ok(tracks) = Reflect::get(element, &JsValue::from_str("audioTracks")) else {
        return;
    };
    let count = Reflect::get(&tracks, &JsValue::from_str("length"))
        .ok()
        .and_then(|length| length.as_f64())
        .unwrap_or(0.0);
    let mut index = 0_u32;
    while f64::from(index) < count {
        if let Ok(track) = Reflect::get_u32(&tracks, index) {
            let enabled = JsValue::from_bool(usize::try_from(index) == Ok(position));
            drop(Reflect::set(
                &track,
                &JsValue::from_str("enabled"),
                &enabled,
            ));
        }
        index += 1;
    }
}

/// A desktop app's mpv (P15.9f, ADR 0034 notes): the theatre view, our
/// controls, menus, skip segments and "Up next" stay ours; mpv plays and
/// draws the picture under the page, which turns transparent over it.
impl Player {
    /// mpv as a group's steps drive it.
    fn native_media(self) -> NativeGroupMedia {
        NativeGroupMedia {
            position: self.position,
            paused: self.paused,
            native: self.native,
        }
    }

    /// Runs `act` on mpv when it plays; whether it did.
    fn with_native(self, act: impl FnOnce(&NativePlayer)) -> bool {
        self.native
            .with_value(|native| native.as_ref().map(act))
            .is_some()
    }

    /// Plays `plan` in mpv from `start` seconds.
    async fn play_native(self, plan: &PlaybackPlan, start: f64) -> PlayerState {
        if self.native.with_value(Option::is_none) {
            let Some(native) = NativePlayer::connect(move |event| self.on_native(event)).await
            else {
                return PlayerState::Failed;
            };
            self.native.set_value(Some(native));
        }
        let Some(url) = base_url::absolute(&plan.url) else {
            return PlayerState::Failed;
        };
        let external = plan
            .external_subtitle()
            .and_then(StreamAnswer::external_url)
            .and_then(|url| base_url::absolute(&url));
        let subtitle = match (external, plan.subtitle_track_position()) {
            (Some(url), _) => format!("#,{url}"),
            (None, Some(position)) => format!("#{}", position + 1),
            (None, None) => String::new(),
        };
        let audio = plan
            .audio_track_position()
            .map(|position| format!("#{}", position + 1))
            .unwrap_or_default();
        let media = NativeMedia {
            kind: "video",
            url: &url,
            start_seconds: start,
            // A group's entry waits, paused, for the group's start.
            autoplay: !self.group.is_active(),
            audio,
            subtitle,
        };
        if let Some(frame) = self.frame.get_untracked() {
            // mpv draws over the whole window, in a SyncPlay room too.
            drop(frame.class_list().add_2("native-video", "theatre"));
        }
        self.skipper.reset();
        self.with_native(|native| native.load(&media));
        if self.group.is_active() {
            self.position.set(start);
            self.paused.set(true);
            self.group.expect_at(&self.native_media(), start);
        }
        PlayerState::Ready
    }

    /// An event from mpv.
    fn on_native(self, event: NativeEvent) {
        match event {
            NativeEvent::Playing => {
                self.paused.set(false);
                self.target.with_value(|target| self.session.played(target));
                self.poke();
                self.group.playing(&self.native_media());
            }
            NativeEvent::Paused => {
                self.paused.set(true);
                self.controls.set(true);
                let paused = PlaybackEvent::Progress { paused: true };
                self.target
                    .with_value(|target| self.session.report(target, paused));
                self.group.reached(&self.native_media());
            }
            NativeEvent::Position(seconds) => {
                self.position.set(seconds);
                self.target.with_value(|target| self.session.tick(target));
                self.watch();
                self.group.reached(&self.native_media());
                self.group.keep_in_step(&self.native_media());
            }
            NativeEvent::Buffering => self.group.waiting(&self.native_media()),
            NativeEvent::Duration(seconds) if seconds > 0.0 => self.duration.set(seconds),
            NativeEvent::Duration(_) => {}
            NativeEvent::Finished => {
                self.ended();
                // After this callback: leaving disconnects (and drops) it.
                leptos::task::spawn_local(async move { self.set_theatre(false) });
            }
            NativeEvent::Error => {
                self.state.set(PlayerState::Failed);
                leptos::task::spawn_local(async move { self.stop_native() });
            }
        }
    }

    /// Stops mpv and its reports (leaving the theatre view or the page).
    pub fn stop_native(self) {
        let Some(native) = self.native.try_update_value(Option::take).flatten() else {
            return;
        };
        self.target.with_value(|target| self.session.stop(target));
        native.stop();
        native.disconnect();
        if let Some(frame) = self.frame.get_untracked() {
            drop(frame.class_list().remove_1("native-video"));
        }
        if self.state.get_untracked() == PlayerState::Ready {
            self.state.set(PlayerState::Idle);
        }
        self.plan.set(None);
        self.paused.set(true);
    }
}

/// Whether HLS goes through our loader: the browser has no native HLS,
/// or the page asks for it (`?mse=1`, for testing).
fn uses_loader(support: &MediaSupport) -> bool {
    !support.native_hls
        || web_sys::window()
            .and_then(|window| window.location().search().ok())
            .is_some_and(|query| query.contains("mse=1"))
}

/// What a stream is asked for with.
#[derive(Debug, Clone, Copy)]
struct Asked {
    choice: StreamChoice,
    /// Seconds.
    start: f64,
    /// The streaming limit, `None` for the device profile's.
    limit: Option<u32>,
    /// Only a transcode.
    transcode_only: bool,
}

/// Asks the server how to play `target` in this browser as `asked`;
/// `Ok(None)` when nothing it offers plays here.
async fn ask_server(
    target: &PlaybackTarget,
    profile: RequestProfile,
    asked: Asked,
) -> Result<Option<PlaybackPlan>, ()> {
    let Asked {
        choice,
        start,
        limit,
        transcode_only,
    } = asked;
    let start_ticks = ticks::from_seconds(start);
    let mut request = PlaybackInfoRequest::new(profile, start_ticks);
    if let Some(limit) = limit {
        request.max_streaming_bitrate = limit;
    }
    request.always_burn_in_subtitle_when_transcoding =
        BrowserSettings::read().always_burn_in_when_transcoding;
    request.audio_stream_index = choice.audio;
    request.subtitle_stream_index = choice.subtitle;
    if transcode_only {
        request.enable_direct_play = false;
        request.enable_direct_stream = false;
    }
    // The version chosen, the same one again for other tracks.
    request.media_source_id = Some(target.media_source_id.clone());
    let path = format!("Items/{}/PlaybackInfo", target.item_id);
    let answer: PlaybackInfoAnswer = target.api.post_json(&path, &request).await.map_err(drop)?;
    let caller = StreamCaller {
        media_path: "Videos",
        item_id: &target.item_id,
        device_id: &target.device_id,
        api_key: &target.api_key,
    };
    let mut plan = PlaybackPlan::choose(&answer, caller);
    // The server keeps the indexes asked for; its defaults otherwise.
    if let Some(plan) = plan.as_mut() {
        if choice.audio.is_some() {
            plan.audio_stream_index = choice.audio;
        }
        if let Some(subtitle) = choice.subtitle {
            plan.subtitle_stream_index = (subtitle >= 0).then_some(subtitle);
        }
    }
    Ok(plan)
}
