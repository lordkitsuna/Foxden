//! `PlayerStats`: "Playback Info" over the video (jellyfin-web's
//! `playerstats`, "stats for nerds"): how it plays, what the browser
//! shows (resolution, dropped and corrupted frames, buffer), what the
//! server's transcode makes (the session's `TranscodingInfo`), and the
//! original media. Refreshed every second while open; the session is
//! asked only while the stream is a transcode.

use std::collections::BTreeMap;
use std::time::Duration;

use leptos::prelude::*;
use serde::Deserialize;

use crate::playback_info::PlayMethod;
use crate::playback_info::PlaybackPlan;
use crate::playback_info::StreamAnswer;
use crate::player::Player;

/// How often the figures refresh.
const REFRESH: Duration = Duration::from_secs(1);

/// The `TranscodeReason` names, translated by name as jellyfin-web does.
#[cfg(feature = "ssr")]
pub const REASONS: [&str; 27] = [
    "ContainerNotSupported",
    "VideoCodecNotSupported",
    "AudioCodecNotSupported",
    "SubtitleCodecNotSupported",
    "AudioIsExternal",
    "SecondaryAudioNotSupported",
    "VideoProfileNotSupported",
    "VideoLevelNotSupported",
    "VideoResolutionNotSupported",
    "VideoBitDepthNotSupported",
    "VideoFramerateNotSupported",
    "RefFramesNotSupported",
    "AnamorphicVideoNotSupported",
    "InterlacedVideoNotSupported",
    "AudioChannelsNotSupported",
    "AudioProfileNotSupported",
    "AudioSampleRateNotSupported",
    "AudioBitDepthNotSupported",
    "ContainerBitrateExceedsLimit",
    "VideoBitrateNotSupported",
    "AudioBitrateNotSupported",
    "UnknownVideoStreamInfo",
    "UnknownAudioStreamInfo",
    "DirectPlayError",
    "VideoRangeTypeNotSupported",
    "VideoCodecTagNotSupported",
    "StreamCountExceedsLimit",
];

/// The overlay's words, in the page's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StatsLabels {
    /// "Playback Info": the overlay's title, its menu entry and first
    /// category.
    pub playback_info: String,
    pub play_method: String,
    pub player: String,
    pub video_info: String,
    pub resolution: String,
    pub dropped_frames: String,
    pub corrupted_frames: String,
    /// "Buffered ahead", "{0} s".
    pub buffered: String,
    pub seconds: String,
    pub transcoding_info: String,
    pub remuxing_info: String,
    pub direct_streaming_info: String,
    pub original_media_info: String,
    pub container: String,
    pub size: String,
    pub bitrate: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub audio_channels: String,
    pub progress: String,
    pub framerate: String,
    pub reason: String,
    pub hardware: String,
    pub video_bitrate: String,
    pub range_type: String,
    pub audio_bitrate: String,
    pub sample_rate: String,
    /// The play methods: "Direct playing", "Remuxing", "Direct
    /// streaming", "Transcoding".
    pub direct_playing: String,
    pub remuxing: String,
    pub direct_streaming: String,
    pub transcoding: String,
    /// "direct", after a codec the transcode copies.
    pub direct: String,
    pub close: String,
    /// `REASONS`, by name.
    pub reasons: BTreeMap<String, String>,
}

/// A session, the part the overlay reads (`GET /Sessions`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct SessionAnswer {
    transcoding_info: Option<TranscodingAnswer>,
}

/// A session's `TranscodingInfo`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TranscodingAnswer {
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub container: Option<String>,
    pub is_video_direct: bool,
    pub is_audio_direct: bool,
    pub bitrate: Option<i64>,
    pub framerate: Option<f64>,
    pub completion_percentage: Option<f64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub audio_channels: Option<i32>,
    pub hardware_acceleration_type: Option<String>,
    pub transcode_reasons: Vec<String>,
}

