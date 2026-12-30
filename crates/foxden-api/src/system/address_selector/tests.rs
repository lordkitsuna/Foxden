use foxden_core::IpNetwork;

use super::*;
use crate::config::config_defaults;

fn interface(name: &str, address: &str, length: u8, index: u32) -> NetworkInterface {
    let address: IpAddr = address.parse().unwrap();
    NetworkInterface {
        name: name.to_owned(),
        address,
        subnet: IpNetwork::new(address, length).unwrap(),
        index,
    }
}

fn host() -> Vec<NetworkInterface> {
    vec![
        interface("eth0", "192.168.1.10", 24, 2),
        interface("eth1", "10.0.0.5", 8, 3),
        interface("docker0", "172.17.0.1", 16, 4),
        interface("wan0", "203.0.113.7", 24, 5),
    ]
}

fn origin(ip: &str) -> ClientOrigin {
    ClientOrigin {
        remote_ip: ip.parse().unwrap(),
        ..ClientOrigin::unknown()
    }
}

fn select(network: &NetworkConfiguration) -> AddressSelector {
    AddressSelector::new(network, host(), None)
}

#[test]
fn lan_clients_get_the_interface_in_their_subnet() {
    let network = config_defaults::network_configuration();
    let selector = select(&network);
    assert_eq!(
        selector.smart_api_url(&origin("10.1.2.3")),
        "http://10.0.0.5:8096"
    );
    assert_eq!(
        selector.smart_api_url(&origin("192.168.1.77")),
        "http://192.168.1.10:8096"
    );
    // Loopback is local; no interface contains it, so the most specific LAN
    // interface by order wins.
    assert_eq!(
        selector.smart_api_url(&origin("127.0.0.1")),
        "http://192.168.1.10:8096"
    );
}

#[test]
fn the_port_listened_on_wins_over_the_configured_one() {
    let network = config_defaults::network_configuration();
    let selector = select(&network).with_listen_port(Some(38096));
    assert_eq!(
        selector.smart_api_url(&origin("192.168.1.77")),
        "http://192.168.1.10:38096"
    );
    let unknown = select(&network).with_listen_port(None);
    assert_eq!(
        unknown.smart_api_url(&origin("192.168.1.77")),
        "http://192.168.1.10:8096",
        "the configured port"
    );
}

#[test]
fn external_clients_get_an_external_interface() {
    let network = config_defaults::network_configuration();
    assert_eq!(
        select(&network).smart_api_url(&origin("198.51.100.1")),
        "http://203.0.113.7:8096"
    );
}

#[test]
fn virtual_interfaces_and_bind_addresses_filter() {
    let mut network = config_defaults::network_configuration();
    network.local_network_addresses = vec!["eth1".to_owned()];
    let selector = select(&network);
    assert_eq!(
        selector.smart_api_url(&origin("192.168.1.77")),
        "http://10.0.0.5:8096"
    );
    let mut network = config_defaults::network_configuration();
    network.ignore_virtual_interfaces = true;
    network.virtual_interface_names = vec!["veth*".to_owned(), "docker".to_owned()];
    let filtered = filter_bind_settings(&network, host());
    assert!(filtered.iter().all(|interface| interface.name != "docker0"));
}

#[test]
fn published_overrides() {
    let mut network = config_defaults::network_configuration();
    network.published_server_uri_by_subnet = vec![
        "external=https://media.example.com".to_owned(),
        "192.168.1.0/24=192.168.1.10:8920".to_owned(),
    ];
    let selector = select(&network);
    assert_eq!(
        selector.smart_api_url(&origin("198.51.100.1")),
        "https://media.example.com"
    );
    assert_eq!(
        selector.smart_api_url(&origin("192.168.1.77")),
        "http://192.168.1.10:8920"
    );
    assert_eq!(
        selector.smart_api_url(&origin("10.1.2.3")),
        "http://10.0.0.5:8096"
    );

    network.published_server_uri_by_subnet = vec!["no-equals-sign".to_owned(), "all=x".to_owned()];
    assert_eq!(
        select(&network).smart_api_url(&origin("198.51.100.1")),
        "http://203.0.113.7:8096",
        "a malformed entry drops every override"
    );
    let startup = AddressSelector::new(&network, host(), Some("https://jf.example/"));
    assert_eq!(
        startup.smart_api_url(&origin("10.1.2.3")),
        "https://jf.example"
    );
}

#[test]
fn by_request_uses_the_host_and_base_url() {
    let mut network = config_defaults::network_configuration();
    network.enable_published_server_uri_by_request = true;
    network.base_url = "/jf".to_owned();
    let selector = select(&network);
    let mut request = origin("198.51.100.1");
    request.host = Some("media.example.com".to_owned());
    request.scheme = "https".to_owned();
    assert_eq!(
        selector.smart_api_url(&request),
        "https://media.example.com/jf"
    );
    request.host = Some("media.example.com:443".to_owned());
    assert_eq!(
        selector.smart_api_url(&request),
        "https://media.example.com/jf"
    );
    request.host = Some("[::1]:8096".to_owned());
    request.scheme = "http".to_owned();
    assert_eq!(selector.smart_api_url(&request), "http://[::1]:8096/jf");
}

#[test]
fn no_interfaces_means_loopback() {
    let network = config_defaults::network_configuration();
    let selector = AddressSelector::new(&network, Vec::new(), None);
    assert_eq!(
        selector.smart_api_url(&origin("10.1.2.3")),
        "http://127.0.0.1:8096"
    );
}

#[test]
fn hosts_split_like_hoststring() {
    assert_eq!(split_host("a.example:81"), ("a.example", Some(81)));
    assert_eq!(split_host("a.example"), ("a.example", None));
    assert_eq!(split_host("[fe80::1]:81"), ("[fe80::1]", Some(81)));
    assert_eq!(split_host("fe80::1"), ("fe80::1", None));
}

#[test]
fn a_published_host_with_a_character_across_byte_four_is_used() {
    let mut network = config_defaults::network_configuration();
    // `é` takes bytes 3 and 4: the `http` check must not slice it.
    network.published_server_uri_by_subnet = vec!["all=café.example".to_owned()];
    assert_eq!(
        select(&network).smart_api_url(&origin("192.168.1.77")),
        "http://café.example:8096"
    );
}
