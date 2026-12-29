//! As redes deste PC (1.4.1), no Windows e no Linux: o Tailscale (100.64.0.0/10), o Radmin VPN (26.0.0.0/8), a rede
//! local (10/8, 172.16/12, 192.168/16) e o resto. Porta de `Network/LocalNetworks.cs`, `TailscaleAddress` e
//! `RadminAddress`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NetworkKind {
    Tailscale,
    Radmin,
    Local,
    Other,
}

/// Um IPv4 deste PC e de que rede ele é.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalNetworkAddress {
    pub adapter: String,
    pub address: Ipv4Addr,
    pub kind: NetworkKind,
    pub is_up: bool,
}

impl LocalNetworkAddress {
    pub fn label(&self) -> &'static str {
        label(self.kind)
    }
}

pub fn is_tailscale(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
}

pub fn is_tailscale_adapter_name(text: Option<&str>) -> bool {
    text.is_some_and(|t| t.to_lowercase().contains("tailscale"))
}

pub fn is_radmin(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(v4) if v4.octets()[0] == 26)
}

pub fn is_radmin_adapter_name(text: Option<&str>) -> bool {
    text.is_some_and(|t| t.to_lowercase().contains("radmin vpn"))
}

pub fn classify(adapter_name: Option<&str>, adapter_description: Option<&str>, address: IpAddr) -> NetworkKind {
    if is_tailscale(address) || is_tailscale_adapter_name(adapter_name) || is_tailscale_adapter_name(adapter_description) {
        return NetworkKind::Tailscale;
    }
    if is_radmin(address) || is_radmin_adapter_name(adapter_name) || is_radmin_adapter_name(adapter_description) {
        return NetworkKind::Radmin;
    }
    if is_private(address) { NetworkKind::Local } else { NetworkKind::Other }
}

pub fn is_private(address: IpAddr) -> bool {
    let IpAddr::V4(v4) = address else { return false };
    let b = v4.octets();
    b[0] == 10 || (b[0] == 172 && (b[1] & 0xF0) == 16) || (b[0] == 192 && b[1] == 168)
}

pub fn label(kind: NetworkKind) -> &'static str {
    match kind {
        NetworkKind::Tailscale => "Tailscale",
        NetworkKind::Radmin => "Radmin VPN",
        NetworkKind::Local => "rede local",
        NetworkKind::Other => "outra rede",
    }
}

/// Os IPv4 deste PC (sem loopback nem 169.254.x), o Tailscale e o Radmin primeiro. O sistema só lista as placas
/// ligadas, então `is_up` é sempre verdadeiro aqui (o C# também mostrava as desligadas, marcadas).
pub fn list() -> Vec<LocalNetworkAddress> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    let mut result: Vec<LocalNetworkAddress> = interfaces
        .into_iter()
        .filter(|nic| !nic.is_loopback())
        .filter_map(|nic| match nic.ip() {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => Some(LocalNetworkAddress {
                kind: classify(Some(&nic.name), None, IpAddr::V4(v4)),
                adapter: nic.name,
                address: v4,
                is_up: true,
            }),
            _ => None,
        })
        .collect();
    result.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.adapter.to_uppercase().cmp(&b.adapter.to_uppercase())));
    result
}

/// Um IPv4 de uma placa, com a máscara, para calcular o broadcast (porta de `RadminNetwork.GetIPv4Adapters`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterAddress {
    pub adapter: String,
    pub address: Ipv4Addr,
    pub mask: Option<Ipv4Addr>,
    pub is_up: bool,
}

/// Os broadcasts para a presença da sala (porta de `NetworkRoom.RadminBroadcasts`): placas ligadas, só as do
/// Radmin (pelo nome ou pelo IP 26.x) ou também a rede local se `include_lan`; sem loopback nem 169.254.x; sem
/// repetidos, na ordem das placas.
pub fn radmin_broadcasts_from(adapters: &[AdapterAddress], include_lan: bool) -> Vec<IpAddr> {
    let mut result: Vec<IpAddr> = Vec::new();
    for a in adapters {
        let radmin = is_radmin_adapter_name(Some(&a.adapter)) || is_radmin(IpAddr::V4(a.address));
        if !a.is_up || !(radmin || include_lan) || a.address.is_loopback() || a.address.octets()[..2] == [169, 254] {
            continue;
        }
        let broadcast = IpAddr::V4(crate::radmin::broadcast_for(a.address, a.mask));
        if !result.contains(&broadcast) {
            result.push(broadcast);
        }
    }
    result
}

/// [`radmin_broadcasts_from`] com as placas deste PC.
pub fn radmin_broadcasts(include_lan: bool) -> Vec<IpAddr> {
    radmin_broadcasts_from(&adapters(), include_lan)
}

/// As placas ligadas deste PC, com a máscara (sem loopback nem 169.254.x).
pub fn adapters() -> Vec<AdapterAddress> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    interfaces
        .into_iter()
        .filter(|nic| !nic.is_loopback())
        .filter_map(|nic| match nic.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_link_local() => {
                Some(AdapterAddress { mask: Some(v4.netmask), address: v4.ip, adapter: nic.name, is_up: true })
            }
            _ => None,
        })
        .collect()
}

/// De que rede é uma placa.
pub fn kind_of(adapter: &AdapterAddress) -> NetworkKind {
    classify(Some(&adapter.adapter), None, IpAddr::V4(adapter.address))
}

/// A "placa" de um servidor que só fala pelo servidor ScreenFlow: nenhuma rede deste PC.
pub const RELAY_ONLY: &str = "screenflow";

