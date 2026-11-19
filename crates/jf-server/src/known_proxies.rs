//! `KnownProxies`: the proxies whose forwarded headers are trusted, built
//! from `NetworkConfiguration.KnownProxies` as Jellyfin's
//! `AddProxyAddresses` does.

use std::net::IpAddr;

use tokio::net;

use crate::ip_network::IpNetwork;

/// Which address families the server uses (`EnableIPv4`, `EnableIPv6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpFamilies {
    pub ipv4: bool,
    pub ipv6: bool,
}

impl IpFamilies {
    const fn allows(self, address: IpAddr) -> bool {
        if address.is_ipv4() {
            self.ipv4
        } else {
            self.ipv6
        }
    }
}

/// Trusted proxy addresses and networks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownProxies {
    addresses: Vec<IpAddr>,
    networks: Vec<IpNetwork>,
}

impl KnownProxies {
    /// Each entry is an address, a CIDR network or a host name (resolved
    /// now). IPv4-mapped addresses become IPv4; families disabled by
    /// `EnableIPv4`/`EnableIPv6` are dropped; bad entries are skipped.
    pub async fn from_entries(entries: &[String], families: IpFamilies) -> Self {
        let mut proxies = Self::default();
        for entry in entries {
            let entry = entry.trim();
            if let Ok(address) = entry.parse::<IpAddr>() {
                proxies.add_address(families, address);
            } else if let Some(subnet) = IpNetwork::parse(entry) {
                if families.allows(subnet.prefix()) {
                    proxies.networks.push(subnet);
                }
            } else {
                for address in resolve(entry).await {
                    proxies.add_address(families, address);
                }
            }
        }
        proxies
    }

    /// A list of addresses (tests and the socket default).
    #[must_use]
    pub const fn from_parts(addresses: Vec<IpAddr>, networks: Vec<IpNetwork>) -> Self {
        Self {
            addresses,
            networks,
        }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.addresses.is_empty() && self.networks.is_empty()
    }

    /// ASP.NET `CheckKnownAddress`: an IPv4-mapped address also matches as
    /// IPv4.
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        if let IpAddr::V6(v6) = address
            && let Some(v4) = v6.to_ipv4_mapped()
            && self.contains(IpAddr::V4(v4))
        {
            return true;
        }
        self.addresses.contains(&address)
            || self
                .networks
                .iter()
                .any(|network| network.contains(address))
    }

    fn add_address(&mut self, families: IpFamilies, address: IpAddr) {
        let address = address.to_canonical();
        if families.allows(address) {
            self.addresses.push(address);
        }
    }
}

/// A host name's addresses (Jellyfin: `NetworkUtils.TryParseHost`, which
/// also accepts `host:port`); empty when it does not resolve.
async fn resolve(entry: &str) -> Vec<IpAddr> {
    let host = entry.split(':').next().unwrap_or_default();
    if host.is_empty() || entry.matches(':').count() > 1 {
        return Vec::new();
    }
    match net::lookup_host((host, 0)).await {
        Ok(addresses) => addresses.map(|address| address.ip()).collect(),
        Err(error) => {
            tracing::warn!(proxy = entry, %error, "cannot resolve a known proxy");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: IpFamilies = IpFamilies {
        ipv4: true,
        ipv6: true,
    };

    fn entries(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|&entry| entry.to_owned()).collect()
    }

    #[tokio::test]
    async fn addresses_networks_and_names() {
        let list = entries(&["10.0.0.5", " 172.16.0.0/12 ", "localhost", "junk name!"]);
        let proxies = KnownProxies::from_entries(&list, BOTH).await;
        assert!(proxies.contains("10.0.0.5".parse().unwrap()));
        assert!(proxies.contains("::ffff:10.0.0.5".parse().unwrap()));
        assert!(proxies.contains("172.20.1.1".parse().unwrap()));
        assert!(proxies.contains("127.0.0.1".parse().unwrap()));
        assert!(!proxies.contains("10.0.0.6".parse().unwrap()));
    }

    #[tokio::test]
    async fn disabled_families_are_dropped() {
        let families = IpFamilies {
            ipv4: true,
            ipv6: false,
        };
        let proxies = KnownProxies::from_entries(&entries(&["::1", "10.0.0.5"]), families).await;
        assert!(!proxies.contains("::1".parse().unwrap()));
        assert!(proxies.contains("10.0.0.5".parse().unwrap()));
    }
}
