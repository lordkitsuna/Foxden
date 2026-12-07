//! oneOf enums: tagged by `Type` / `MessageType`, and the untagged
//! `WebSocketMessage`.

use crate::JfGuid;
use crate::generated::enums::GroupUpdateType;
use crate::generated::enums::SessionMessageType;
use crate::generated::objects::GroupUpdate;
use crate::generated::objects::InboundWebSocketMessage;
use crate::generated::objects::OutboundKeepAliveMessage;
use crate::generated::objects::OutboundWebSocketMessage;
use crate::generated::objects::SessionsStartMessage;
use crate::generated::objects::SyncPlayGroupJoinedUpdate;
use crate::generated::objects::WebSocketMessage;

const GROUP_ID: &str = "2245b0e3f6a3f84ab38468bde2350d2e";

#[test]
fn group_update_reads_the_variant_named_by_type() {
    let json = format!(
        r#"{{"Type":"GroupJoined","GroupId":"{GROUP_ID}","Data":{{"GroupName":"Movie night","Participants":["a","b"]}}}}"#
    );
    let update: GroupUpdate = serde_json::from_str(&json).unwrap();
    let GroupUpdate::GroupJoined(joined) = &update else {
        panic!("expected GroupJoined, got {update:?}");
    };
    assert_eq!(joined.group_id.to_string(), GROUP_ID);
    assert_eq!(joined.data.group_name, "Movie night");
    assert_eq!(joined.r#type, GroupUpdateType::GroupJoined);

    let written = serde_json::to_string(&update).unwrap();
    assert!(written.contains(r#""Type":"GroupJoined""#), "{written}");
    let back: GroupUpdate = serde_json::from_str(&written).unwrap();
    assert_eq!(back, update);
}

#[test]
fn discriminator_name_and_value_are_case_insensitive() {
    let json = format!(r#"{{"type":"groupjoined","GroupId":"{GROUP_ID}"}}"#);
    let update: GroupUpdate = serde_json::from_str(&json).unwrap();
    assert!(
        matches!(update, GroupUpdate::GroupJoined(_)),
        "got {update:?}"
    );
}

#[test]
fn variant_structs_default_to_their_own_tag() {
    // A variant built from Default writes the right discriminator, so a
    // message never goes out with the tag enum's first value.
    let message = OutboundWebSocketMessage::KeepAlive(OutboundKeepAliveMessage::default());
    let written = serde_json::to_string(&message).unwrap();
    assert!(
        written.contains(r#""MessageType":"KeepAlive""#),
        "{written}"
    );
    assert_eq!(
        SyncPlayGroupJoinedUpdate::default().r#type,
        GroupUpdateType::GroupJoined
    );
    let OutboundWebSocketMessage::KeepAlive(read) =
        serde_json::from_str(r#"{"MessageType":"KeepAlive"}"#).unwrap()
    else {
        panic!("expected KeepAlive");
    };
    assert_eq!(read.message_type, SessionMessageType::KeepAlive);
}

#[test]
fn unmapped_or_missing_discriminators_are_errors() {
    let unmapped = serde_json::from_str::<InboundWebSocketMessage>(r#"{"MessageType":"Play"}"#)
        .unwrap_err()
        .to_string();
    assert!(
        unmapped.contains("unexpected discriminator \"Play\""),
        "{unmapped}"
    );
    let unknown = serde_json::from_str::<InboundWebSocketMessage>(r#"{"MessageType":"Nope"}"#)
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("unknown variant"), "{unknown}");
    let missing = serde_json::from_str::<InboundWebSocketMessage>(r#"{"Data":"x"}"#)
        .unwrap_err()
        .to_string();
    assert!(missing.contains("missing field `MessageType`"), "{missing}");
}

#[test]
fn web_socket_message_prefers_inbound_then_outbound() {
    let start: WebSocketMessage =
        serde_json::from_str(r#"{"MessageType":"SessionsStart","Data":"0,1500"}"#).unwrap();
    let WebSocketMessage::Inbound(InboundWebSocketMessage::SessionsStart(SessionsStartMessage {
        data,
        ..
    })) = start
    else {
        panic!("expected inbound SessionsStart, got {start:?}");
    };
    assert_eq!(data.as_deref(), Some("0,1500"));

    let play: WebSocketMessage = serde_json::from_str(&format!(
        r#"{{"MessageType":"Play","MessageId":"{GROUP_ID}"}}"#
    ))
    .unwrap();
    let WebSocketMessage::Outbound(OutboundWebSocketMessage::Play(play)) = play else {
        panic!("expected outbound Play, got {play:?}");
    };
    assert_eq!(play.message_id, GROUP_ID.parse::<JfGuid>().unwrap());

    // KeepAlive exists in both directions; inbound wins.
    let keep_alive: WebSocketMessage =
        serde_json::from_str(r#"{"MessageType":"KeepAlive"}"#).unwrap();
    assert!(
        matches!(
            keep_alive,
            WebSocketMessage::Inbound(InboundWebSocketMessage::KeepAlive(_))
        ),
        "got {keep_alive:?}"
    );
}