/// As placas por onde um servidor por rede fala: nada = o Tailscale e o Radmin VPN (o Tailscale primeiro), "*" = todas,
/// senão a placa com esse nome.
pub fn space_adapters(adapter: Option<&str>) -> Vec<AdapterAddress> {
    let mut up = adapters();
    match adapter {
        None => {
            up.retain(|a| matches!(kind_of(a), NetworkKind::Tailscale | NetworkKind::Radmin));
            up.sort_by_key(kind_of);
        }
        Some("*") => {}
        Some(name) => up.retain(|a| a.adapter.to_lowercase() == name.to_lowercase()),
    }
    up
}

/// Os broadcasts de [`space_adapters`], sem repetidos.
pub fn space_broadcasts(adapter: Option<&str>) -> Vec<IpAddr> {
    let mut result: Vec<IpAddr> = Vec::new();
    for a in space_adapters(adapter) {
        let broadcast = IpAddr::V4(crate::radmin::broadcast_for(a.address, a.mask));
        if !result.contains(&broadcast) {
            result.push(broadcast);
        }
    }
    result
}

/// Os IPv4 das placas deste PC, com a máscara (sem loopback).
pub fn ipv4_networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    interfaces
        .into_iter()
        .filter(|nic| !nic.is_loopback())
        .filter_map(|nic| match nic.addr {
            if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.netmask)),
            _ => None,
        })
        .collect()
}

/// O endereço deste PC que o sistema usa para chegar em `remote` (`None` se não tem rota).
pub fn route_to(remote: IpAddr) -> Option<IpAddr> {
    let bind: SocketAddr = if remote.is_ipv4() { "0.0.0.0:0".parse().unwrap() } else { "[::]:0".parse().unwrap() };
    let probe = UdpSocket::bind(bind).ok()?;
    probe.connect(SocketAddr::new(remote, 9)).ok()?;
    probe.local_addr().ok().map(|a| a.ip())
}

/// "100.101.102.103", "servidor:47810" ou "meu-pc.tailnet.ts.net" → endereço e porta (a porta padrão se não veio).
pub fn try_split_host_port(input: Option<&str>, default_port: i32) -> Option<(String, i32)> {
    let text = input?.trim();
    if text.is_empty() || text.contains("://") {
        return None;
    }
    let mut host = text;
    let mut port = default_port;
    if let Some(colon) = text.rfind(':')
        && colon > 0
        && text.find(':') == Some(colon)
    {
        port = text[colon + 1..].trim().parse::<i32>().ok().filter(|p| (1..=65535).contains(p))?;
        host = &text[..colon];
    }
    if host.is_empty() || host.len() > 253 || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return None;
    }
    Some((host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn classifies_the_networks() {
        assert_eq!(classify(None, None, ip("100.64.0.1")), NetworkKind::Tailscale);
        assert_eq!(classify(None, None, ip("100.128.0.1")), NetworkKind::Other);
        assert_eq!(classify(Some("Tailscale"), None, ip("192.168.0.1")), NetworkKind::Tailscale);
        assert_eq!(classify(None, None, ip("26.1.2.3")), NetworkKind::Radmin);
        assert_eq!(classify(None, Some("Famatech Radmin VPN Ethernet Adapter"), ip("8.8.8.8")), NetworkKind::Radmin);
        assert_eq!(classify(None, None, ip("172.31.0.1")), NetworkKind::Local);
        assert_eq!(classify(None, None, ip("172.32.0.1")), NetworkKind::Other);
        assert_eq!(classify(None, None, ip("::1")), NetworkKind::Other);
    }

    #[test]
    fn splits_host_and_port() {
        assert_eq!(try_split_host_port(Some(" servidor:47810 "), 1), Some(("servidor".into(), 47810)));
        assert_eq!(try_split_host_port(Some("meu-pc.tailnet.ts.net"), 47810), Some(("meu-pc.tailnet.ts.net".into(), 47810)));
        assert_eq!(try_split_host_port(Some("x:0"), 1), None);
        assert_eq!(try_split_host_port(Some("http://x"), 1), None);
        assert_eq!(try_split_host_port(Some("::1"), 1), None);
        assert_eq!(try_split_host_port(Some("a b"), 1), None);
        assert_eq!(try_split_host_port(None, 1), None);
    }

    #[test]
    fn room_broadcasts_take_radmin_and_optionally_the_lan() {
        let nic = |name: &str, address: &str, mask: Option<&str>, is_up: bool| AdapterAddress {
            adapter: name.into(),
            address: address.parse().unwrap(),
            mask: mask.map(|m| m.parse().unwrap()),
            is_up,
        };
        let adapters = [
            nic("Radmin VPN", "26.10.20.30", None, true),
            nic("Ethernet", "192.168.0.10", Some("255.255.255.0"), true),
            nic("Wi-Fi", "192.168.0.11", Some("255.255.255.0"), true),
            nic("Outra", "26.1.1.1", Some("255.0.0.0"), true),
            nic("Desligada", "10.0.0.5", Some("255.0.0.0"), false),
            nic("APIPA", "169.254.3.4", Some("255.255.0.0"), true),
            nic("Loop", "127.0.0.1", Some("255.0.0.0"), true),
        ];
        assert_eq!(radmin_broadcasts_from(&adapters, false), vec![ip("26.255.255.255")]);
        assert_eq!(radmin_broadcasts_from(&adapters, true), vec![ip("26.255.255.255"), ip("192.168.0.255")]);
        assert_eq!(radmin_broadcasts_from(&[nic("Radmin VPN", "10.1.2.3", Some("255.255.0.0"), true)], false), vec![ip("10.1.255.255")]);
    }
}
