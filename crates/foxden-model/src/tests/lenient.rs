//! `lenient::from_slice`: request bodies read with the server's rules.

use crate::generated::enums::ProfileConditionType;
use crate::generated::enums::ProfileConditionValue;
use crate::generated::objects::AccessSchedule;
use crate::generated::objects::ActivityLogEntry;
use crate::generated::objects::BaseItemDto;
use crate::generated::objects::GroupUpdate;
use crate::generated::objects::SyncPlayGroupJoinedUpdate;
use crate::generated::objects::TranscodingProfile;
use crate::lenient;

#[test]
fn property_names_match_case_insensitively_and_last_wins() {
    let entry: ActivityLogEntry =
        lenient::from_slice(br#"{"itemid":"x","NAME":"first","Name":"second"}"#).unwrap();
    assert_eq!(entry.item_id.as_deref(), Some("x"));
    assert_eq!(entry.name, "second");
    // The strict serde path still needs exact names.
    let strict: ActivityLogEntry = serde_json::from_str(r#"{"itemid":"x"}"#).unwrap();
    assert_eq!(strict.item_id, None);
}

#[test]
fn numbers_read_from_strings() {
    let entry: ActivityLogEntry = lenient::from_slice(br#"{"Id":"42"}"#).unwrap();
    assert_eq!(entry.id, 42);
    let item: BaseItemDto = lenient::from_slice(br#"{"IndexNumber":"3"}"#).unwrap();
    assert_eq!(item.index_number, Some(3));
    let schedule: AccessSchedule =
        lenient::from_slice(br#"{"EndHour":"1.5","StartHour":2}"#).unwrap();
    assert!(
        (schedule.end_hour - 1.5).abs() < f64::EPSILON,
        "{schedule:?}"
    );
    for bad in [
        r#"{"EndHour":"NaN"}"#,
        r#"{"EndHour":" 3"}"#,
        r#"{"EndHour":""}"#,
    ] {
        let result = lenient::from_slice::<AccessSchedule>(bad.as_bytes());
        assert!(result.is_err(), "{bad} should fail: {result:?}");
    }
    for bad in [r#"{"Id":"x"}"#, r#"{"Id":" 4"}"#, r#"{"Id":"1.5"}"#] {
        let result = lenient::from_slice::<ActivityLogEntry>(bad.as_bytes());
        assert!(result.is_err(), "{bad} should fail: {result:?}");
    }
}

#[test]
fn scalars_read_into_strings() {
    let entry: ActivityLogEntry = lenient::from_slice(br#"{"Name":5,"Type":true}"#).unwrap();
    assert_eq!(entry.name, "5");
    assert_eq!(entry.r#type, "true");
}

#[test]
fn null_reads_as_empty_for_non_nullable_reference_types() {
    let profile: TranscodingProfile =
        lenient::from_slice(br#"{"Conditions":null,"Container":null}"#).unwrap();
    assert!(profile.conditions.is_empty());
    assert_eq!(profile.container, "");
    let update: SyncPlayGroupJoinedUpdate = lenient::from_slice(br#"{"Data":null}"#).unwrap();
    assert_eq!(update.data, SyncPlayGroupJoinedUpdate::default().data);
}

#[test]
fn nested_structs_and_arrays_stay_lenient_and_map_keys_keep_case() {
    let profile: TranscodingProfile = lenient::from_slice(
        br#"{"conditions":[{"CONDITION":"equals","property":"Width","isrequired":true,"value":5}]}"#,
    )
    .unwrap();
    let condition = &profile.conditions[0];
    assert_eq!(condition.condition, ProfileConditionType::Equals);
    assert_eq!(condition.property, ProfileConditionValue::Width);
    assert!(condition.is_required);
    assert_eq!(condition.value.as_deref(), Some("5"));

    let item: BaseItemDto = lenient::from_slice(br#"{"providerIds":{"tvdb":"1"}}"#).unwrap();
    let ids = item.provider_ids.unwrap();
    assert_eq!(ids.get("tvdb"), Some(&Some("1".to_owned())));
}

#[test]
fn one_of_variants_read_leniently() {
    let update: GroupUpdate = lenient::from_slice(
        br#"{"type":"GroupJoined","groupid":"2245b0e3f6a3f84ab38468bde2350d2e","data":{"groupname":"x"}}"#,
    )
    .unwrap();
    let GroupUpdate::GroupJoined(joined) = update else {
        panic!("expected GroupJoined, got {update:?}");
    };
    assert_eq!(
        joined.group_id.to_string(),
        "2245b0e3f6a3f84ab38468bde2350d2e"
    );
    assert_eq!(joined.data.group_name, "x");
}

#[test]
fn malformed_json_is_an_error() {
    assert!(lenient::from_slice::<ActivityLogEntry>(b"{").is_err());
    assert!(lenient::from_slice::<ActivityLogEntry>(b"[1]").is_err());
}
