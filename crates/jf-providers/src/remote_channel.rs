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