/// What the browser reports of the playing video.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ElementStats {
    pub width: u32,
    pub height: u32,
    pub dropped_frames: u32,
    pub corrupted_frames: u32,
    pub buffered_seconds: f64,
}

/// One row: a label and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatRow {
    pub label: String,
    pub value: String,
}

/// A titled group of rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatCategory {
    pub name: String,
    pub rows: Vec<StatRow>,
}

/// What the overlay shows of `plan`, the element and the transcode.
pub fn categories(
    plan: &PlaybackPlan,
    element: ElementStats,
    transcoding: Option<&TranscodingAnswer>,
    labels: &StatsLabels,
) -> Vec<StatCategory> {
    let row = |label: &String, value: String| StatRow {
        label: label.clone(),
        value,
    };
    let mut result = Vec::new();
    let both_direct = transcoding.is_some_and(|info| info.is_video_direct && info.is_audio_direct);
    let video_direct = transcoding.is_some_and(|info| info.is_video_direct);
    let method = match plan.play_method {
        PlayMethod::DirectPlay => &labels.direct_playing,
        PlayMethod::DirectStream => &labels.direct_streaming,
        PlayMethod::Transcode if both_direct => &labels.remuxing,
        PlayMethod::Transcode if video_direct => &labels.direct_streaming,
        PlayMethod::Transcode => &labels.transcoding,
    };
    let player = if plan.is_hls {
        "HTML video (HLS)"
    } else {
        "HTML video"
    };
    result.push(StatCategory {
        name: labels.playback_info.clone(),
        rows: vec![
            row(&labels.play_method, method.clone()),
            row(&labels.player, player.to_owned()),
        ],
    });
    let mut video = Vec::new();
    if element.width > 0 {
        video.push(row(
            &labels.resolution,
            format!("{}×{}", element.width, element.height),
        ));
    }
    video.push(row(
        &labels.dropped_frames,
        element.dropped_frames.to_string(),
    ));
    video.push(row(
        &labels.corrupted_frames,
        element.corrupted_frames.to_string(),
    ));
    video.push(row(
        &labels.buffered,
        labels
            .seconds
            .replace("{0}", &format!("{:.1}", element.buffered_seconds)),
    ));
    result.push(StatCategory {
        name: labels.video_info.clone(),
        rows: video,
    });
    if let Some(info) = transcoding {
        let name = if both_direct {
            &labels.remuxing_info
        } else if video_direct {
            &labels.direct_streaming_info
        } else {
            &labels.transcoding_info
        };
        result.push(StatCategory {
            name: name.clone(),
            rows: transcoding_rows(plan, info, labels),
        });
    }
    result.push(StatCategory {
        name: labels.original_media_info.clone(),
        rows: original_rows(plan, labels),
    });
    result
}

/// The transcode's rows, as jellyfin-web lists them.
fn transcoding_rows(
    plan: &PlaybackPlan,
    info: &TranscodingAnswer,
    labels: &StatsLabels,
) -> Vec<StatRow> {
    let row = |label: &String, value: String| StatRow {
        label: label.clone(),
        value,
    };
    let codec = |codec: &Option<String>, direct: bool| {
        let name = codec.as_deref().unwrap_or_default().to_uppercase();
        if direct {
            format!("{name} ({})", labels.direct)
        } else {
            name
        }
    };
    let mut rows = vec![
        row(
            &labels.video_codec,
            codec(&info.video_codec, info.is_video_direct),
        ),
        row(
            &labels.audio_codec,
            codec(&info.audio_codec, info.is_audio_direct),
        ),
    ];
    if let Some(channels) = info.audio_channels {
        rows.push(row(&labels.audio_channels, channels.to_string()));
    }
    if let Some(bitrate) = info.bitrate {
        rows.push(row(&labels.bitrate, bitrate_text(bitrate)));
    }
    if let Some(percent) = info.completion_percentage {
        rows.push(row(&labels.progress, format!("{percent:.1}%")));
    }
    if let Some(rate) = info.framerate.filter(|rate| *rate > 0.0) {
        let original = video_stream(plan)
            .and_then(|stream| stream.real_frame_rate)
            .filter(|rate| *rate > 0.0);
        let value = match original {
            Some(original) => format!("{rate} fps ({:.2}×)", rate / f64::from(original)),
            None => format!("{rate} fps"),
        };
        rows.push(row(&labels.framerate, value));
    }
    if !info.is_video_direct {
        // Our native GPU encodes leave the type out (the API has no
        // Vulkan); ffmpeg says "none".
        let hardware = match info.hardware_acceleration_type.as_deref() {
            None => "Vulkan".to_owned(),
            Some(kind) => kind.to_uppercase(),
        };
        rows.push(row(&labels.hardware, hardware));
    }
    for reason in &info.transcode_reasons {
        let text = labels.reasons.get(reason).unwrap_or(reason);
        rows.push(row(&labels.reason, text.clone()));
    }
    rows
}

