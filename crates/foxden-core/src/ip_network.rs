//! `IpNetwork`: an address prefix such as `10.0.0.0/8`, parsed as .NET 8's
//! `System.Net.IPNetwork.TryParse` does, plus Jellyfin's subnet lists
//! (`NetworkUtils.TryParseToSubnet`).

use std::net::IpAddr;

/// A CIDR network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNetwork {
    prefix: IpAddr,
    prefix_length: u8,
}

impl IpNetwork {
    /// `address/length`; `None` for a bad address or length, or when the
    /// address has bits set past the prefix (`10.0.0.1/8`), as in .NET.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (address, length) = text.split_once('/')?;
        let prefix: IpAddr = address.parse().ok()?;
        if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let prefix_length: u8 = length.parse().ok()?;
        let network = Self::new(prefix, prefix_length)?;
        (network.masked(prefix) == bits(prefix)).then_some(network)
    }

    /// Jellyfin `TryParseToSubnet`: trimmed text, an optional leading `!`
    /// (returned as `true`), then `address/length` or a single address
    /// (`/32` or `/128`; the unspecified `0.0.0.0` or `::` is its whole
    /// family, `/0`, as `NetworkConstants.IPv4Any` and `IPv6Any`).
    #[must_use]
    pub fn parse_subnet(text: &str) -> Option<(Self, bool)> {
        let text = text.trim();
        let (text, negated) = text
            .strip_prefix('!')
            .map_or((text, false), |rest| (rest, true));
        let network = if text.contains('/') {
            Self::parse(text)?
        } else {
            let address: IpAddr = text.parse().ok()?;
            let length = if address.is_unspecified() {
                0
            } else if address.is_ipv4() {
                32
            } else {
                128
            };
            Self::new(address, length)?
        };
        Some((network, negated))
    }

    /// A network from parts; `None` when the length is too long.
    #[must_use]
    pub const fn new(prefix: IpAddr, prefix_length: u8) -> Option<Self> {
        let max = if prefix.is_ipv4() { 32 } else { 128 };
        if prefix_length > max {
            return None;
        }
        Some(Self {
            prefix,
            prefix_length,
        })
    }

    /// The prefix length in bits.
    #[must_use]
    pub const fn prefix_length(&self) -> u8 {
        self.prefix_length
    }

    /// The network's address.
    #[must_use]
    pub const fn prefix(&self) -> IpAddr {
        self.prefix
    }

    /// Whether `address` (same family only) is inside the network.
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        address.is_ipv4() == self.prefix.is_ipv4()
            && self.masked(address) == self.masked(self.prefix)
    }

    /// `address` as a 128-bit number with the bits past the prefix cleared.
    fn masked(&self, address: IpAddr) -> u128 {
        let width = if address.is_ipv4() { 32 } else { 128 };
        let host_bits = width - u32::from(self.prefix_length);
        let mask = if host_bits >= 128 {
            0
        } else {
            u128::MAX << host_bits
        };
        bits(address) & mask
    }
}

/// The address as a number (IPv4 in the low 32 bits).
fn bits(address: IpAddr) -> u128 {
    match address {
        IpAddr::V4(v4) => u128::from(u32::from(v4)),
        IpAddr::V6(v6) => u128::from(v6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn parses_like_dotnet() {
        assert!(IpNetwork::parse("10.0.0.0/8").is_some());
        assert!(IpNetwork::parse("10.0.0.1/8").is_none(), "host bits set");
        assert!(IpNetwork::parse("10.0.0.0/33").is_none());
        assert!(IpNetwork::parse("10.0.0.0/").is_none());
        assert!(IpNetwork::parse("10.0.0.0/+8").is_none());
        assert!(IpNetwork::parse("fd00::/8").is_some());
        assert!(IpNetwork::parse("0.0.0.0/0").is_some());
        assert!(IpNetwork::parse("10.0.0.0").is_none());
    }

    #[test]
    fn subnets_like_jellyfin() {
        let (network, negated) = IpNetwork::parse_subnet(" !192.168.1.0/24 ").unwrap();
        assert!(negated);
        assert!(network.contains(ip("192.168.1.9")));
        let (single, negated) = IpNetwork::parse_subnet("10.1.2.3").unwrap();
        assert!(!negated);
        assert!(single.contains(ip("10.1.2.3")) && !single.contains(ip("10.1.2.4")));
        assert!(IpNetwork::parse_subnet("host.lan").is_none());
    }

    #[test]
    fn an_unspecified_address_is_its_whole_family() {
        let (any, _) = IpNetwork::parse_subnet("0.0.0.0").unwrap();
        assert_eq!(any.prefix_length(), 0, "IPv4Any");
        assert!(any.contains(ip("8.8.8.8")) && !any.contains(ip("::1")));
        let (any, _) = IpNetwork::parse_subnet("::").unwrap();
        assert_eq!(any.prefix_length(), 0, "IPv6Any");
        assert!(any.contains(ip("2001:db8::1")) && !any.contains(ip("10.0.0.1")));
        let (single, _) = IpNetwork::parse_subnet("0.0.0.1").unwrap();
        assert_eq!(single.prefix_length(), 32);
    }

    #[test]
    fn contains_same_family_only() {
        let network = IpNetwork::parse("192.168.0.0/16").unwrap();
        assert!(network.contains(ip("192.168.4.5")));
        assert!(!network.contains(ip("192.169.0.1")));
        assert!(!network.contains(ip("::ffff:192.168.4.5")));
        assert!(
            IpNetwork::parse("0.0.0.0/0")
                .unwrap()
                .contains(ip("8.8.8.8"))
        );
        assert!(
            IpNetwork::parse("fd00::/8")
                .unwrap()
                .contains(ip("fd12::1"))
        );
    }
}
