//! `MediaSupport`: what the browser says it can play, asked the way
//! jellyfin-web's `browserDeviceProfile` asks (`canPlayType` on a video
//! element, `MediaSource.isTypeSupported` for HLS through our own loader).
//! Compiled on the server too (islands are), where it is never asked.

use web_sys::HtmlMediaElement;
use web_sys::MediaSource;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

/// The codecs and containers the browser plays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one answer per question asked of the browser"
)]
pub struct MediaSupport {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
    pub vp8: bool,
    pub vp9: bool,
    pub aac: bool,
    pub mp3: bool,
    pub opus: bool,
    pub flac: bool,
    pub vorbis: bool,
    pub ac3: bool,
    pub eac3: bool,
    /// Matroska (jellyfin-web's `testCanPlayMkv`).
    pub mkv: bool,
    /// HLS in the `<video>` element itself.
    pub native_hls: bool,
    /// fMP4 with H.264 and AAC through Media Source Extensions.
    pub mse_fmp4: bool,
    /// Switching between a file's audio tracks (`audioTracks`, not in
    /// Firefox: jellyfin-web's `canPlaySecondaryAudio`).
    pub secondary_audio: bool,
    /// ASS/SSA subtitles drawn by our renderer (ADR 0036): not when the
    /// viewer has jellyfin-web's `subtitleburnin` setting at `all` or
    /// `allcomplexformats`, nor after the renderer failed.
    pub ass_subtitles: bool,
}

impl MediaSupport {
    /// Asks the browser; nothing is supported where there is no document.
    pub fn detect() -> Self {
        let Some(video) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.create_element("video").ok())
            .and_then(|element| element.dyn_into::<HtmlMediaElement>().ok())
        else {
            return Self::default();
        };
        let can = |kind: &str| !matches!(video.can_play_type(kind).as_str(), "" | "no");
        let mse = |kind: &str| MediaSource::is_type_supported(kind);
        let firefox = web_sys::window()
            .and_then(|window| window.navigator().user_agent().ok())
            .is_some_and(|agent| agent.contains("Firefox"));
        let audio_tracks = Reflect::has(&video, &JsValue::from_str("audioTracks")).unwrap_or(false);
        Self {
            h264: can(r#"video/mp4; codecs="avc1.640029""#),
            hevc: can(r#"video/mp4; codecs="hvc1.1.6.L120.90""#)
                || can(r#"video/mp4; codecs="hev1.1.6.L120.90""#),
            av1: can(r#"video/mp4; codecs="av01.0.08M.08""#),
            vp8: can(r#"video/webm; codecs="vp8""#),
            vp9: can(r#"video/webm; codecs="vp9""#),
            aac: can(r#"video/mp4; codecs="avc1.640029, mp4a.40.2""#),
            mp3: can(r#"video/mp4; codecs="avc1.640029, mp4a.69""#)
                || can(r#"video/mp4; codecs="avc1.640029, mp3""#),
            opus: can(r#"audio/mp4; codecs="opus""#),
            flac: can(r#"audio/mp4; codecs="flac""#),
            vorbis: can(r#"audio/webm; codecs="vorbis""#),
            ac3: can(r#"audio/mp4; codecs="ac-3""#),
            eac3: can(r#"audio/mp4; codecs="ec-3""#),
            mkv: can("video/x-matroska") || can("video/mkv"),
            native_hls: can("application/x-mpegURL") || can("application/vnd.apple.mpegURL"),
            mse_fmp4: mse(r#"video/mp4; codecs="avc1.640029, mp4a.40.2""#),
            secondary_audio: audio_tracks && !firefox,
            ass_subtitles: !burns_in_ass(),
        }
    }
}

/// Whether the viewer asks for ASS/SSA to be burned in (jellyfin-web's
/// `subtitleburnin` in local storage).
fn burns_in_ass() -> bool {
    let setting = web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item("subtitleburnin").ok().flatten());
    matches!(setting.as_deref(), Some("all" | "allcomplexformats"))
}
