//! Unit tests on generated string enums (two real spec enums).

use core::str::FromStr;

use crate::Error;
use crate::generated::enums::{AudioSpatialFormat, MediaType};

#[test]
fn as_str_and_serialize_give_the_exact_spec_value() {
    assert_eq!(AudioSpatialFormat::None.as_str(), "None");
    assert_eq!(AudioSpatialFormat::DolbyAtmos.as_str(), "DolbyAtmos");
    assert_eq!(AudioSpatialFormat::DTSX.as_str(), "DTSX");
    assert_eq!(MediaType::Video.as_str(), "Video");
    assert_eq!(
        serde_json::to_string(&AudioSpatialFormat::DTSX).unwrap(),
        "\"DTSX\""
    );
    assert_eq!(format!("{}", MediaType::Book), "Book");
}

#[test]
fn from_str_accepts_other_casing() {
    assert_eq!(
        AudioSpatialFormat::from_str("dolbyatmos").unwrap(),
        AudioSpatialFormat::DolbyAtmos
    );
    assert_eq!(MediaType::from_str("PHOTO").unwrap(), MediaType::Photo);
    assert_eq!(
        AudioSpatialFormat::from_str("DtsX").unwrap(),
        AudioSpatialFormat::DTSX
    );
}

#[test]
fn unknown_value_is_an_error() {
    let err = AudioSpatialFormat::from_str("DTS").unwrap_err();
    assert_eq!(
        err,
        Error::UnknownVariant {
            type_name: "AudioSpatialFormat",
            value: "DTS".to_owned(),
        }
    );
    assert_eq!(
        err.to_string(),
        "unknown variant \"DTS\" for AudioSpatialFormat"
    );
}

#[test]
fn serde_json_round_trip() {
    let json = serde_json::to_string(&MediaType::Audio).unwrap();
    let back: MediaType = serde_json::from_str(&json).unwrap();
    assert_eq!(back, MediaType::Audio);
    assert_eq!(json, "\"Audio\"");
    assert!(serde_json::from_str::<AudioSpatialFormat>("\"NotASpatialFormat\"").is_err());
}
