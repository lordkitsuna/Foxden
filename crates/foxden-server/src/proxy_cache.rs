//! `ProxyCache`: the resolved `KnownProxies` for the current network
//! configuration, rebuilt (host names resolved again) when it changes.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use crate::IpFamilies;
use crate::KnownProxies;

/// The configuration a `KnownProxies` was built from, and the result.
#[derive(Debug)]
struct Cached {
    entries: Vec<String>,
    families: IpFamilies,
    proxies: Arc<KnownProxies>,
}

#[derive(Debug, Default)]
pub struct ProxyCache {
    cached: Mutex<Option<Cached>>,
}

impl ProxyCache {
    /// The proxies for `entries`, from the cache when they are unchanged.
    pub async fn get(&self, entries: &[String], families: IpFamilies) -> Arc<KnownProxies> {
        if entries.is_empty() {
            return Arc::default();
        }
        {
            let cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = cached.as_ref()
                && cached.entries == entries
                && cached.families == families
            {
                return Arc::clone(&cached.proxies);
            }
        }
        let proxies = Arc::new(KnownProxies::from_entries(entries, families).await);
        *self.cached.lock().unwrap_or_else(PoisonError::into_inner) = Some(Cached {
            entries: entries.to_vec(),
            families,
            proxies: Arc::clone(&proxies),
        });
        proxies
    }
}
