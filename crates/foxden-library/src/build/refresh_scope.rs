//! `RefreshScope`: a metadata refresh of one item and everything under it
//! (`ProviderManager.RefreshFullItem` with `ValidateChildren`), run as
//! its library's scan with these items forced as the options ask.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MetadataRefreshMode;
use foxden_core::RefreshOptions;

use crate::build::ScannedItem;

/// The refresh asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshScope {
    /// The item refreshed; its descendants are refreshed with it.
    pub root: ItemId,
    pub options: RefreshOptions,
}

/// The refreshed items of one scan, with their options.
#[derive(Debug, Clone, Default)]
pub struct RefreshTargets {
    pub items: HashMap<ItemId, RefreshOptions>,
    /// The library's `AutomaticRefreshIntervalDays` (0: never due).
    pub interval_days: i32,
}

impl RefreshTargets {
    /// The items of `scopes` among `items`: each scope's root and the
    /// items below it. An item in several scopes gets the strongest of
    /// their options.
    #[must_use]
    pub fn of(scopes: &[RefreshScope], items: &[ScannedItem], interval_days: i32) -> Self {
        let mut targets = HashMap::new();
        for scope in scopes {
            for scanned in items {
                let id = scanned.item.id;
                if id == scope.root || scanned.ancestors.contains(&scope.root) {
                    targets
                        .entry(id)
                        .and_modify(|options| *options = strongest(*options, scope.options))
                        .or_insert(scope.options);
                }
            }
        }
        Self {
            items: targets,
            interval_days,
        }
    }

    fn options_for(&self, id: ItemId) -> Option<RefreshOptions> {
        self.items.get(&id).copied()
    }

    /// `GetProviders`' "run all": whether the item's NFO is read even when
    /// it has not changed. Under `Default`, a first refresh and one past
    /// the library's interval run all too (the scan already reads new
    /// items and changed NFO files). `ReplaceAllImages` reads it as well,
    /// since the NFO's images were dropped to be read again.
    #[must_use]
    pub fn reads_nfo(&self, id: ItemId, previous: Option<&Item>, now: DateTime<Utc>) -> bool {
        let Some(options) = self.options_for(id) else {
            return false;
        };
        let refreshed = previous.and_then(|item| item.dates.date_last_refreshed);
        let due = self.interval_days > 0
            && refreshed
                .is_some_and(|date| now - date >= Duration::days(i64::from(self.interval_days)));
        options.replace_all_metadata
            || options.replace_all_images
            || options.metadata == MetadataRefreshMode::FullRefresh
            || (options.metadata >= MetadataRefreshMode::Default && (refreshed.is_none() || due))
    }

    /// `ReplaceAllMetadata` (`RemoveOldMetadata`) for the item.
    #[must_use]
    pub fn replaces_metadata(&self, id: ItemId) -> bool {
        self.options_for(id)
            .is_some_and(|options| options.replace_all_metadata)
    }

    /// Whether the item's file is probed again: for its embedded
    /// pictures (Jellyfin reruns its image extractor on an image
    /// refresh), and for its tags and streams on a full metadata refresh
    /// (Jellyfin's `ProbeProvider` runs again; without it, replaced
    /// metadata would lose what the tags gave).
    #[must_use]
    pub fn reprobes(&self, id: ItemId) -> bool {
        self.options_for(id).is_some_and(|options| {
            options.replace_all_images
                || options.replace_all_metadata
                || options.images == MetadataRefreshMode::FullRefresh
                || options.metadata == MetadataRefreshMode::FullRefresh
        })
    }

    /// A full image refresh (`ImageRefreshMode=FullRefresh`, which
    /// "Replace all images" sends too): the only one that runs image
    /// fetchers for a locked item (`ProviderManager.CanRefreshImages`).
    #[must_use]
    pub fn refreshes_images_fully(&self, id: ItemId) -> bool {
        self.options_for(id).is_some_and(|options| {
            options.replace_all_images || options.images == MetadataRefreshMode::FullRefresh
        })
    }

    /// `ReplaceAllImages`: NFO and embedded images are dropped and read
    /// again (uploads stay, ADR 0018).
    #[must_use]
    pub fn replaces_images(&self, id: ItemId) -> bool {
        self.options_for(id)
            .is_some_and(|options| options.replace_all_images)
    }
}

