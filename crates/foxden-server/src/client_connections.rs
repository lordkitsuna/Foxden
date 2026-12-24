//! `ClientConnections`: how many connections each client has open, so
//! that one host cannot take every connection `serve` allows.

use std::collections::HashMap;
use std::net::IpAddr;
use std::net::Ipv6Addr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use foxden_providers::public_addresses;

/// Which clients the per-client limit counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CappedClients {
    /// Clients on the internet only. Peers on loopback, private, shared
    /// (carrier NAT, VPN) and link-local networks are where reverse
    /// proxies and the household's devices connect from, and a proxy
    /// carries many clients over its connections.
    #[default]
    Public,
    /// Every TCP client (tests, which connect from loopback).
    All,
}

/// The open connections of each counted client.
#[derive(Debug)]
pub struct ClientConnections {
    limit: usize,
    capped: CappedClients,
    counts: Mutex<HashMap<IpAddr, usize>>,
}

impl ClientConnections {
    #[must_use]
    pub fn new(limit: usize, capped: CappedClients) -> Self {
        Self {
            limit,
            capped,
            counts: Mutex::new(HashMap::new()),
        }
    }

    /// Counts a connection from `address`, held until the permit is
    /// dropped; `None` when the client has its limit open already.
    #[must_use]
    pub fn admit(self: &Arc<Self>, address: IpAddr) -> Option<ClientPermit> {
        let counted = match self.capped {
            CappedClients::Public => public_addresses::is_public(address),
            CappedClients::All => true,
        };
        if !counted {
            return Some(ClientPermit::uncounted());
        }
        let key = client_key(address);
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(key).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(ClientPermit {
            counted: Some(Counted {
                connections: Arc::clone(self),
                key,
            }),
        })
    }

    fn release(&self, key: IpAddr) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&key);
            }
        }
    }
}

/// The client an address belongs to: an IPv4 address (also when mapped
/// into IPv6), or an IPv6 address's /64 network, which one host or
/// household is given whole and may pick addresses from at will.
fn client_key(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let network = v6.to_bits() & !u128::from(u64::MAX);
                IpAddr::V6(Ipv6Addr::from_bits(network))
            }
        },
    }
}

/// One connection of a client, counted while it lives.
#[derive(Debug)]
pub struct ClientPermit {
    counted: Option<Counted>,
}

impl ClientPermit {
    /// A connection the limit does not count (the Unix socket, local
    /// networks).
    #[must_use]
    pub const fn uncounted() -> Self {
        Self { counted: None }
    }
}

/// Where a counted connection is counted.
#[derive(Debug)]
struct Counted {
    connections: Arc<ClientConnections>,
    key: IpAddr,
}

impl Drop for ClientPermit {
    fn drop(&mut self) {
        if let Some(counted) = &self.counted {
            counted.connections.release(counted.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as an address; the counted ones are public resolvers.
    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    #[test]
    fn each_client_has_its_limit() {
        let connections = Arc::new(ClientConnections::new(2, CappedClients::Public));
        let first = connections.admit(ip("1.1.1.1"));
        let second = connections.admit(ip("1.1.1.1"));
        assert!(
            first.is_some() && second.is_some(),
            "two connections are allowed"
        );
        assert!(
            connections.admit(ip("1.1.1.1")).is_none(),
            "the third is refused"
        );
        assert!(
            connections.admit(ip("::ffff:1.1.1.1")).is_none(),
            "mapped into IPv6 it is the same client"
        );
        assert!(
            connections.admit(ip("9.9.9.9")).is_some(),
            "another client gets in"
        );
        drop(first);
        assert!(
            connections.admit(ip("1.1.1.1")).is_some(),
            "a closed connection frees its place"
        );
    }

    #[test]
    fn ipv6_clients_are_their_network() {
        let connections = Arc::new(ClientConnections::new(1, CappedClients::Public));
        let _held = connections
            .admit(ip("2a00:1450:4001:829::1"))
            .expect("first");
        assert!(
            connections
                .admit(ip("2a00:1450:4001:829:ffff::2"))
                .is_none(),
            "the same /64"
        );
        assert!(
            connections.admit(ip("2a00:1450:4001:830::1")).is_some(),
            "another /64"
        );
    }

    #[test]
    fn local_networks_are_not_counted() {
        let connections = Arc::new(ClientConnections::new(1, CappedClients::Public));
        let mut held = Vec::new();
        for address in ["127.0.0.1", "192.168.1.20", "10.0.0.3", "::1", "fd00::5"] {
            for _ in 0..3 {
                held.push(connections.admit(ip(address)).expect(address));
            }
        }
        let all = Arc::new(ClientConnections::new(1, CappedClients::All));
        let _held = all.admit(ip("127.0.0.1")).expect("first");
        assert!(
            all.admit(ip("127.0.0.1")).is_none(),
            "counted when every client is"
        );
    }
}
