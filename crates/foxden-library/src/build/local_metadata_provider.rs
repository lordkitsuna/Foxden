//! `LocalMetadataProvider` (Jellyfin's `ILocalMetadataProvider`): reads an
//! item's metadata from a file beside it. A scan runs an item's providers
//! in the library's `LocalMetadataReaderOrder` and takes the first that
//! has metadata (`MetadataService.RefreshWithProviders`).

use std::path::PathBuf;
use std::sync::Arc;

use foxden_core::ItemKind;

use crate::build::ScannedItem;
use crate::metadata::ItemMetadata;
use crate::metadata::NfoImage;

/// `GetDefaultOrder` for providers without `IHasOrder`.
pub const DEFAULT_ORDER: i32 = 50;

/// What a local provider read for an item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalMetadata {
    pub metadata: ItemMetadata,
    /// Images the file names (an NFO's `<thumb>`/`<fanart>`).
    pub images: Vec<NfoImage>,
}

/// A source of local metadata.
pub trait LocalMetadataProvider: Send + Sync {
    /// The name `LocalMetadataReaderOrder` lists (`Nfo`).
    fn name(&self) -> &str;

    /// The order among providers the library does not list (`IHasOrder`).
    fn order(&self) -> i32 {
        DEFAULT_ORDER
    }

    /// The file this provider reads for `item`; none when it has nothing
    /// for the item.
    fn source(&self, item: &ScannedItem) -> Option<PathBuf>;

    /// The metadata in `document`, the source's text, for an item of
    /// `kind`; none when it holds none (`HasMetadata` false).
    fn read(&self, kind: ItemKind, document: &str) -> Option<LocalMetadata>;
}

impl std::fmt::Debug for dyn LocalMetadataProvider + '_ {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalMetadataProvider")
            .field("name", &self.name())
            .finish()
    }
}

/// `providers` in run order: those `reader_order` lists in its order, then
/// the rest by their `order` (`GetMetadataProvidersInternal`; the sort is
/// stable, so equal ones keep their registration order).
#[must_use]
pub fn ordered<'a>(
    providers: &'a [Arc<dyn LocalMetadataProvider>],
    reader_order: Option<&[String]>,
) -> Vec<&'a dyn LocalMetadataProvider> {
    let mut sorted: Vec<&dyn LocalMetadataProvider> = providers.iter().map(AsRef::as_ref).collect();
    let configured = |provider: &dyn LocalMetadataProvider| {
        reader_order
            .and_then(|order| order.iter().position(|name| name == provider.name()))
            .unwrap_or(usize::MAX)
    };
    sorted.sort_by_key(|provider| (configured(*provider), provider.order()));
    sorted
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use foxden_core::ItemKind;

    use super::LocalMetadata;
    use super::LocalMetadataProvider;
    use crate::build::ScannedItem;

    struct Named {
        name: &'static str,
        order: i32,
    }

    impl LocalMetadataProvider for Named {
        fn name(&self) -> &str {
            self.name
        }

        fn order(&self) -> i32 {
            self.order
        }

        fn source(&self, _item: &ScannedItem) -> Option<PathBuf> {
            None
        }

        fn read(&self, _kind: ItemKind, _document: &str) -> Option<LocalMetadata> {
            None
        }
    }

    #[test]
    fn listed_providers_first_then_by_order() {
        let provider =
            |name, order| -> Arc<dyn LocalMetadataProvider> { Arc::new(Named { name, order }) };
        let providers = [
            provider("Late", 90),
            provider("Nfo", 50),
            provider("Early", 10),
            provider("Also50", 50),
            provider("Listed", 99),
        ];
        let names = |order: Option<&[String]>| -> Vec<String> {
            let mut names = Vec::new();
            for provider in super::ordered(&providers, order) {
                names.push(provider.name().to_owned());
            }
            names
        };
        assert_eq!(names(None), ["Early", "Nfo", "Also50", "Late", "Listed"]);
        let order = ["Listed".to_owned(), "Late".to_owned(), "Unknown".to_owned()];
        assert_eq!(
            names(Some(&order)),
            ["Listed", "Late", "Early", "Nfo", "Also50"]
        );
    }
}
