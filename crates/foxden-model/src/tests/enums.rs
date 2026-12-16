//! Generated string enums: exact wire values, case-insensitive parsing.

use crate::Error;
use crate::generated::enums::AudioSpatialFormat;
use crate::generated::enums::CollectionType;
use crate::generated::enums::MediaType;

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
        "dolbyatmos".parse::<AudioSpatialFormat>().unwrap(),
        AudioSpatialFormat::DolbyAtmos
    );
    assert_eq!("PHOTO".parse::<MediaType>().unwrap(), MediaType::Photo);
    assert_eq!(
        "DtsX".parse::<AudioSpatialFormat>().unwrap(),
        AudioSpatialFormat::DTSX
    );
}

#[test]
fn unknown_value_is_an_error() {
    let err = "DTS".parse::<AudioSpatialFormat>().unwrap_err();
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

#[test]
fn formerly_lowercase_enum_value_serializes_verbatim() {
    // Spec value "unknown" is now variant `Unknown` (PascalCase).
    let collection = CollectionType::Unknown;
    assert_eq!(collection.as_str(), "unknown");
    assert_eq!(serde_json::to_string(&collection).unwrap(), "\"unknown\"");
    assert_eq!("UNKNOWN".parse::<CollectionType>().unwrap(), collection);
}
