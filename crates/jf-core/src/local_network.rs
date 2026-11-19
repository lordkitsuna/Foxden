//! `LocalNetwork`: which client addresses count as LAN (Jellyfin's
//! `NetworkManager.InitializeLan` and `IsInLocalNetwork`).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;

use crate::IpNetwork;

/// The LAN subnets and the subnets excluded from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalNetwork {
    lan: Vec<IpNetwork>,
    excluded: Vec<IpNetwork>,
}

impl LocalNetwork {
    /// From `LocalNetworkSubnets`: plain entries are the LAN, `!` entries
    /// are excluded. With no valid plain entry the LAN is loopback plus the
    /// private ranges of each enabled family (RFC 1918; IPv6 `::1`,
    /// `fe80::/10`, `fc00::/7`).
    #[must_use]
    pub fn from_settings(subnets: &[String], ipv4: bool, ipv6: bool) -> Self {
        let mut lan = Vec::new();
        let mut excluded = Vec::new();
        for (network, negated) in subnets
            .iter()
            .filter_map(|text| IpNetwork::parse_subnet(text))
        {
            if negated {
                excluded.push(network);
            } else {
                lan.push(network);
            }
        }
        if lan.is_empty() {
            lan = default_lan(ipv4, ipv6);
        }
        Self { lan, excluded }
    }

    /// The LAN subnets (Jellyfin `_lanSubnets`).
    #[must_use]
    pub fn lan_subnets(&self) -> &[IpNetwork] {
        &self.lan
    }

    /// Jellyfin `IsInLocalNetwork`: loopback always; otherwise inside a LAN
    /// subnet and no excluded one (IPv4-mapped addresses as IPv4).
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        let address = address.to_canonical();
        if address.is_loopback() {
            return true;
        }
        self.lan.iter().any(|network| network.contains(address))
            && !self
                .excluded
                .iter()
                .any(|network| network.contains(address))
    }
}

fn default_lan(ipv4: bool, ipv6: bool) -> Vec<IpNetwork> {
    let mut lan = Vec::new();
    let mut add = |address: IpAddr, length: u8| {
        if let Some(network) = IpNetwork::new(address, length) {
            lan.push(network);
        }
    };
    if ipv6 {
        add(IpAddr::V6(Ipv6Addr::LOCALHOST), 128);
        add(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0)), 10);
        add(IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), 7);
    }
    if ipv4 {
        add(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)), 8);
        add(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8);
        add(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)), 12);
        add(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)), 16);
    }
    lan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn settings(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|&entry| entry.to_owned()).collect()
    }

    #[test]
    fn defaults_are_the_private_ranges() {
        let lan = LocalNetwork::from_settings(&[], true, false);
        for address in [
            "192.168.1.5",
            "10.9.9.9",
            "172.31.0.1",
            "::ffff:10.0.0.1",
            "::1",
        ] {
            assert!(lan.contains(ip(address)), "{address}");
        }
        for address in ["8.8.8.8", "172.32.0.1", "fd00::1"] {
            assert!(!lan.contains(ip(address)), "{address}");
        }
        assert!(LocalNetwork::from_settings(&[], true, true).contains(ip("fd00::1")));
    }

    #[test]
    fn configured_subnets_and_exclusions() {
        let lan = LocalNetwork::from_settings(
            &settings(&["192.168.1.0/24", "!192.168.1.128/25", "junk"]),
            true,
            false,
        );
        assert!(lan.contains(ip("192.168.1.10")));
        assert!(!lan.contains(ip("192.168.1.200")));
        assert!(!lan.contains(ip("10.0.0.1")), "the defaults are replaced");
        assert!(lan.contains(ip("127.0.0.1")), "loopback always");
    }

    #[test]
    fn only_exclusions_keep_the_defaults() {
        let lan = LocalNetwork::from_settings(&settings(&["!10.0.0.0/8"]), true, false);
        assert!(!lan.contains(ip("10.1.1.1")));
        assert!(lan.contains(ip("192.168.0.1")));
    }
}
