//! `ProviderIds`: an item's ids at metadata providers, keyed by provider
//! name ignoring case (Jellyfin's `ProviderIds` dictionary).

use crate::metadata_provider::MetadataProvider;
use crate::ordinal_ignore_case;

/// Provider name → id, names unique ignoring case, in insertion order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderIds {
    entries: Vec<ProviderId>,
}

/// One provider's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderId {
    pub provider: String,
    pub id: String,
}

impl ProviderIds {
    /// `TrySetProviderId`: sets `id` for `provider` (a built-in provider's
    /// own spelling when the name matches one) unless either is blank or
    /// the name contains `=`. The id is trimmed (Jellyfin keeps the white
    /// space, which breaks lookups; ADR 0012). Returns whether it was set.
    pub fn set(&mut self, provider: &str, id: &str) -> bool {
        let id = id.trim();
        if provider.trim().is_empty() || id.is_empty() || provider.contains('=') {
            return false;
        }
        let mut name = provider;
        for known in MetadataProvider::ALL {
            if ordinal_ignore_case::eq(known.as_str(), provider) {
                name = known.as_str();
            }
        }
        match self
            .entries
            .iter_mut()
            .find(|entry| ordinal_ignore_case::eq(&entry.provider, name))
        {
            Some(entry) => id.clone_into(&mut entry.id),
            None => self.entries.push(ProviderId {
                provider: name.to_owned(),
                id: id.to_owned(),
            }),
        }
        true
    }

    /// The id for `provider`, ignoring case.
    #[must_use]
    pub fn get(&self, provider: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| ordinal_ignore_case::eq(&entry.provider, provider))
            .map(|entry| entry.id.as_str())
    }

    /// The ids in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &ProviderId> {
        self.entries.iter()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_and_case() {
        let mut ids = ProviderIds::default();
        assert!(ids.set("tvdb", " 348910 "), "set");
        assert!(ids.set("TVDB", "1"), "replaced");
        assert!(ids.set("sonarr", "12334"), "any provider");
        assert!(!ids.set("a=b", "1"), "no '=' in names");
        assert!(!ids.set("imdb", " "), "no blank ids");
        let entries: Vec<(&str, &str)> = ids
            .iter()
            .map(|entry| (entry.provider.as_str(), entry.id.as_str()))
            .collect();
        assert_eq!(entries, [("Tvdb", "1"), ("sonarr", "12334")]);
        assert_eq!(ids.get("SONARR"), Some("12334"));
    }

    #[test]
    fn every_jellyfin_provider_keeps_its_spelling() {
        // `MetadataProvider` in Jellyfin 10.11, Zap2It among them.
        let mut ids = ProviderIds::default();
        assert!(ids.set("zap2it", "EP012345"), "set");
        let names: Vec<&str> = ids.iter().map(|entry| entry.provider.as_str()).collect();
        assert_eq!(names, ["Zap2It"]);
    }
}
