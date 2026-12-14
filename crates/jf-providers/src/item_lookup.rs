//! `ItemLookup`: rustpiped's batch lookup of stored feed items
//! (`/x/feed/items`, part `twitchArtwork`), and the keys it takes.

use serde::Deserialize;

use crate::RemoteItem;
use crate::RemoteService;

/// The most keys one lookup takes.
pub const MAX_LOOKUP: usize = 100;

/// One feed item's key: `service`, channel and id together (a Twitch
/// broadcast id is unique only within its channel).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteItemKey {
    pub service: RemoteService,
    pub channel_id: String,
    pub id: String,
}

impl RemoteItemKey {
    /// `service:channelId:id`, as the lookup takes and answers it.
    #[must_use]
    pub fn to_query_value(&self) -> String {
        format!("{}:{}:{}", self.service.as_str(), self.channel_id, self.id)
    }
}

/// The current feed form of the items asked for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ItemLookup {
    /// Those rustpiped still stores.
    pub items: Vec<RemoteItem>,
    /// Keys (`service:channelId:id`) it no longer stores: deleted
    /// upstream, or past its window of about 200 items per channel.
    #[serde(default)]
    pub missing: Vec<String>,
}