/// Each mode at its strongest, each flag set if either sets it.
fn strongest(one: RefreshOptions, other: RefreshOptions) -> RefreshOptions {
    RefreshOptions {
        metadata: one.metadata.max(other.metadata),
        images: one.images.max(other.images),
        replace_all_metadata: one.replace_all_metadata || other.replace_all_metadata,
        replace_all_images: one.replace_all_images || other.replace_all_images,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use chrono::Utc;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::MetadataRefreshMode;
    use foxden_core::RefreshOptions;

    use super::RefreshScope;
    use super::RefreshTargets;

    fn id(value: u128) -> ItemId {
        ItemId::from_uuid(uuid::Uuid::from_u128(value))
    }

    fn targets(options: RefreshOptions, interval_days: i32) -> RefreshTargets {
        RefreshTargets {
            items: [(id(1), options)].into(),
            interval_days,
        }
    }

    #[test]
    fn modes() {
        let now = Utc::now();
        let mut stored = Item::new(id(1), foxden_core::ItemKind::Movie, "Heat");
        stored.dates.date_last_refreshed = Some(now - Duration::days(3));
        let full = RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            ..RefreshOptions::default()
        };
        assert!(targets(full, 0).reads_nfo(id(1), Some(&stored), now));
        assert!(
            !targets(full, 0).reads_nfo(id(2), Some(&stored), now),
            "not in the scope"
        );
        let default = RefreshOptions {
            metadata: MetadataRefreshMode::Default,
            ..RefreshOptions::default()
        };
        assert!(
            !targets(default, 0).reads_nfo(id(1), Some(&stored), now),
            "unchanged"
        );
        assert!(
            targets(default, 2).reads_nfo(id(1), Some(&stored), now),
            "due"
        );
        assert!(
            targets(default, 0).reads_nfo(id(1), None, now),
            "first refresh"
        );
        let validation = RefreshOptions {
            metadata: MetadataRefreshMode::ValidationOnly,
            ..RefreshOptions::default()
        };
        assert!(
            !targets(validation, 2).reads_nfo(id(1), None, now),
            "only on changes"
        );
        let replace = RefreshOptions {
            replace_all_metadata: true,
            replace_all_images: true,
            ..RefreshOptions::default()
        };
        let replacing = targets(replace, 0);
        assert!(replacing.reads_nfo(id(1), Some(&stored), now));
        assert!(replacing.replaces_metadata(id(1)) && replacing.replaces_images(id(1)));
        assert!(replacing.reprobes(id(1)));
        assert!(
            !RefreshTargets::of(&[], &[], 0).reprobes(id(1)),
            "no refresh"
        );
        assert!(!targets(default, 0).reprobes(id(1)), "a plain refresh");
        let metadata_only = RefreshOptions {
            replace_all_metadata: true,
            ..RefreshOptions::default()
        };
        assert!(targets(metadata_only, 0).reprobes(id(1)), "tags read again");
        let full = RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            ..RefreshOptions::default()
        };
        assert!(targets(full, 0).reprobes(id(1)));
    }

    #[test]
    fn members_are_the_root_and_its_descendants() {
        let mut items = Vec::new();
        for (child, ancestors) in [
            (1, vec![0]),
            (2, vec![1, 0]),
            (3, vec![2, 1, 0]),
            (4, vec![0]),
            (5, vec![4, 0]),
        ] {
            let item = Item::new(id(child), foxden_core::ItemKind::Folder, "x");
            let ancestors = ancestors.into_iter().map(id).collect();
            items.push(crate::build::ScannedItem::new(item, ancestors));
        }
        let full = RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            ..RefreshOptions::default()
        };
        let images = RefreshOptions {
            metadata: MetadataRefreshMode::Default,
            replace_all_images: true,
            ..RefreshOptions::default()
        };
        let scopes = [
            RefreshScope {
                root: id(1),
                options: full,
            },
            RefreshScope {
                root: id(2),
                options: images,
            },
        ];
        let targets = RefreshTargets::of(&scopes, &items, 0);
        let mut members: Vec<(ItemId, RefreshOptions)> = targets.items.into_iter().collect();
        members.sort_by_key(|(id, _)| *id);
        let both = RefreshOptions {
            replace_all_images: true,
            ..full
        };
        assert_eq!(members, [(id(1), full), (id(2), both), (id(3), both)]);
    }
}
