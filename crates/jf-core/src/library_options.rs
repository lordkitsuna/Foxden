//! `LibraryOptions`: a library's settings (Jellyfin
//! `MediaBrowser.Model/Configuration/LibraryOptions.cs`), with the
//! constructor's defaults. Serialized with Jellyfin's property names; a
//! missing property takes its default.

use serde::Deserialize;
use serde::Serialize;

use crate::ImageType;
use crate::name_enum::name_enum;

name_enum! {
    /// Which embedded subtitles a library uses.
    pub enum EmbeddedSubtitleOptions {
        AllowAll,
        AllowText,
        AllowImage,
        AllowNone,
    }
}

/// The LRCLIB lyrics provider's name, as Jellyfin's LRCLIB plugin calls
/// it (ADR 0067).
pub const LRCLIB_LYRICS: &str = "LrcLib Lyrics";

/// A media folder of a library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaPathInfo {
    pub path: String,
}

impl MediaPathInfo {
    /// The folder at `path`.
    #[must_use]
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_owned(),
        }
    }
}

/// Image download limits for one image type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImageOption {
    #[serde(rename = "Type")]
    pub image_type: ImageType,
    pub limit: i32,
    pub min_width: i32,
}

impl Default for ImageOption {
    /// `new ImageOption()`: a limit of one primary image.
    fn default() -> Self {
        Self {
            image_type: ImageType::Primary,
            limit: 1,
            min_width: 0,
        }
    }
}

/// Provider choices for one item type (`Movie`, `Series`, ...).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TypeOptions {
    #[serde(rename = "Type")]
    pub item_type: String,
    pub metadata_fetchers: Vec<String>,
    pub metadata_fetcher_order: Vec<String>,
    pub image_fetchers: Vec<String>,
    pub image_fetcher_order: Vec<String>,
    pub image_options: Vec<ImageOption>,
}

/// A library's settings.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's settings object, one switch per option"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LibraryOptions {
    pub enabled: bool,
    pub enable_photos: bool,
    pub enable_realtime_monitor: bool,
    #[serde(rename = "EnableLUFSScan")]
    pub enable_lufs_scan: bool,
    pub enable_chapter_image_extraction: bool,
    pub extract_chapter_images_during_library_scan: bool,
    pub enable_trickplay_image_extraction: bool,
    pub extract_trickplay_images_during_library_scan: bool,
    pub path_infos: Vec<MediaPathInfo>,
    pub save_local_metadata: bool,
    /// Obsolete in Jellyfin (remote providers are chosen per type), kept
    /// for clients that still send it.
    pub enable_internet_providers: bool,
    pub enable_automatic_series_grouping: bool,
    pub enable_embedded_titles: bool,
    pub enable_embedded_extras_titles: bool,
    pub enable_embedded_episode_infos: bool,
    pub automatic_refresh_interval_days: i32,
    pub preferred_metadata_language: Option<String>,
    pub metadata_country_code: Option<String>,
    pub season_zero_display_name: String,
    pub metadata_savers: Option<Vec<String>>,
    pub disabled_local_metadata_readers: Vec<String>,
    pub local_metadata_reader_order: Option<Vec<String>>,
    pub disabled_subtitle_fetchers: Vec<String>,
    pub subtitle_fetcher_order: Vec<String>,
    pub disabled_media_segment_providers: Vec<String>,
    pub media_segment_provider_order: Vec<String>,
    pub skip_subtitles_if_embedded_subtitles_present: bool,
    pub skip_subtitles_if_audio_track_matches: bool,
    pub subtitle_download_languages: Option<Vec<String>>,
    pub require_perfect_subtitle_match: bool,
    pub save_subtitles_with_media: bool,
    pub save_lyrics_with_media: bool,
    pub save_trickplay_with_media: bool,
    pub disabled_lyric_fetchers: Vec<String>,
    pub lyric_fetcher_order: Vec<String>,
    pub prefer_nonstandard_artists_tag: bool,
    pub use_custom_tag_delimiters: bool,
    pub custom_tag_delimiters: Vec<String>,
    pub delimiter_whitelist: Vec<String>,
    pub automatically_add_to_collection: bool,
    pub allow_embedded_subtitles: EmbeddedSubtitleOptions,
    pub type_options: Vec<TypeOptions>,
}

impl Default for LibraryOptions {
    /// `new LibraryOptions()`.
    fn default() -> Self {
        Self {
            enabled: true,
            enable_photos: true,
            enable_realtime_monitor: false,
            enable_lufs_scan: false,
            enable_chapter_image_extraction: false,
            extract_chapter_images_during_library_scan: false,
            enable_trickplay_image_extraction: false,
            extract_trickplay_images_during_library_scan: false,
            path_infos: Vec::new(),
            save_local_metadata: false,
            enable_internet_providers: false,
            enable_automatic_series_grouping: true,
            enable_embedded_titles: false,
            enable_embedded_extras_titles: false,
            enable_embedded_episode_infos: false,
            automatic_refresh_interval_days: 0,
            preferred_metadata_language: None,
            metadata_country_code: None,
            season_zero_display_name: "Specials".to_owned(),
            metadata_savers: None,
            disabled_local_metadata_readers: Vec::new(),
            local_metadata_reader_order: None,
            disabled_subtitle_fetchers: Vec::new(),
            subtitle_fetcher_order: Vec::new(),
            disabled_media_segment_providers: Vec::new(),
            media_segment_provider_order: Vec::new(),
            skip_subtitles_if_embedded_subtitles_present: false,
            skip_subtitles_if_audio_track_matches: true,
            subtitle_download_languages: None,
            require_perfect_subtitle_match: true,
            save_subtitles_with_media: true,
            save_lyrics_with_media: false,
            save_trickplay_with_media: false,
            // LRCLIB is opt-in (ADR 0067).
            disabled_lyric_fetchers: vec![LRCLIB_LYRICS.to_owned()],
            lyric_fetcher_order: Vec::new(),
            prefer_nonstandard_artists_tag: false,
            use_custom_tag_delimiters: false,
            custom_tag_delimiters: ["/", "|", ";", "\\"].map(str::to_owned).to_vec(),
            delimiter_whitelist: Vec::new(),
            automatically_add_to_collection: false,
            allow_embedded_subtitles: EmbeddedSubtitleOptions::AllowAll,
            type_options: Vec::new(),
        }
    }
}

impl LibraryOptions {
    /// `GetTypeOptions`: the options for `item_type` (case ignored).
    #[must_use]
    pub fn type_options(&self, item_type: &str) -> Option<&TypeOptions> {
        self.type_options
            .iter()
            .find(|options| options.item_type.eq_ignore_ascii_case(item_type))
    }
}
