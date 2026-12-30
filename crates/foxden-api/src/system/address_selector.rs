//! `AddressSelector`: the address the server tells a client to use
//! (`LocalAddress`), ported from Jellyfin's `NetworkManager.GetBindAddress`,
//! `FilterBindSettings` and `ApplicationHost.GetSmartApiUrl`/`GetLocalApiUrl`.
//! The server speaks plain HTTP only (ADR 0006), so `ListenWithHttps` is
//! always false.

use std::collections::HashSet;
use std::net::IpAddr;

use foxden_core::IpNetwork;
use foxden_core::LocalNetwork;
use foxden_model::generated::objects::NetworkConfiguration;

use crate::ClientOrigin;
use crate::NetworkInterface;
use crate::PublishedOverride;

/// The network view one `LocalAddress` is computed from.
#[derive(Debug, Clone)]
pub struct AddressSelector {
    lan: LocalNetwork,
    /// Interfaces after the bind settings.
    interfaces: Vec<NetworkInterface>,
    overrides: Vec<PublishedOverride>,
    startup_url: Option<String>,
    ipv4: bool,
    ipv6: bool,
    by_request: bool,
    http_port: u16,
    base_url: String,
}

impl AddressSelector {
    /// From the network configuration, the host's interfaces and the
    /// `--published-server-url` startup option.
    #[must_use]
    pub fn new(
        network: &NetworkConfiguration,
        interfaces: Vec<NetworkInterface>,
        startup_url: Option<&str>,
    ) -> Self {
        let (ipv4, ipv6) = (network.enable_i_pv4, network.enable_i_pv6);
        let lan = LocalNetwork::from_settings(&network.local_network_subnets, ipv4, ipv6);
        let interfaces = filter_bind_settings(network, interfaces);
        let overrides = PublishedOverride::parse(
            startup_url,
            &network.published_server_uri_by_subnet,
            lan.lan_subnets(),
            &interfaces,
        );
        Self {
            lan,
            interfaces,
            overrides,
            startup_url: startup_url.filter(|url| !url.is_empty()).map(str::to_owned),
            ipv4,
            ipv6,
            by_request: network.enable_published_server_uri_by_request,
            http_port: u16::try_from(network.internal_http_port).unwrap_or_default(),
            base_url: network.base_url.clone(),
        }
    }

    /// `GetSmartApiUrl(HttpRequest)`: the request's own host when
    /// `EnablePublishedServerUriByRequest` is on, else the published URL or
    /// the best bind address for the client.
    #[must_use]
    pub fn smart_api_url(&self, origin: &ClientOrigin) -> String {
        if self.by_request {
            let (host, port) = split_host(origin.host.as_deref().unwrap_or_default());
            let default_port = match origin.scheme.to_ascii_lowercase().as_str() {
                "http" => Some(80),
                "https" => Some(443),
                _ => None,
            };
            let port = port.filter(|port| Some(*port) != default_port);
            return self.local_api_url(host, Some(&origin.scheme), Some(port));
        }
        self.smart_api_url_for(origin.remote_ip)
    }

    /// `GetSmartApiUrl(IPAddress)`: the published URL, else the best bind
    /// address for a client at `remote`.
    #[must_use]
    pub fn smart_api_url_for(&self, remote: IpAddr) -> String {
        if let Some(url) = &self.startup_url {
            return url.trim_matches('/').to_owned();
        }
        let (bind, port) = self.bind_address(remote);
        self.local_api_url(bind.trim_matches('/'), None, port.map(Some))
    }

    /// The same with `port`, when known, as the HTTP port: the one the
    /// server really listens on, where Jellyfin always listens on the
    /// configured one.
    #[must_use]
    pub const fn with_listen_port(mut self, port: Option<u16>) -> Self {
        if let Some(port) = port {
            self.http_port = port;
        }
        self
    }

