//! "Media info" (`/web/item/{id}/mediainfo`), as jellyfin-web's
//! `itemMediaInfo` dialog: each version's name, container, path (for
//! administrators) and size, then its streams in jellyfin-web's order
//! (`sortTracks`: embedded before external, forced and default first,
//! then by index), data streams left out, each with the facts the dialog
//! lists for its type. A page of its own where jellyfin-web opens a
//! dialog; its copy buttons are left out (the text can be selected).

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use foxden_model::generated::enums::MediaStreamType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::MediaSourceInfo;
use foxden_model::generated::objects::MediaStream;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// One labelled fact.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fact {
    label: String,
    value: String,
}

impl Fact {
    fn new(label: impl Into<String>, value: impl ToString) -> Self {
        Self {
            label: label.into(),
            value: value.to_string(),
        }
    }
}

/// `GET /web/item/{id}/mediainfo`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let item: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let text = caller.translations();
    let title = item.name.clone().unwrap_or_default();
    let heading = title.clone();
    let administrator = shell.is_administrator;
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let back = format!("web/item/{id}");
        let sources = item
            .media_sources
            .unwrap_or_default()
            .into_iter()
            .map(|source| source_view(source, administrator, text))
            .collect_view();
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("MoreMediaInfo")}": "{heading}</h1>
                <p><a href=back>{text.get("ButtonBack")}</a></p>
                <div class="media-info">{sources}</div>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// One version: its facts, then its streams.
