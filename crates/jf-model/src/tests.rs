//! Unit tests on generated string enums (two real spec enums) and on the
//! `JfGuid` / `JfDateTime` wire primitives.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::Error;
use crate::JfDateTime;
use crate::JfGuid;
use crate::generated::enums::{AudioSpatialFormat, BaseItemKind, CollectionType, MediaType};
use crate::generated::objects::{ActivityLogEntry, BaseItemDto};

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
fn guids_parse_all_forms_to_one_value() {
    let guid = "d972f042618c452da60e8b0e04b4b4a2"
        .parse::<JfGuid>()
        .unwrap();
    assert_eq!(
        "d972f042-618c-452d-a60e-8b0e04b4b4a2"
            .parse::<JfGuid>()
            .unwrap(),
        guid
    );
    assert_eq!(
        "{D972F042-618C-452D-A60E-8B0E04B4B4A2}"
            .parse::<JfGuid>()
            .unwrap(),
        guid
    );
    assert_eq!(
        "(d972f042-618c-452d-a60e-8b0e04b4b4a2)"
            .parse::<JfGuid>()
            .unwrap(),
        guid
    );
    assert_eq!(guid.to_string(), "d972f042618c452da60e8b0e04b4b4a2");
    assert!(!guid.is_nil());
    assert_eq!(
        guid.into_uuid(),
        Uuid::parse_str("d972f042-618c-452d-a60e-8b0e04b4b4a2").unwrap()
    );
}

#[test]
fn guid_serialize_and_null_and_empty() {
    let guid = "d972f042-618c-452d-a60e-8b0e04b4b4a2"
        .parse::<JfGuid>()
        .unwrap();
    assert_eq!(
        serde_json::to_string(&guid).unwrap(),
        "\"d972f042618c452da60e8b0e04b4b4a2\""
    );
    assert_eq!(serde_json::from_str::<JfGuid>("null").unwrap(), JfGuid::NIL);
    assert_eq!(
        serde_json::from_str::<Option<JfGuid>>("null").unwrap(),
        None
    );
    assert_eq!(
        serde_json::from_str::<JfGuid>("\"\"")
            .unwrap_err()
            .to_string(),
        "invalid guid \"\""
    );
}

#[test]
fn guid_item_id_vector() {
    // docs/wire-format.md: MD5 of the item key, read .NET-style.
    let md5 = [
        0xe3, 0xb0, 0x45, 0x22, 0xa3, 0xf6, 0x4a, 0xf8, 0xb3, 0x84, 0x68, 0xbd, 0xe2, 0x35, 0x0d,
        0x2e,
    ];
    let item_id = JfGuid::from_uuid(Uuid::from_bytes_le(md5));
    assert_eq!(item_id.to_string(), "2245b0e3f6a3f84ab38468bde2350d2e");
}

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

#[test]
fn datetime_serialize_ticks_format() {
    assert_eq!(
        serde_json::to_string(&JfDateTime::from(utc("2008-01-08T00:00:00Z"))).unwrap(),
        "\"2008-01-08T00:00:00.0000000Z\""
    );
    assert_eq!(
        serde_json::to_string(&JfDateTime::from(utc("2008-01-08T00:00:00.789Z"))).unwrap(),
        "\"2008-01-08T00:00:00.789Z\""
    );
    assert_eq!(
        serde_json::to_string(&JfDateTime::from(utc("2008-01-08T00:00:00.0004567Z"))).unwrap(),
        "\"2008-01-08T00:00:00.0004567Z\""
    );
    assert_eq!(
        serde_json::to_string(&JfDateTime::from(utc("2008-01-08T00:00:00.1234567Z"))).unwrap(),
        "\"2008-01-08T00:00:00.1234567Z\""
    );
    assert_eq!(
        serde_json::to_string(&JfDateTime::from(utc("2008-01-08T00:00:00.12Z"))).unwrap(),
        "\"2008-01-08T00:00:00.12Z\""
    );
}

#[test]
fn datetime_parse_variants() {
    assert_eq!(
        "2026-01-01T10:00:00".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2026-01-01T10:00:00Z"))
    );
    assert_eq!(
        "2026-01-01T10:00:00.12Z".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2026-01-01T10:00:00.12Z"))
    );
    assert_eq!(
        "2026-01-01T10:00:00.123456789Z"
            .parse::<JfDateTime>()
            .unwrap(),
        JfDateTime::from(utc("2026-01-01T10:00:00.123456789Z"))
    );
    assert_eq!(
        "2026-01-01T12:00:00+02:00".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2026-01-01T10:00:00Z"))
    );
    assert_eq!(
        serde_json::from_str::<JfDateTime>("\"2026-01-01T10:00:00\"").unwrap(),
        JfDateTime::from(utc("2026-01-01T10:00:00Z"))
    );
    assert_eq!(
        serde_json::from_str::<JfDateTime>("\"2026-13-01T10:00:00Z\"")
            .unwrap_err()
            .to_string(),
        "invalid date-time \"2026-13-01T10:00:00Z\""
    );
}

