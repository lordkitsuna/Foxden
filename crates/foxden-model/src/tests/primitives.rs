//! `JfGuid` / `JfDateTime` wire primitives.

use chrono::DateTime;
use chrono::Utc;
use uuid::Uuid;

use crate::JfDateTime;
use crate::JfGuid;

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
        "2024-05-13".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2024-05-13T00:00:00Z")),
        "a date alone, as jellyfin-web's metadata editor sends it"
    );
    assert_eq!(
        "2024-05-13T10:30".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2024-05-13T10:30:00Z")),
        "no seconds"
    );
    assert_eq!(
        "2024-05-13T10:30Z".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2024-05-13T10:30:00Z"))
    );
    assert_eq!(
        "2024-05-13T12:30+02:00".parse::<JfDateTime>().unwrap(),
        JfDateTime::from(utc("2024-05-13T10:30:00Z"))
    );
    assert!("2024-05".parse::<JfDateTime>().is_err(), "no day");
    assert!("2024-05-13T10".parse::<JfDateTime>().is_err(), "no minutes");
    assert_eq!(
        serde_json::from_str::<JfDateTime>("\"2026-13-01T10:00:00Z\"")
            .unwrap_err()
            .to_string(),
        "invalid date-time \"2026-13-01T10:00:00Z\""
    );
}

#[test]
fn datetime_default_is_dotnet_default_and_round_trips() {
    let written = serde_json::to_string(&JfDateTime::default()).unwrap();
    assert_eq!(written, "\"0001-01-01T00:00:00.0000000Z\"");
    assert_eq!(
        serde_json::from_str::<JfDateTime>(&written).unwrap(),
        JfDateTime::default()
    );
}
