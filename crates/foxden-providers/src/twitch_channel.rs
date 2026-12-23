//! `TwitchChannel`: a followed Twitch channel, and those whose older
//! saved broadcasts a sync has yet to read.

use std::collections::HashSet;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_library::build::BuildContext;
use uuid::Uuid;

use crate::RemoteChannel;
use crate::RemoteService;
use crate::remote_paths;
use crate::subscription_builders;

/// A followed Twitch channel: its id and login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwitchChannel {
    pub id: String,
    pub login: String,
}

/// The followed Twitch channels whose older saved broadcasts have not
/// been read yet (new ones, and those synced before VODs came): their
/// ids and logins.
#[must_use]
pub fn uncatalogued_twitch(
    context: &BuildContext<'_>,
    owner: Uuid,
    channels: &[RemoteChannel],
    stored: &[Item],
) -> Vec<TwitchChannel> {
    let read: HashSet<ItemId> = stored
        .iter()
        .filter(|item| item.kind == ItemKind::Series && item.dates.date_last_refreshed.is_some())
        .map(|item| item.id)
        .collect();
    let mut wanted = Vec::new();
    for channel in channels {
        let Some(login) = channel.handle.as_deref().filter(|login| !login.is_empty()) else {
            continue;
        };
        let path = remote_paths::series_path(owner, channel.service, &channel.id);
        if channel.service == RemoteService::Twitch
            && !read.contains(&subscription_builders::item_id(
                ItemKind::Series,
                &path,
                context,
            ))
        {
            wanted.push(TwitchChannel {
                id: channel.id.clone(),
                login: login.to_owned(),
            });
        }
    }
    wanted
}
