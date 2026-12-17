//! `BrowserSettings`: the playback settings jellyfin-web 10.11.11 keeps in
//! the browser's local storage (`appSettings`, keys without a user id),
//! read by our players and written by the settings pages
//! (`LocalSettings`): `subtitleburnin`,
//! `alwaysBurnInSubtitleWhenTranscoding` and the streaming limits
//! (`maxbitrate-{Video|Audio}-{in network}` with
//! `enableautobitratebitrate-...`). Compiled on the server too, where it
//! is never asked.

use serde::Deserialize;

use crate::browser_api::BrowserApi;
use crate::profile_limits;
use crate::profile_limits::ProfileLimits;

/// jellyfin-web's video quality choices (bits per second), best first.
pub const VIDEO_QUALITIES: [u32; 14] = [
    120_000_000,
    80_000_000,
    60_000_000,
    40_000_000,
    20_000_000,
    15_000_000,
    10_000_000,
    8_000_000,
    6_000_000,
    4_000_000,
    3_000_000,
    1_500_000,
    720_000,
    420_000,
];

/// jellyfin-web's music quality choices, best first.
pub const AUDIO_QUALITIES: [u32; 9] = [
    2_000_000, 1_500_000, 1_000_000, 320_000, 256_000, 192_000, 128_000, 96_000, 64_000,
];

/// jellyfin-web's limit when a fixed one is chosen but unreadable.
const UNREADABLE_LIMIT: u32 = 1_500_000;

/// When the server burns subtitles in (jellyfin-web's `subtitleburnin`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SubtitleBurnIn {
    /// Picture formats and ASS/SSA the player cannot draw.
    #[default]
    Auto,
    OnlyImageFormats,
    /// ASS/SSA too.
    AllComplexFormats,
    /// Every format, text ones too.
    All,
}

impl SubtitleBurnIn {
    /// Every choice, in jellyfin-web's order.
    pub const ALL: [Self; 4] = [
        Self::Auto,
        Self::OnlyImageFormats,
        Self::AllComplexFormats,
        Self::All,
    ];

    /// The value jellyfin-web stores.
    pub fn as_stored(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::OnlyImageFormats => "onlyimageformats",
            Self::AllComplexFormats => "allcomplexformats",
            Self::All => "all",
        }
    }

    /// The label's string key (for the settings page).
    #[cfg(feature = "ssr")]
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::OnlyImageFormats => "OnlyImageFormats",
            Self::AllComplexFormats => "AllComplexFormats",
            Self::All => "All",
        }
    }

    /// The stored value's choice; anything else is "Auto".
    pub fn from_stored(value: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|choice| Some(choice.as_stored()) == value)
            .unwrap_or_default()
    }

    /// Whether ASS/SSA may be delivered apart, for our renderer.
    pub fn delivers_ass(self) -> bool {
        matches!(self, Self::Auto | Self::OnlyImageFormats)
    }

    /// Whether WebVTT may be delivered apart.
    pub fn delivers_text(self) -> bool {
        self != Self::All
    }
}

/// What the media plays as, in jellyfin-web's storage keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
}

impl MediaKind {
    fn as_key(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
        }
    }
}

/// One streaming limit: a kind of media in or out of the home network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualitySlot {
    pub media: MediaKind,
    pub in_network: bool,
}

impl QualitySlot {
    /// `Video-true`: how jellyfin-web names the slot in its keys.
    pub fn name(self) -> String {
        format!("{}-{}", self.media.as_key(), self.in_network)
    }

    /// The key saying whether the limit is "Auto".
    pub fn auto_key(self) -> String {
        format!("enableautobitratebitrate-{}", self.name())
    }

    /// The key holding the chosen limit.
    pub fn limit_key(self) -> String {
        format!("maxbitrate-{}", self.name())
    }