    /// `GetLocalApiUrl`: a host that already starts with `http` is used as is;
    /// else `scheme://host:port/baseurl` without the trailing slash. A port of
    /// `Some(None)` means "no port" (.NET's `-1`); `None` the HTTP port.
    #[must_use]
    pub fn local_api_url(
        &self,
        host: &str,
        scheme: Option<&str>,
        port: Option<Option<u16>>,
    ) -> String {
        // `get`: a host from the settings may hold a character across
        // byte 4 (`café.example`), where slicing would panic.
        if host
            .get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("http"))
        {
            return host.trim_end_matches('/').to_owned();
        }
        let scheme = scheme.unwrap_or("http");
        let mut url = format!("{scheme}://");
        if !host.is_empty() {
            if host.contains(':') && !host.starts_with('[') {
                url.push('[');
                url.push_str(host);
                url.push(']');
            } else {
                url.push_str(host);
            }
            if let Some(port) = port.unwrap_or(Some(self.http_port)) {
                url.push(':');
                url.push_str(&port.to_string());
            }
        }
        let path = if self.base_url.is_empty() {
            "/"
        } else {
            &self.base_url
        };
        if !path.starts_with('/') && !host.is_empty() {
            url.push('/');
        }
        url.push_str(&escape_path(path));
        url.trim_end_matches('/').to_owned()
    }

    /// `GetBindAddress(IPAddress source, out port)`: a matching published
    /// override, else a bind interface for the client's side of the network,
    /// else the first non-loopback interface (LAN first).
    #[must_use]
    pub fn bind_address(&self, source: IpAddr) -> (String, Option<u16>) {
        let source = source.to_canonical();
        let external = !self.lan.contains(source);
        if let Some(found) = self.matching_override(source, external) {
            return found;
        }
        if let Some(address) = self.matching_bind_interface(source, external) {
            return (format_ip(address), None);
        }
        if external && let Some(address) = self.matching_external_interface(source) {
            return (format_ip(address), None);
        }
        let mut available: Vec<&NetworkInterface> = self
            .interfaces
            .iter()
            .filter(|interface| !interface.address.is_loopback())
            .collect();
        available.sort_by_key(|interface| (!self.lan.contains(interface.address), interface.index));
        let Some(first) = available.first() else {
            let loopback = if self.ipv4 && !self.ipv6 {
                "127.0.0.1"
            } else {
                "::1"
            };
            return (loopback.to_owned(), None);
        };
        let chosen = available
            .iter()
            .find(|interface| interface.subnet.contains(source))
            .unwrap_or(first);
        (format_ip(chosen.address), None)
    }

    fn matching_override(&self, source: IpAddr, external: bool) -> Option<(String, Option<u16>)> {
        let mut candidates: Vec<&PublishedOverride> = self
            .overrides
            .iter()
            .filter(|entry| {
                if external {
                    entry.external
                } else {
                    entry.internal
                }
            })
            .filter(|entry| entry.subnet.contains(source))
            .collect();
        candidates.sort_by_key(|entry| std::cmp::Reverse(entry.subnet.prefix_length()));
        let mut by_index: Vec<&NetworkInterface> = self.interfaces.iter().collect();
        by_index.sort_by_key(|interface| interface.index);
        let uri = candidates.into_iter().find_map(|entry| {
            let has_interface = by_index
                .iter()
                .any(|interface| entry.subnet.contains(interface.address));
            (has_interface || entry.is_any()).then_some(entry.uri.as_str())
        })?;
        if uri.is_empty() {
            return None;
        }
        let parts: Vec<&str> = uri.split(':').collect();
        if parts.len() > 1
            && let Ok(port) = parts[1].parse::<u16>()
        {
            return Some((parts[0].to_owned(), Some(port)));
        }
        Some((uri.to_owned(), None))
    }

    fn matching_bind_interface(&self, source: IpAddr, external: bool) -> Option<IpAddr> {
        let side: Vec<&NetworkInterface> = self
            .interfaces
            .iter()
            .filter(|interface| {
                if external {
                    !self.lan.contains(interface.address) && !is_link_local(interface.address)
                } else {
                    self.lan.contains(interface.address)
                }
            })
            .collect();
        side.into_iter()
            .min_by_key(|interface| {
                (
                    !interface.subnet.contains(source),
                    std::cmp::Reverse(interface.subnet.prefix_length()),
                    interface.index,
                )
            })
            .map(|interface| interface.address)
    }

    fn matching_external_interface(&self, source: IpAddr) -> Option<IpAddr> {
        let mut external: Vec<&NetworkInterface> = self
            .interfaces
            .iter()
            .filter(|interface| !self.lan.contains(interface.address))
            .filter(|interface| interface.address.is_ipv4() == source.is_ipv4())
            .filter(|interface| !is_link_local(interface.address))
            .collect();
        external.sort_by_key(|interface| interface.index);
        let first = external.first()?;
        let chosen = external
            .iter()
            .find(|interface| interface.subnet.contains(source))
            .unwrap_or(first);
        Some(chosen.address)
    }
}

