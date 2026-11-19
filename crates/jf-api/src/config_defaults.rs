//! Jellyfin's configuration defaults, ported from the C# constructors and
//! property initializers (the OpenAPI spec carries none):
//! `MediaBrowser.Model/Configuration/ServerConfiguration.cs`,
//! `BaseApplicationConfiguration.cs`, `TrickplayOptions.cs` and
//! `MediaBrowser.Common/Net/NetworkConfiguration.cs`.

use std::thread;

use jf_model::generated::enums::ImageResolution;
use jf_model::generated::enums::ProcessPriorityClass;
use jf_model::generated::enums::TrickplayScanBehavior;
use jf_model::generated::objects::MetadataOptions;
use jf_model::generated::objects::NetworkConfiguration;
use jf_model::generated::objects::ServerConfiguration;
use jf_model::generated::objects::TrickplayOptions;

/// `NetworkConfiguration.DefaultHttpPort`.
pub const DEFAULT_HTTP_PORT: i32 = 8096;
/// `NetworkConfiguration.DefaultHttpsPort`.
pub const DEFAULT_HTTPS_PORT: i32 = 8920;

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

/// `new ServerConfiguration()`.
#[must_use]
pub fn server_configuration() -> ServerConfiguration {
    let processors = thread::available_parallelism().map_or(1, usize::from);
    ServerConfiguration {
        log_file_retention_days: 3,
        enable_metrics: false,
        enable_normalized_item_by_name_ids: true,
        quick_connect_available: true,
        enable_case_sensitive_item_ids: true,
        disable_live_tv_channel_user_data_name: true,
        preferred_metadata_language: "en".to_owned(),
        metadata_country_code: "US".to_owned(),
        sort_replace_characters: strings(&[".", "+", "%"]),
        sort_remove_characters: strings(&[",", "&", "-", "{", "}", "'"]),
        sort_remove_words: strings(&["the", "a", "an"]),
        min_resume_pct: 5,
        max_resume_pct: 90,
        min_resume_duration_seconds: 300,
        min_audiobook_resume: 5,
        max_audiobook_resume: 5,
        library_monitor_delay: 60,
        library_update_duration: 30,
        cache_size: i32::try_from(processors * 100).unwrap_or(i32::MAX),
        metadata_options: metadata_options(),
        skip_deserialization_for_basic_types: true,
        ui_culture: "en-US".to_owned(),
        display_specials_within_seasons: true,
        enable_external_content_in_suggestions: true,
        enable_slow_response_warning: true,
        slow_response_threshold_ms: 500,
        cors_hosts: strings(&["*"]),
        activity_log_retention_days: Some(30),
        allow_client_log_upload: true,
        chapter_image_resolution: ImageResolution::MatchSource,
        trickplay_options: trickplay_options(),
        enable_legacy_authorization: true,
        ..ServerConfiguration::default()
    }
}

/// The per-item-type metadata options from the `ServerConfiguration`
/// constructor.
fn metadata_options() -> Vec<MetadataOptions> {
    let options =
        |item_type: &str, disabled_fetchers: &[&str], disabled_images: &[&str]| MetadataOptions {
            item_type: Some(item_type.to_owned()),
            disabled_metadata_fetchers: Some(strings(disabled_fetchers)),
            disabled_image_fetchers: Some(strings(disabled_images)),
            disabled_metadata_savers: Some(Vec::new()),
            local_metadata_reader_order: Some(Vec::new()),
            metadata_fetcher_order: Some(Vec::new()),
            image_fetcher_order: Some(Vec::new()),
        };
    let omdb = ["The Open Movie Database"];
    let audio_db = ["TheAudioDB"];
    vec![
        options("Book", &[], &[]),
        options("Movie", &[], &[]),
        options("MusicVideo", &omdb, &omdb),
        options("Series", &[], &[]),
        options("MusicAlbum", &audio_db, &[]),
        options("MusicArtist", &audio_db, &[]),
        options("BoxSet", &[], &[]),
        options("Season", &[], &[]),
        options("Episode", &[], &[]),
    ]
}

/// `new TrickplayOptions()`.
fn trickplay_options() -> TrickplayOptions {
    TrickplayOptions {
        scan_behavior: TrickplayScanBehavior::NonBlocking,
        process_priority: ProcessPriorityClass::BelowNormal,
        interval: 10_000,
        width_resolutions: vec![320],
        tile_width: 10,
        tile_height: 10,
        qscale: 4,
        jpeg_quality: 90,
        process_threads: 1,
        ..TrickplayOptions::default()
    }
}

/// `new NetworkConfiguration()`.
#[must_use]
pub fn network_configuration() -> NetworkConfiguration {
    NetworkConfiguration {
        internal_http_port: DEFAULT_HTTP_PORT,
        internal_https_port: DEFAULT_HTTPS_PORT,
        public_http_port: DEFAULT_HTTP_PORT,
        public_https_port: DEFAULT_HTTPS_PORT,
        auto_discovery: true,
        enable_i_pv4: true,
        enable_remote_access: true,
        ignore_virtual_interfaces: true,
        virtual_interface_names: strings(&["veth"]),
        ..NetworkConfiguration::default()
    }
}

/// `NetworkConfiguration.BaseUrl`'s setter: blank is empty, otherwise one
/// leading `/` and no trailing `/`.
#[must_use]
pub fn normalize_base_url(value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    let mut url = if value.starts_with('/') {
        value.to_owned()
    } else {
        format!("/{value}")
    };
    if url.ends_with('/') {
        url.pop();
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_normalization_matches_the_setter() {
        assert_eq!(normalize_base_url(""), "");
        assert_eq!(normalize_base_url("  "), "");
        assert_eq!(normalize_base_url("jellyfin"), "/jellyfin");
        assert_eq!(normalize_base_url("/jellyfin/"), "/jellyfin");
        // Only one trailing slash is removed, as in C#.
        assert_eq!(normalize_base_url("/a//"), "/a/");
        assert_eq!(normalize_base_url("/"), "");
    }

    #[test]
    fn key_defaults() {
        let server = server_configuration();
        assert_eq!(server.cors_hosts, ["*"]);
        assert!(server.enable_case_sensitive_item_ids);
        assert!(!server.is_startup_wizard_completed);
        assert_eq!(server.metadata_options.len(), 9);
        let network = network_configuration();
        assert_eq!(network.internal_http_port, 8096);
        assert_eq!(network.base_url, "");
    }
}
