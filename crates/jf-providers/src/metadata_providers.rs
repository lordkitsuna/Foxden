//! `MetadataProviders`: the server's metadata providers (Jellyfin's
//! `ProviderManager` registrations). Only local ones exist: the NFO
//! reader; remote providers come later (post-MVP, off by default).

use std::sync::Arc;

use jf_library::build::LocalMetadataProvider;
use jf_library::build::NfoProvider;

/// The registered providers.
#[derive(Debug, Clone)]
pub struct MetadataProviders {
    local: Vec<Arc<dyn LocalMetadataProvider>>,
}

impl MetadataProviders {
    /// The providers this server ships: `NfoProvider`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            local: vec![Arc::new(NfoProvider)],
        }
    }

    /// The local metadata providers, in registration order (a scan orders
    /// them per library).
    #[must_use]
    pub fn local(&self) -> &[Arc<dyn LocalMetadataProvider>] {
        &self.local
    }

    /// The local providers' names (`LibraryOptionsResultDto.MetadataReaders`).
    #[must_use]
    pub fn local_names(&self) -> Vec<String> {
        self.local
            .iter()
            .map(|provider| provider.name().to_owned())
            .collect()
    }
}

impl Default for MetadataProviders {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::MetadataProviders;

    #[test]
    fn only_the_nfo_reader_is_registered() {
        assert_eq!(MetadataProviders::new().local_names(), ["Nfo"]);
    }
}