    /// The slot named `name` (`Video-true`).
    pub fn from_name(name: &str) -> Option<Self> {
        let (media, in_network) = name.split_once('-')?;
        let media = match media {
            "Video" => MediaKind::Video,
            "Audio" => MediaKind::Audio,
            _ => return None,
        };
        let in_network = match in_network {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        Some(Self { media, in_network })
    }

    /// The chosen limit, `None` for "Auto" (jellyfin-web's
    /// `enableAutomaticBitrateDetection` and `maxStreamingBitrate`; audio
    /// in the home network is always "Auto").
    pub fn chosen(self, auto: Option<&str>, limit: Option<&str>) -> Option<u32> {
        if self.media == MediaKind::Audio && self.in_network || auto != Some("false") {
            return None;
        }
        let limit = limit
            .and_then(|limit| limit.trim().parse::<u32>().ok())
            .filter(|limit| *limit > 0);
        Some(limit.unwrap_or(UNREADABLE_LIMIT))
    }

    /// The slot's choices, best first.
    pub fn qualities(self) -> &'static [u32] {
        match self.media {
            MediaKind::Video => &VIDEO_QUALITIES,
            MediaKind::Audio => &AUDIO_QUALITIES,
        }
    }
}

/// The choice shown for `limit`: the best one within it, else the lowest
/// (jellyfin-web's `getVideoQualityOptions`).
pub fn quality_choice(limit: u32, qualities: &[u32]) -> Option<u32> {
    qualities
        .iter()
        .copied()
        .find(|quality| *quality <= limit)
        .or_else(|| qualities.last().copied())
}

/// A quality's name, as jellyfin-web writes it ("1.5 Mbps", "720 kbps").
pub fn quality_name(bitrate: u32) -> String {
    if bitrate >= 1_000_000 {
        let tenths = bitrate / 100_000;
        if tenths.is_multiple_of(10) {
            format!("{} Mbps", tenths / 10)
        } else {
            format!("{}.{} Mbps", tenths / 10, tenths % 10)
        }
    } else {
        format!("{} kbps", bitrate / 1000)
    }
}

/// The settings that change what the players ask for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BrowserSettings {
    pub burn_in: SubtitleBurnIn,
    /// jellyfin-web's `alwaysBurnInSubtitleWhenTranscoding`.
    pub always_burn_in_when_transcoding: bool,
}

impl BrowserSettings {
    /// Reads them from local storage (defaults outside a browser).
    pub fn read() -> Self {
        Self {
            burn_in: SubtitleBurnIn::from_stored(stored("subtitleburnin").as_deref()),
            always_burn_in_when_transcoding: stored("alwaysBurnInSubtitleWhenTranscoding")
                .as_deref()
                == Some("true"),
        }
    }
}

/// The streaming limit chosen for `media` where the browser is (in the
/// server's home network or not, as `GET /System/Endpoint` says, asked
/// only when a fixed limit is chosen), or `None` for "Auto": the device
/// profile's limit (we run no bitrate test).
pub async fn chosen_limit(api: &BrowserApi, media: MediaKind) -> Option<u32> {
    let limit_in = |in_network: bool| {
        let slot = QualitySlot { media, in_network };
        slot.chosen(
            stored(&slot.auto_key()).as_deref(),
            stored(&slot.limit_key()).as_deref(),
        )
    };
    let (home, internet) = (limit_in(true), limit_in(false));
    if home.is_none() && internet.is_none() {
        return None;
    }
    if is_in_network(api).await? {
        home
    } else {
        internet
    }
}

/// Saves `limit` (`None`: "Auto") as the limit for `media` where the
/// browser is, as the player's quality menu does (jellyfin-web's
/// `setMaxStreamingBitrate`); false when that could not be told.
pub async fn choose_limit(api: &BrowserApi, media: MediaKind, limit: Option<u32>) -> bool {
    let Some(in_network) = is_in_network(api).await else {
        return false;
    };
    let Some(storage) = web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    else {
        return false;
    };
    let slot = QualitySlot { media, in_network };
    match limit {
        Some(limit) => {
            drop(storage.set_item(&slot.limit_key(), &limit.to_string()));
            drop(storage.set_item(&slot.auto_key(), "false"));
        }
        None => drop(storage.set_item(&slot.auto_key(), "true")),
    }
    true
}

