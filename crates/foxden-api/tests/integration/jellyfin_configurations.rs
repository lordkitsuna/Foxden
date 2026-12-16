//! P18.2: a Jellyfin 10.11.11 installation's configuration XML (the
//! importer fixture, `testdata/jellyfin-10.11`) imported into our TOML
//! files.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_api::ConfigStore;
use foxden_api::JellyfinConfiguration;
use foxden_model::generated::objects::EncodingOptions;
use foxden_model::generated::objects::NetworkConfiguration;
use foxden_model::generated::objects::ServerConfiguration;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn fixture_config() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/jellyfin-10.11/program-data/config")
}

#[test]
fn the_fixture_configuration_is_imported() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let store = ConfigStore::open(temp.path()).expect("a store");
    let report = JellyfinConfiguration::import(&fixture_config(), &store).expect("imports");
    assert_eq!(
        report.imported,
        ["system.xml", "network.xml", "encoding.xml"]
    );
    assert!(
        report
            .left_out
            .iter()
            .any(|line| line.starts_with("database.xml")),
        "{report:?}"
    );
    assert_eq!(report.reset, ["encoding.xml: EncoderAppPath"], "{report:?}");

    let server = store.server();
    assert!(server.is_startup_wizard_completed, "the wizard ran");
    assert_eq!(server.ui_culture, "en-US");
    assert_eq!(server.preferred_metadata_language, "en");
    let encoding: EncodingOptions = store
        .named("encoding", &foxden_api::config_defaults::encoding_options())
        .expect("the encoding file");
    assert_eq!(
        encoding.vaapi_device.as_deref(),
        Some("/dev/dri/renderD128")
    );
    assert_eq!(encoding.down_mix_audio_boost, 2.0);
    assert_eq!(
        encoding.encoder_app_path_display, None,
        "found by this server"
    );

    // A reopened store reads what was saved.
    let reopened = ConfigStore::open(temp.path()).expect("reopens");
    assert!(reopened.server().is_startup_wizard_completed, "saved");
}

/// The names of the root's child elements that `T` does not keep (a
/// nil is `None`, which is not written).
fn unread_elements<T: DeserializeOwned + Serialize>(file: &str) -> Vec<String> {
    let text = fs::read_to_string(fixture_config().join(file)).expect("read");
    let value: T = foxden_library::metadata::from_xml(&text).expect("parses");
    let json = serde_json::to_value(&value).expect("serializes");
    let roots = foxden_library::metadata::parse_roots(&text);
    let mut unread = Vec::new();
    for element in roots[0].elements() {
        let nil = element.attribute("xsi:nil") == Some("true");
        if !nil && json.get(&element.name).is_none() {
            unread.push(element.name.clone());
        }
    }
    unread
}

#[test]
fn every_setting_in_the_files_has_a_field() {
    assert_eq!(
        unread_elements::<ServerConfiguration>("system.xml"),
        Vec::<String>::new()
    );
    assert_eq!(
        unread_elements::<NetworkConfiguration>("network.xml"),
        Vec::<String>::new()
    );
    assert_eq!(
        unread_elements::<EncodingOptions>("encoding.xml"),
        Vec::<String>::new()
    );
}
