//! `NetworkInterface`: one address of a host network interface (Jellyfin's
//! `IPData` from `NetworkManager.GetInterfacesCore`).

use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;

use foxden_core::IpNetwork;

/// An interface address with its subnet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterface {
    pub name: String,
    pub address: IpAddr,
    /// The address with the interface's prefix length.
    pub subnet: IpNetwork,
    /// The OS interface index (orders the interfaces).
    pub index: u32,
}

impl NetworkInterface {
    /// A loopback stand-in (`lo`).
    ///
    /// # Panics
    /// Never: the loopback prefix lengths (8, 128) are valid.
    #[must_use]
    pub fn loopback(ipv6: bool) -> Self {
        let (address, length) = if ipv6 {
            (IpAddr::V6(Ipv6Addr::LOCALHOST), 128)
        } else {
            (IpAddr::V4(Ipv4Addr::LOCALHOST), 8)
        };
        Self {
            name: "lo".to_owned(),
            address,
            subnet: IpNetwork::new(address, length).expect("loopback prefix lengths are valid"),
            index: 0,
        }
    }

    /// The host's addresses of the enabled families on interfaces that are
    /// up. Loopback interfaces are left out: .NET on Linux reports their
    /// status as Unknown, so Jellyfin never lists them. With none found,
    /// the loopback addresses stand in, as in Jellyfin.
    #[must_use]
    pub fn host_interfaces(ipv4: bool, ipv6: bool) -> Vec<Self> {
        let mut interfaces = Vec::new();
        match if_addrs::get_if_addrs() {
            Ok(found) => {
                for interface in found {
                    if !interface.is_oper_up() || interface.is_loopback() {
                        continue;
                    }
                    let (address, length) = match &interface.addr {
                        if_addrs::IfAddr::V4(v4) if ipv4 => (IpAddr::V4(v4.ip), v4.prefixlen),
                        if_addrs::IfAddr::V6(v6) if ipv6 => (IpAddr::V6(v6.ip), v6.prefixlen),
                        _ => continue,
                    };
                    let Some(subnet) = IpNetwork::new(address, length) else {
                        continue;
                    };
                    interfaces.push(Self {
                        name: interface.name.clone(),
                        address,
                        subnet,
                        index: interface.index.unwrap_or_default(),
                    });
                }
            }
            Err(error) => tracing::error!(%error, "cannot list network interfaces"),
        }
        if interfaces.is_empty() {
            tracing::warn!("no network interfaces found; using loopback");
            if ipv4 {
                interfaces.push(Self::loopback(false));
            }
            if ipv6 {
                interfaces.push(Self::loopback(true));
            }
        }
        interfaces
    }
}