/// Whether the browser is in the server's home network
/// (`GET /System/Endpoint`).
async fn is_in_network(api: &BrowserApi) -> Option<bool> {
    let endpoint: EndpointAnswer = api.get_json("System/Endpoint").await.ok()?;
    Some(endpoint.is_in_network)
}

/// The answer of `GET /System/Endpoint`, the field we read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EndpointAnswer {
    is_in_network: bool,
}

/// The user's limits on what the player asks for (`ProfileLimits`): the
/// channel limit under the signed-in user's key, the width limit
/// (jellyfin-web's "screen resolution": the screen's longer side, in
/// device pixels).
pub fn profile_limits() -> ProfileLimits {
    let user = user_id();
    ProfileLimits::from_stored(
        |key| {
            if key == profile_limits::AUDIO_CHANNELS_KEY {
                stored(&format!("{}-{key}", user.as_deref()?))
            } else {
                stored(key)
            }
        },
        screen_width,
    )
}

/// The signed-in user's id, as the app shell names it (`data-user`), for
/// settings jellyfin-web keeps per user.
pub fn user_id() -> Option<String> {
    web_sys::window()?
        .document()?
        .query_selector("main#content")
        .ok()
        .flatten()?
        .get_attribute("data-user")
        .filter(|id| !id.is_empty())
}

/// The screen's longer side in device pixels.
fn screen_width() -> Option<u32> {
    let window = web_sys::window()?;
    let screen = window.screen().ok()?;
    let longer = screen.width().ok()?.max(screen.height().ok()?);
    let pixels = f64::from(longer) * window.device_pixel_ratio();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a screen's size in pixels, positive and far below 2^32"
    )]
    let pixels = pixels.round() as u32;
    Some(pixels)
}

/// A setting jellyfin-web keeps per user (`{user id}-{name}`).
pub fn stored_for_user(user_id: &str, name: &str) -> Option<String> {
    stored(&format!("{user_id}-{name}"))
}

/// A local storage value.
fn stored(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()
        .flatten()?
        .get_item(key)
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burn_in_reads_jellyfin_webs_values() {
        assert_eq!(SubtitleBurnIn::from_stored(None), SubtitleBurnIn::Auto);
        assert_eq!(SubtitleBurnIn::from_stored(Some("")), SubtitleBurnIn::Auto);
        let complex = SubtitleBurnIn::from_stored(Some("allcomplexformats"));
        assert!(!complex.delivers_ass() && complex.delivers_text());
        let all = SubtitleBurnIn::from_stored(Some("all"));
        assert!(!all.delivers_ass() && !all.delivers_text());
        assert!(SubtitleBurnIn::from_stored(Some("onlyimageformats")).delivers_ass());
    }

    #[test]
    fn limits_are_read_as_jellyfin_web_reads_them() {
        let video_home = QualitySlot::from_name("Video-true").expect("a slot");
        assert_eq!(video_home.auto_key(), "enableautobitratebitrate-Video-true");
        assert_eq!(video_home.limit_key(), "maxbitrate-Video-true");
        assert_eq!(
            video_home.chosen(None, Some("8000000")),
            None,
            "auto by default"
        );
        assert_eq!(
            video_home.chosen(Some("false"), Some("8000000")),
            Some(8_000_000)
        );
        assert_eq!(video_home.chosen(Some("false"), None), Some(1_500_000));
        let music_home = QualitySlot {
            media: MediaKind::Audio,
            in_network: true,
        };
        assert_eq!(music_home.chosen(Some("false"), Some("128000")), None);
        assert_eq!(QualitySlot::from_name("Photo-true"), None);
    }

    #[test]
    fn choices_and_names_follow_jellyfin_web() {
        assert_eq!(quality_choice(9_000_000, &VIDEO_QUALITIES), Some(8_000_000));
        assert_eq!(quality_choice(100, &VIDEO_QUALITIES), Some(420_000));
        let names: Vec<String> = [120_000_000, 1_500_000, 720_000]
            .into_iter()
            .map(quality_name)
            .collect();
        assert_eq!(names, ["120 Mbps", "1.5 Mbps", "720 kbps"]);
    }
}