/// `FilterBindSettings`: `LocalNetworkAddresses` (addresses or interface
/// names) restrict the interfaces, virtual interfaces are dropped when
/// asked, disabled families go, and each address is kept once.
fn filter_bind_settings(
    network: &NetworkConfiguration,
    interfaces: Vec<NetworkInterface>,
) -> Vec<NetworkInterface> {
    let mut interfaces = interfaces;
    let addresses = &network.local_network_addresses;
    if addresses
        .first()
        .is_some_and(|first| !first.trim().is_empty())
    {
        let bind: HashSet<IpAddr> = addresses
            .iter()
            .filter_map(|entry| match IpNetwork::parse_subnet(entry) {
                Some((network, _)) => Some(network.prefix()),
                None => interfaces
                    .iter()
                    .find(|interface| interface.name.eq_ignore_ascii_case(entry))
                    .map(|interface| interface.address),
            })
            .collect();
        interfaces.retain(|interface| bind.contains(&interface.address));
        for ipv6 in [false, true] {
            let loopback = NetworkInterface::loopback(ipv6);
            if bind.contains(&loopback.address)
                && !interfaces.iter().any(|i| i.address == loopback.address)
            {
                interfaces.push(loopback);
            }
        }
    }
    if network.ignore_virtual_interfaces {
        for prefix in &network.virtual_interface_names {
            let prefix = prefix.replace('*', "").to_lowercase();
            interfaces.retain(|interface| !interface.name.to_lowercase().starts_with(&prefix));
        }
    }
    interfaces.retain(|interface| {
        if interface.address.is_ipv4() {
            network.enable_i_pv4
        } else {
            network.enable_i_pv6
        }
    });
    let mut seen = HashSet::new();
    interfaces.retain(|interface| seen.insert(interface.address));
    interfaces
}

/// `IsLinkLocalAddress`: `169.254.0.0/16` or IPv6 `fe80::/10`.
fn is_link_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    }
}

/// `NetworkUtils.FormatIPString`: IPv6 in brackets, without a zone.
fn format_ip(address: IpAddr) -> String {
    match address {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

/// .NET `HostString`: `host`, `host:port`, `[v6]`, `[v6]:port`; a bare IPv6
/// address has no port.
fn split_host(text: &str) -> (&str, Option<u16>) {
    if text.starts_with('[') {
        if let Some(end) = text.find(']') {
            let port = text[end + 1..]
                .strip_prefix(':')
                .and_then(|port| port.parse().ok());
            return (&text[..=end], port);
        }
        return (text, None);
    }
    match text.split_once(':') {
        Some((host, port)) if !port.contains(':') => (host, port.parse().ok()),
        _ => (text, None),
    }
}

/// `Uri.InternalEscapeString` for a path: percent-encodes what may not stand
/// in a URI path.
fn escape_path(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for byte in path.bytes() {
        let allowed = byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@%".contains(&byte);
        if allowed {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

#[cfg(test)]
mod tests;
