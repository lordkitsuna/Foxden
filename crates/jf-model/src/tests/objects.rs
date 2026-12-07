//! Generated object structs: names, defaults, nesting, recursion.

use crate::generated::enums::BaseItemKind;
use crate::generated::objects::ActivityLogEntry;
use crate::generated::objects::BaseItemDto;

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
