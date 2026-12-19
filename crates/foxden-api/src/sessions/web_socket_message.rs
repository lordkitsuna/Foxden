//! `InboundMessage`: a client's WebSocket message as Jellyfin reads it
//! (`InboundWebSocketMessage<object>` with `JsonDefaults`: property names
//! ignore case; `Data` is kept as `JsonElement.ToString()` gives it, the
//! text of a string or the JSON of anything else).

use foxden_model::generated::enums::SessionMessageType;
use serde_json::Value;

/// A message from the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundMessage {
    pub message_type: SessionMessageType,
    pub data: Option<String>,
}

impl InboundMessage {
    /// The message in `text`; none when it is not a JSON object with a
    /// known `MessageType` (Jellyfin logs those and moves on).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let Value::Object(fields) = serde_json::from_str::<Value>(text).ok()? else {
            return None;
        };
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        };
        let message_type: SessionMessageType = match field("MessageType")? {
            Value::String(name) => name.parse().ok()?,
            _ => return None,
        };
        let data = match field("Data") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(other) => Some(other.to_string()),
        };
        Some(Self { message_type, data })
    }
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::enums::SessionMessageType;

    use super::InboundMessage;

    #[test]
    fn messages_parse_as_jellyfin_reads_them() {
        let keep_alive = InboundMessage::parse(r#"{"MessageType":"KeepAlive"}"#);
        assert_eq!(
            keep_alive,
            Some(InboundMessage {
                message_type: SessionMessageType::KeepAlive,
                data: None,
            })
        );
        let start = InboundMessage::parse(r#"{"messagetype":"sessionsstart","data":"0,1500"}"#)
            .expect("names and values ignore case");
        assert_eq!(start.message_type, SessionMessageType::SessionsStart);
        assert_eq!(start.data.as_deref(), Some("0,1500"));
        let object = InboundMessage::parse(r#"{"MessageType":"KeepAlive","Data":{"A":1}}"#)
            .expect("object data");
        assert_eq!(object.data.as_deref(), Some(r#"{"A":1}"#));
        assert_eq!(InboundMessage::parse("not json"), None);
        assert_eq!(InboundMessage::parse(r#"{"MessageType":"Nope"}"#), None);
        assert_eq!(InboundMessage::parse("[1]"), None);
    }
}