/// The original media's rows.
fn original_rows(plan: &PlaybackPlan, labels: &StatsLabels) -> Vec<StatRow> {
    let row = |label: &String, value: String| StatRow {
        label: label.clone(),
        value,
    };
    let mut rows = Vec::new();
    if let Some(container) = &plan.source.container {
        rows.push(row(&labels.container, container.clone()));
    }
    if let Some(size) = plan.source.size.filter(|size| *size > 0) {
        rows.push(row(&labels.size, size_text(size)));
    }
    if let Some(bitrate) = plan.source.bitrate.filter(|rate| *rate > 0) {
        rows.push(row(&labels.bitrate, bitrate_text(i64::from(bitrate))));
    }
    if let Some(video) = video_stream(plan) {
        let mut codec = video.codec.as_deref().unwrap_or_default().to_uppercase();
        if let Some(profile) = &video.profile {
            codec = format!("{codec} {profile}");
        }
        if let (Some(width), Some(height)) = (video.width, video.height) {
            codec = format!("{codec} · {width}×{height}");
        }
        rows.push(row(&labels.video_codec, codec));
        if let Some(bitrate) = video.bit_rate.filter(|rate| *rate > 0) {
            rows.push(row(&labels.video_bitrate, bitrate_text(i64::from(bitrate))));
        }
        if let Some(range) = &video.video_range_type {
            rows.push(row(&labels.range_type, range.clone()));
        }
    }
    let audio = plan
        .streams
        .iter()
        .find(|stream| stream.r#type == "Audio" && Some(stream.index) == plan.audio_stream_index);
    if let Some(audio) = audio {
        let codec = audio.codec.as_deref().unwrap_or_default().to_uppercase();
        rows.push(row(&labels.audio_codec, codec));
        if let Some(bitrate) = audio.bit_rate.filter(|rate| *rate > 0) {
            rows.push(row(&labels.audio_bitrate, bitrate_text(i64::from(bitrate))));
        }
        if let Some(channels) = audio.channels {
            rows.push(row(&labels.audio_channels, channels.to_string()));
        }
        if let Some(rate) = audio.sample_rate {
            rows.push(row(&labels.sample_rate, format!("{rate} Hz")));
        }
    }
    rows
}

fn video_stream(plan: &PlaybackPlan) -> Option<&StreamAnswer> {
    plan.streams.iter().find(|stream| stream.r#type == "Video")
}

/// A bit rate as jellyfin-web writes it ("4.2 Mbps", "320 kbps").
#[expect(clippy::cast_precision_loss, reason = "bit rates are far below 2^52")]
fn bitrate_text(bitrate: i64) -> String {
    if bitrate > 1_000_000 {
        format!("{:.1} Mbps", bitrate as f64 / 1_000_000.0)
    } else {
        format!("{} kbps", bitrate / 1000)
    }
}

/// A file size in binary units ("1.4 GiB").
#[expect(clippy::cast_precision_loss, reason = "sizes are far below 2^52")]
fn size_text(bytes: i64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in UNITS {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

/// The overlay, over the video while `player.stats` is on.
#[component]
pub fn PlayerStats(player: Player) -> impl IntoView {
    let shown = RwSignal::new(Vec::<StatCategory>::new());
    let transcoding = RwSignal::new(None::<TranscodingAnswer>);
    let timer = StoredValue::new(None::<IntervalHandle>);
    let labels = player
        .target
        .with_value(|target| target.labels.stats.clone());
    let refresh_labels = StoredValue::new(labels.clone());
    let refresh = move || {
        let Some(plan) = player.plan.get_untracked() else {
            return;
        };
        let element = element_stats(player);
        let rows = refresh_labels.with_value(|labels| {
            transcoding.with_untracked(|info| categories(&plan, element, info.as_ref(), labels))
        });
        shown.set(rows);
        if plan.play_method == PlayMethod::Transcode {
            leptos::task::spawn_local(ask_session(player, transcoding));
        }
    };
    Effect::new(move |_| {
        if let Some(Some(handle)) = timer.try_get_value() {
            handle.clear();
        }
        timer.set_value(None);
        if player.stats.get() {
            refresh();
            timer.set_value(set_interval_with_handle(refresh, REFRESH).ok());
        }
    });
    on_cleanup(move || {
        if let Some(Some(handle)) = timer.try_get_value() {
            handle.clear();
        }
    });
    let body = move || {
        shown
            .get()
            .into_iter()
            .map(|category| {
                let rows = category
                    .rows
                    .into_iter()
                    .map(|row| view! { <dt>{row.label}</dt><dd>{row.value}</dd> })
                    .collect_view();
                view! {
                    <section>
                        <h3>{category.name}</h3>
                        <dl>{rows}</dl>
                    </section>
                }
            })
            .collect_view()
    };
    view! {
        <Show when=move || player.stats.get()>
            <div class="player-stats" role="dialog" aria-label=labels.playback_info.clone()>
                <div class="player-stats-head">
                    <strong>{labels.playback_info.clone()}</strong>
                    <button class="osd-button" type="button" title=labels.close.clone() aria-label=labels.close.clone()
                        on:click=move |_| player.stats.set(false)>"×"</button>
                </div>
                {body}
            </div>
        </Show>
    }
}

/// What the browser reports of the player's video now.
fn element_stats(player: Player) -> ElementStats {
    let Some(video) = player.video.get_untracked() else {
        return ElementStats::default();
    };
    let quality = video.get_video_playback_quality();
    let position = player.position.get_untracked();
    let ahead = player.buffered.with_untracked(|ranges| {
        ranges
            .iter()
            .find(|range| range.start <= position && position <= range.end)
            .map_or(0.0, |range| range.end - position)
    });
    ElementStats {
        width: video.video_width(),
        height: video.video_height(),
        dropped_frames: quality.dropped_video_frames(),
        corrupted_frames: quality.corrupted_video_frames(),
        buffered_seconds: ahead,
    }
}

/// Asks the server for this device's session and keeps its transcode.
async fn ask_session(player: Player, transcoding: RwSignal<Option<TranscodingAnswer>>) {
    let (api, device_id) = player
        .target
        .with_value(|target| (target.api.clone(), target.device_id.clone()));
    let path = format!("Sessions?deviceId={device_id}");
    if let Ok(sessions) = api.get_json::<Vec<SessionAnswer>>(&path).await {
        let info = sessions
            .into_iter()
            .find_map(|session| session.transcoding_info);
        transcoding.set(info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback_info::SourceFacts;

    fn labels() -> StatsLabels {
        StatsLabels {
            direct_playing: "Direct playing".to_owned(),
            remuxing: "Remuxing".to_owned(),
            transcoding: "Transcoding".to_owned(),
            direct_streaming: "Direct streaming".to_owned(),
            remuxing_info: "Remuxing Info".to_owned(),
            transcoding_info: "Transcoding Info".to_owned(),
            direct: "direct".to_owned(),
            seconds: "{0} s".to_owned(),
            reasons: BTreeMap::from([(
                "ContainerBitrateExceedsLimit".to_owned(),
                "Too fast".to_owned(),
            )]),
            ..StatsLabels::default()
        }
    }

    fn plan(method: PlayMethod) -> PlaybackPlan {
        PlaybackPlan {
            url: String::new(),
            play_method: method,
            is_hls: true,
            media_source_id: String::new(),
            play_session_id: String::new(),
            audio_stream_index: Some(1),
            subtitle_stream_index: None,
            streams: vec![
                StreamAnswer {
                    index: 0,
                    r#type: "Video".to_owned(),
                    codec: Some("hevc".to_owned()),
                    profile: Some("Main 10".to_owned()),
                    real_frame_rate: Some(24.0),
                    ..StreamAnswer::default()
                },
                StreamAnswer {
                    index: 1,
                    r#type: "Audio".to_owned(),
                    codec: Some("eac3".to_owned()),
                    channels: Some(6),
                    ..StreamAnswer::default()
                },
            ],
            fonts: Vec::new(),
            source: SourceFacts {
                container: Some("mkv".to_owned()),
                size: Some(3 * 1024 * 1024 * 1024),
                bitrate: Some(12_400_000),
            },
        }
    }

    fn values(categories: &[StatCategory]) -> Vec<String> {
        let mut values = Vec::new();
        for category in categories {
            values.push(format!("[{}]", category.name));
            for row in &category.rows {
                values.push(row.value.clone());
            }
        }
        values
    }

    #[test]
    fn a_transcode_lists_what_it_makes_and_why() {
        let info = TranscodingAnswer {
            video_codec: Some("h264".to_owned()),
            audio_codec: Some("aac".to_owned()),
            is_audio_direct: false,
            bitrate: Some(4_000_000),
            framerate: Some(48.0),
            completion_percentage: Some(12.34),
            transcode_reasons: vec!["ContainerBitrateExceedsLimit".to_owned()],
            ..TranscodingAnswer::default()
        };
        let shown = values(&categories(
            &plan(PlayMethod::Transcode),
            ElementStats::default(),
            Some(&info),
            &labels(),
        ));
        for expected in [
            "Transcoding",
            "[Transcoding Info]",
            "H264",
            "AAC",
            "4.0 Mbps",
            "12.3%",
            "48 fps (2.00×)",
            "Vulkan",
            "Too fast",
            "mkv",
            "3.0 GiB",
            "12.4 Mbps",
            "HEVC Main 10",
            "EAC3",
        ] {
            assert!(
                shown.iter().any(|value| value == expected),
                "{expected}: {shown:?}"
            );
        }
    }

    #[test]
    fn copied_streams_are_a_remux() {
        let info = TranscodingAnswer {
            video_codec: Some("hevc".to_owned()),
            audio_codec: Some("eac3".to_owned()),
            is_video_direct: true,
            is_audio_direct: true,
            hardware_acceleration_type: Some("none".to_owned()),
            ..TranscodingAnswer::default()
        };
        let shown = values(&categories(
            &plan(PlayMethod::Transcode),
            ElementStats::default(),
            Some(&info),
            &labels(),
        ));
        assert_eq!(shown[1], "Remuxing", "{shown:?}");
        assert!(shown.contains(&"[Remuxing Info]".to_owned()), "{shown:?}");
        assert!(shown.contains(&"HEVC (direct)".to_owned()), "{shown:?}");
        assert!(
            !shown.contains(&"Vulkan".to_owned()),
            "nothing encoded: {shown:?}"
        );
    }

    #[test]
    fn sizes_and_bitrates_read_as_jellyfin_web_writes_them() {
        assert_eq!(bitrate_text(320_000), "320 kbps");
        assert_eq!(bitrate_text(1_500_000), "1.5 Mbps");
        assert_eq!(size_text(512), "512.0 B");
        assert_eq!(size_text(1536 * 1024), "1.5 MiB");
    }
}
