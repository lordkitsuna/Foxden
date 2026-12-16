//! Nullable value types, enum `[DefaultValue]`, and spec property defaults.

use crate::JfGuid;
use crate::generated::enums::MediaStreamProtocol;
use crate::generated::enums::MediaType;
use crate::generated::objects::BaseItemDto;
use crate::generated::objects::GetProgramsDto;
use crate::generated::objects::TranscodingProfile;

#[test]
fn empty_string_reads_as_none_for_nullable_value_types() {
    let item: BaseItemDto = serde_json::from_str(
        r#"{"PremiereDate":"","IndexNumber":"","IsFolder":"","LocationType":"","Overview":""}"#,
    )
    .unwrap();
    assert_eq!(item.premiere_date, None);
    assert_eq!(item.index_number, None);
    assert_eq!(item.is_folder, None);
    assert_eq!(item.location_type, None);
    // Strings are classes on the server: "" stays "".
    assert_eq!(item.overview.as_deref(), Some(""));

    let item: BaseItemDto =
        serde_json::from_str(r#"{"PremiereDate":null,"IndexNumber":7}"#).unwrap();
    assert_eq!(item.premiere_date, None);
    assert_eq!(item.index_number, Some(7));
}

#[test]
fn nullable_guid_rejects_empty_and_writes_nil_as_null() {
    let error = serde_json::from_str::<BaseItemDto>(r#"{"ParentId":""}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid guid"), "{error}");

    let item = BaseItemDto {
        parent_id: Some(JfGuid::NIL),
        ..Default::default()
    };
    let written = serde_json::to_string(&item).unwrap();
    assert!(written.contains(r#""ParentId":null"#), "{written}");

    let item = BaseItemDto {
        parent_id: None,
        ..Default::default()
    };
    let written = serde_json::to_string(&item).unwrap();
    assert!(!written.contains("ParentId"), "{written}");
}

#[test]
fn media_stream_protocol_reads_null_and_empty_as_http() {
    for json in [
        r#"{"Protocol":null}"#,
        r#"{"Protocol":""}"#,
        r#"{"Protocol":"HTTP"}"#,
        "{}",
    ] {
        let profile: TranscodingProfile = serde_json::from_str(json).unwrap();
        assert_eq!(profile.protocol, MediaStreamProtocol::Http, "{json}");
    }
    let profile: TranscodingProfile = serde_json::from_str(r#"{"Protocol":"hls"}"#).unwrap();
    assert_eq!(profile.protocol, MediaStreamProtocol::Hls);
    let written = serde_json::to_string(&profile).unwrap();
    assert!(written.contains(r#""Protocol":"hls""#), "{written}");
}

#[test]
fn spec_defaults_apply_to_default_and_missing_fields() {
    assert_eq!(BaseItemDto::default().media_type, MediaType::Unknown);
    assert!(GetProgramsDto::default().enable_total_record_count);
    let programs: GetProgramsDto = serde_json::from_str("{}").unwrap();
    assert!(programs.enable_total_record_count);
    let programs: GetProgramsDto =
        serde_json::from_str(r#"{"EnableTotalRecordCount":false}"#).unwrap();
    assert!(!programs.enable_total_record_count);
}