#[test]
fn formerly_lowercase_enum_value_serializes_verbatim() {
    // Spec value "unknown" is now variant `Unknown` (PascalCase).
    let collection = CollectionType::Unknown;
    assert_eq!(collection.as_str(), "unknown");
    assert_eq!(serde_json::to_string(&collection).unwrap(), "\"unknown\"");
    assert_eq!("UNKNOWN".parse::<CollectionType>().unwrap(), collection);
}

#[test]
fn object_struct_names_default_and_unknown_fields() {
    // `{}` deserializes to Default (struct-level `#[serde(default)]`).
    assert_eq!(
        serde_json::from_str::<ActivityLogEntry>("{}").unwrap(),
        ActivityLogEntry::default()
    );

    // Setting a nullable field: serialize keeps the exact JSON names and
    // omits `None` values.
    let entry = ActivityLogEntry {
        item_id: Some("abc".into()),
        name: "login".into(),
        ..Default::default()
    };
    let text = serde_json::to_string(&entry).unwrap();
    assert!(
        text.contains("\"ItemId\":\"abc\""),
        "missing ItemId: {text}"
    );
    assert!(text.contains("\"Name\":\"login\""), "missing Name: {text}");
    assert!(
        text.contains("\"Type\":"),
        "keyword field must rename to Type: {text}"
    );
    assert!(
        !text.contains("Overview"),
        "None overview must be omitted: {text}"
    );
    assert!(
        !text.contains("ShortOverview"),
        "None short_overview must be omitted: {text}"
    );
    assert!(
        !text.contains("UserPrimaryImageTag"),
        "None user_primary_image_tag must be omitted: {text}"
    );

    // Unknown fields are ignored (no `deny_unknown_fields`).
    let parsed: ActivityLogEntry =
        serde_json::from_str(r#"{"ItemId":"x","NotARealField":123}"#).unwrap();
    assert_eq!(parsed.item_id.as_deref(), Some("x"));
}

#[test]
fn nested_and_recursive_object_structs_round_trip() {
    let json = r#"{
        "Name": "Wolf and Best Clothes",
        "Id": "2245b0e3f6a3f84ab38468bde2350d2e",
        "Type": "Episode",
        "IndexNumber": 1,
        "PremiereDate": "2008-01-08T00:00:00.0000000Z",
        "Genres": ["Anime", "Drama"],
        "ProviderIds": {"Tvdb": "348910", "Sonarr": null},
        "UserData": {"PlaybackPositionTicks": 0, "PlayCount": 2, "IsFavorite": false, "Played": true, "Key": "k", "ItemId": "2245b0e3f6a3f84ab38468bde2350d2e"},
        "People": [{"Name": "Jun Fukuyama", "Role": "Kraft Lawrence", "Type": "Actor"}],
        "CurrentProgram": {"Name": "Inner", "Type": "Program"}
    }"#;
    let item: BaseItemDto = serde_json::from_str(json).unwrap();
    assert_eq!(item.r#type, BaseItemKind::Episode);
    assert_eq!(item.index_number, Some(1));
    assert_eq!(item.user_data.as_ref().map(|u| u.played), Some(true));
    assert_eq!(item.user_data.as_ref().map(|u| u.play_count), Some(2));
    assert_eq!(
        item.people.as_deref().map(|p| p[0].role.as_deref()),
        Some(Some("Kraft Lawrence"))
    );
    let inner = item.current_program.as_deref().unwrap();
    assert_eq!(inner.name.as_deref(), Some("Inner"));
    assert_eq!(inner.r#type, BaseItemKind::Program);
    assert_eq!(
        item.provider_ids.as_ref().and_then(|m| m.get("Sonarr")),
        Some(&None)
    );

    // Serialize → deserialize gives the same value; nulls are omitted.
    let out = serde_json::to_string(&item).unwrap();
    assert!(
        out.contains("\"PremiereDate\":\"2008-01-08T00:00:00.0000000Z\""),
        "{out}"
    );
    assert!(!out.contains("\"Overview\""), "{out}");
    let back: BaseItemDto = serde_json::from_str(&out).unwrap();
    assert_eq!(back, item);
}
