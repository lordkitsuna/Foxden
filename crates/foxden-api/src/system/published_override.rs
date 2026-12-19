//! `PublishedOverride`: an address clients should use instead of the
//! server's own (`PublishedServerUriBySubnet` and `--published-server-url`,
//! Jellyfin's `NetworkManager.InitializeOverrides`).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;

use foxden_core::IpNetwork;

use crate::NetworkInterface;

/// One override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedOverride {
    /// Clients inside this subnet get the override.
    pub subnet: IpNetwork,
    /// The override's own address (`0.0.0.0`/`::` for "any").
    pub address: IpAddr,
    pub uri: String,
    pub internal: bool,
    pub external: bool,
}

impl PublishedOverride {
    fn any(uri: &str, internal: bool, external: bool) -> [Self; 2] {
        let v4 = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let v6 = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
        [v4, v6].map(|address| Self {
            subnet: IpNetwork::new(address, 0).expect("a zero prefix is valid"),
            address,
            uri: uri.to_owned(),
            internal,
            external,
        })
    }

    /// Whether the override's address is "any" of its family.
    #[must_use]
    pub fn is_any(&self) -> bool {
        self.address.is_unspecified()
    }

    /// The overrides in effect. A startup URL wins over the configuration.
    /// Entries are `identifier=uri`; identifiers: `all` (replaces the rest),
    /// `external`, `internal` (one per LAN subnet), a subnet, or an interface
    /// name. An entry without exactly one `=` drops all overrides (Jellyfin
    /// returns before saving the list); unknown identifiers are skipped.
    #[must_use]
    pub fn parse(
        startup_url: Option<&str>,
        entries: &[String],
        lan_subnets: &[IpNetwork],
        interfaces: &[NetworkInterface],
    ) -> Vec<Self> {
        if let Some(url) = startup_url.filter(|url| !url.is_empty()) {
            return Self::any(url, true, true).to_vec();
        }
        let mut overrides = Vec::new();
        for entry in entries {
            let parts: Vec<&str> = entry.split('=').collect();
            let [identifier, uri] = parts.as_slice() else {
                tracing::error!(%entry, "cannot parse a published server URI override");
                return Vec::new();
            };
            let uri = uri.trim();
            if identifier.eq_ignore_ascii_case("all") {
                overrides = Self::any(uri, true, true).to_vec();
                break;
            } else if identifier.eq_ignore_ascii_case("external") {
                overrides.extend(Self::any(uri, false, true));
            } else if identifier.eq_ignore_ascii_case("internal") {
                overrides.extend(lan_subnets.iter().map(|subnet| Self {
                    subnet: *subnet,
                    address: subnet.prefix(),
                    uri: uri.to_owned(),
                    internal: true,
                    external: false,
                }));
            } else if let Some((subnet, false)) = IpNetwork::parse_subnet(identifier) {
                overrides.push(Self {
                    subnet,
                    address: subnet.prefix(),
                    uri: uri.to_owned(),
                    internal: true,
                    external: true,
                });
            } else {
                let mut matching: Vec<&NetworkInterface> = interfaces
                    .iter()
                    .filter(|interface| interface.name.eq_ignore_ascii_case(identifier))
                    .collect();
                if matching.is_empty() {
                    tracing::error!(%entry, "cannot parse a published server URI override");
                }
                matching.sort_by_key(|interface| interface.index);
                overrides.extend(matching.into_iter().map(|interface| Self {
                    subnet: interface.subnet,
                    address: interface.address,
                    uri: uri.to_owned(),
                    internal: true,
                    external: true,
                }));
            }
        }
        overrides
    }
}
