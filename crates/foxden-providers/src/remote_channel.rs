//! `RemoteChannel`: one subscription in rustpiped's `/x/subscriptions`.

use serde::Deserialize;
use serde::Deserializer;

use crate::RemoteService;
use crate::wire_values;

/// A subscribed YouTube channel or followed Twitch channel. Image URLs
/// point at rustpiped's proxy and are short-lived.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteChannel {
    pub service: RemoteService,
    /// The YouTube channel id or the numeric Twitch user id (the Twitch
    /// login can change; this cannot).
    pub id: String,
    /// The display name (empty when rustpiped has none).
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub name: String,
    /// The YouTube `@handle` or the Twitch login.
    #[serde(default)]
    pub handle: Option<String>,
    /// A proxied picture address.
    #[serde(default)]
    pub avatar: Option<String>,
    /// False when the channel looks deleted or terminated, which can be
    /// temporary.
    #[serde(
        default = "available_by_default",
        deserialize_with = "available_unless_false"
    )]
    pub available: bool,
    /// Planned (`channelMeta`): `None` until rustpiped ships it.
    #[serde(default)]
    pub banner: Option<String>,
    /// Planned (`channelMeta`), plain text.
    #[serde(default)]
    pub description: Option<String>,
}

impl RemoteChannel {
    /// The name to show: the display name, else (while rustpiped has not
    /// fetched it, or for a deleted channel) the handle or the id.
    #[must_use]
    pub fn display_name(&self) -> &str {
        if !self.name.is_empty() {
            return &self.name;
        }
        self.handle
            .as_deref()
            .filter(|handle| !handle.is_empty())
            .unwrap_or(&self.id)
    }
}

const fn available_by_default() -> bool {
    true
}

/// `available`, where `null` reads as available.
fn available_unless_false<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<bool>::deserialize(deserializer)?.unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_without_a_name_shows_its_handle_or_id() {
        let mut channel: RemoteChannel = serde_json::from_str(
            r#"{"service": "youtube", "id": "UC1", "name": null, "handle": "@example", "available": true}"#,
        )
        .expect("a channel");
        assert_eq!(channel.display_name(), "@example", "not fetched yet");
        channel.handle = None;
        assert_eq!(channel.display_name(), "UC1");
        channel.name = "Example".to_owned();
        assert_eq!(channel.display_name(), "Example");
    }
}