fn source_view(source: MediaSourceInfo, administrator: bool, text: Translations) -> AnyView {
    let mut facts = Vec::new();
    if let Some(container) = source.container.as_ref().filter(|value| !value.is_empty()) {
        facts.push(Fact::new(text.get("MediaInfoContainer"), container));
    }
    if administrator && let Some(path) = source.path.as_ref().filter(|value| !value.is_empty()) {
        facts.push(Fact::new(text.get("MediaInfoPath"), path));
    }
    if let Some(size) = source.size.filter(|size| *size > 0) {
        facts.push(Fact::new(text.get("MediaInfoSize"), readable_size(size)));
    }
    let timestamp = source
        .timestamp
        .map(|timestamp| timestamp.as_str().to_owned());
    let mut streams = source.media_streams.unwrap_or_default();
    streams.retain(|stream| stream.r#type != MediaStreamType::Data);
    streams.sort_by_key(|stream| {
        (
            stream.is_external,
            !stream.is_forced,
            !stream.is_default,
            stream.index,
        )
    });
    let streams = streams
        .iter()
        .map(|stream| {
            let facts = stream_facts(stream, timestamp.as_deref(), text);
            view! {
                <section class="media-stream">
                    <h3>{text.get(type_key(stream.r#type))}</h3>
                    {fact_list(facts)}
                </section>
            }
        })
        .collect_view();
    view! {
        <section class="media-source">
            {source.name.map(|name| view! { <h2>{name}</h2> })}
            {fact_list(facts)}
            {streams}
        </section>
    }
    .into_any()
}

fn fact_list(facts: Vec<Fact>) -> impl IntoView {
    let rows = facts
        .into_iter()
        .map(|fact| view! { <dt>{fact.label}</dt><dd dir="auto">{fact.value}</dd> })
        .collect_view();
    view! { <dl class="media-facts">{rows}</dl> }
}

/// The heading key of a stream type.
fn type_key(kind: MediaStreamType) -> &'static str {
    match kind {
        MediaStreamType::Audio => "Audio",
        MediaStreamType::Video => "Video",
        MediaStreamType::Subtitle => "Subtitle",
        MediaStreamType::EmbeddedImage => "Image",
        MediaStreamType::Data => "Data",
        MediaStreamType::Lyric => "Lyric",
    }
}

/// The facts `getMediaSourceHtml` lists for `stream`, in its order;
/// `timestamp` is its version's transport stream timestamp.
fn stream_facts(stream: &MediaStream, timestamp: Option<&str>, text: Translations) -> Vec<Fact> {
    let video = stream.r#type == MediaStreamType::Video;
    let yes_no = |value: bool| text.get(if value { "Yes" } else { "No" });
    let mut facts = Vec::new();
    let mut text_fact = |key: &'static str, value: Option<&String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            facts.push(Fact::new(text.get(key), value));
        }
    };
    text_fact("MediaInfoTitle", stream.display_title.as_ref());
    if !video {
        text_fact("MediaInfoLanguage", stream.language.as_ref());
    }
    let codec = stream.codec.as_ref().map(|codec| codec.to_uppercase());
    text_fact("MediaInfoCodec", codec.as_ref());
    text_fact("MediaInfoCodecTag", stream.codec_tag.as_ref());
    if let Some(avc) = stream.is_avc {
        facts.push(Fact::new("AVC", yes_no(avc)));
    }
    if let Some(profile) = stream.profile.as_ref().filter(|value| !value.is_empty()) {
        facts.push(Fact::new(text.get("MediaInfoProfile"), profile));
    }
    if let Some(level) = stream.level.filter(|level| *level > 0.0) {
        facts.push(Fact::new(text.get("MediaInfoLevel"), level));
    }
    if stream.width.is_some() || stream.height.is_some() {
        let resolution = format!(
            "{}x{}",
            stream.width.unwrap_or(0),
            stream.height.unwrap_or(0)
        );
        facts.push(Fact::new(text.get("MediaInfoResolution"), resolution));
    }
    if stream.codec.as_deref() != Some("mjpeg")
        && let Some(ratio) = stream
            .aspect_ratio
            .as_ref()
            .filter(|value| !value.is_empty())
    {
        facts.push(Fact::new(text.get("MediaInfoAspectRatio"), ratio));
    }
    if video {
        if let Some(anamorphic) = stream.is_anamorphic {
            facts.push(Fact::new(
                text.get("MediaInfoAnamorphic"),
                yes_no(anamorphic),
            ));
        }
        facts.push(Fact::new(
            text.get("MediaInfoInterlaced"),
            yes_no(stream.is_interlaced),
        ));
        let rate = stream
            .average_frame_rate
            .or(stream.real_frame_rate)
            .filter(|rate| *rate > 0.0);
        if let Some(rate) = rate {
            facts.push(Fact::new(text.get("MediaInfoFramerate"), rate));
        }
    }
    if let Some(layout) = stream
        .channel_layout
        .as_ref()
        .filter(|value| !value.is_empty())
    {
        facts.push(Fact::new(text.get("MediaInfoLayout"), layout));
    }
    let positive = |value: Option<i32>| value.filter(|value| *value > 0);
    if let Some(channels) = positive(stream.channels) {
        facts.push(Fact::new(
            text.get("MediaInfoChannels"),
            format!("{channels} ch"),
        ));
    }
    if let Some(bit_rate) = positive(stream.bit_rate) {
        let kilobits = bit_rate / 1000;
        facts.push(Fact::new(
            text.get("MediaInfoBitrate"),
            format!("{kilobits} kbps"),
        ));
    }
    if let Some(rate) = positive(stream.sample_rate) {
        facts.push(Fact::new(
            text.get("MediaInfoSampleRate"),
            format!("{rate} Hz"),
        ));
    }
    if let Some(depth) = positive(stream.bit_depth) {
        facts.push(Fact::new(
            text.get("MediaInfoBitDepth"),
            format!("{depth} bit"),
        ));
    }
    if video {
        facts.push(Fact::new(
            text.get("MediaInfoVideoRange"),
            stream.video_range.as_str(),
        ));
        facts.push(Fact::new(
            text.get("MediaInfoVideoRangeType"),
            stream.video_range_type.as_str(),
        ));
    }
    if let Some(title) = stream
        .video_do_vi_title
        .as_ref()
        .filter(|value| !value.is_empty())
    {
        facts.push(Fact::new(text.get("MediaInfoDoViTitle"), title));
        for (key, value) in [
            ("MediaInfoDvVersionMajor", stream.dv_version_major),
            ("MediaInfoDvVersionMinor", stream.dv_version_minor),
            ("MediaInfoDvProfile", stream.dv_profile),
            ("MediaInfoDvLevel", stream.dv_level),
            ("MediaInfoRpuPresentFlag", stream.rpu_present_flag),
            ("MediaInfoElPresentFlag", stream.el_present_flag),
            ("MediaInfoBlPresentFlag", stream.bl_present_flag),
            (
                "MediaInfoDvBlSignalCompatibilityId",
                stream.dv_bl_signal_compatibility_id,
            ),
        ] {
            if let Some(value) = value {
                facts.push(Fact::new(text.get(key), value));
            }
        }
    }
    let mut text_fact = |key: &'static str, value: Option<&String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            facts.push(Fact::new(text.get(key), value));
        }
    };
    text_fact("MediaInfoColorSpace", stream.color_space.as_ref());
    text_fact("MediaInfoColorTransfer", stream.color_transfer.as_ref());
    text_fact("MediaInfoColorPrimaries", stream.color_primaries.as_ref());
    text_fact("MediaInfoPixelFormat", stream.pixel_format.as_ref());
    if let Some(frames) = positive(stream.ref_frames) {
        facts.push(Fact::new(text.get("MediaInfoRefFrames"), frames));
    }
    if video && let Some(rotation) = stream.rotation.filter(|rotation| *rotation != 0) {
        facts.push(Fact::new(text.get("MediaInfoRotation"), rotation));
    }
    if let Some(size) = stream
        .nal_length_size
        .as_ref()
        .filter(|value| !value.is_empty())
    {
        facts.push(Fact::new("NAL", size));
    }
    if matches!(
        stream.r#type,
        MediaStreamType::Subtitle | MediaStreamType::Audio
    ) {
        facts.push(Fact::new(
            text.get("MediaInfoDefault"),
            yes_no(stream.is_default),
        ));
        facts.push(Fact::new(
            text.get("MediaInfoForced"),
            yes_no(stream.is_forced),
        ));
        facts.push(Fact::new(
            text.get("MediaInfoExternal"),
            yes_no(stream.is_external),
        ));
    }
    if video && let Some(timestamp) = timestamp {
        facts.push(Fact::new(text.get("MediaInfoTimestamp"), timestamp));
    }
    facts
}

/// A size as jellyfin-web's `getReadableSize` writes it: one decimal,
/// in the largest binary unit below it ("1.4 GiB").
fn readable_size(bytes: i64) -> String {
    const UNITS: [&str; 8] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB", "ZiB", "YiB"];
    #[expect(
        clippy::cast_precision_loss,
        reason = "one decimal is shown; file sizes are far below 2^52"
    )]
    let mut value = bytes as f64;
    let mut unit = None;
    while value >= 1024.0 && unit.is_none_or(|index| index + 1 < UNITS.len()) {
        value /= 1024.0;
        unit = Some(unit.map_or(0, |index| index + 1));
    }
    match unit {
        Some(index) => format!("{value:.1} {}", UNITS[index]),
        None => format!("{value:.1} Bytes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxden_model::generated::enums::VideoRange;

    fn labels(facts: &[Fact]) -> Vec<&str> {
        facts.iter().map(|fact| fact.label.as_str()).collect()
    }

    #[test]
    fn streams_list_their_types_facts() {
        let text = Translations::choose(None, None);
        let audio = MediaStream {
            r#type: MediaStreamType::Audio,
            codec: Some("aac".to_owned()),
            language: Some("jpn".to_owned()),
            channels: Some(2),
            bit_rate: Some(192_500),
            is_default: true,
            ..MediaStream::default()
        };
        let facts = stream_facts(&audio, None, text);
        assert!(facts.contains(&Fact::new("Codec", "AAC")), "{facts:?}");
        assert!(facts.contains(&Fact::new("Bitrate", "192 kbps")));
        assert!(facts.contains(&Fact::new("Default", "Yes")));
        assert!(!labels(&facts).contains(&"Interlaced"), "video only");
        let video = MediaStream {
            r#type: MediaStreamType::Video,
            language: Some("und".to_owned()),
            width: Some(1920),
            height: Some(1080),
            video_range: VideoRange::SDR,
            ..MediaStream::default()
        };
        let facts = stream_facts(&video, Some("None"), text);
        assert!(facts.contains(&Fact::new("Resolution", "1920x1080")));
        assert!(
            facts.contains(&Fact::new("Video range", "SDR")),
            "{facts:?}"
        );
        assert!(!labels(&facts).contains(&"Language"), "{facts:?}");
        assert!(!labels(&facts).contains(&"Default"));
    }

    #[test]
    fn sizes_read_like_jellyfin_web() {
        assert_eq!(readable_size(512), "512.0 Bytes");
        assert_eq!(readable_size(1536), "1.5 KiB");
        assert_eq!(readable_size(1_503_238_554), "1.4 GiB");
    }
}
