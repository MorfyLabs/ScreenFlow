//! Endereços do caminho de mídia UDP. Porta das partes puras de `MediaEndpoints.cs`: os sockets de mídia são IPv6 em
//! modo dual quando o sistema deixa, e um viewer IPv4 aparece como `::ffff:a.b.c.d`. O resto do app fala IPv4, então
//! tudo que sai do socket passa por [`normalize`]. (A criação do socket e a sondagem do IPv6 ficam com a camada de rede.)

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Variável de ambiente que força IPv4 se algum driver se comportar mal com o modo dual.
pub const FORCE_IPV4_VARIABLE: &str = "SCREENFLOW_UDP_IPV4";

pub fn ipv4_forced() -> bool {
    matches!(std::env::var(FORCE_IPV4_VARIABLE).as_deref(), Ok("1" | "true"))
}

/// O endereço certo para o bind: `0.0.0.0` vira `::` (IPv4 e IPv6) e IPv4 vira IPv4-mapeado.
pub fn for_bind(address: IpAddr, ipv6: bool) -> IpAddr {
    if !ipv6 {
        return normalize_ip(address);
    }
    match address {
        IpAddr::V6(_) => address,
        IpAddr::V4(v4) if v4 == Ipv4Addr::UNSPECIFIED => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        IpAddr::V4(v4) => IpAddr::V6(v4.to_ipv6_mapped()),
    }
}

/// O endpoint na família dos sockets de mídia (o que vai para o `send_to`).
pub fn for_socket(endpoint: SocketAddr, ipv6: bool) -> SocketAddr {
    match (ipv6, endpoint.ip()) {
        (true, IpAddr::V4(v4)) => SocketAddr::new(IpAddr::V6(v4.to_ipv6_mapped()), endpoint.port()),
        (false, _) => normalize(endpoint),
        _ => endpoint,
    }
}

/// O IPv4-mapeado de volta a IPv4 (para comparar com os endereços que o app guarda).
pub fn normalize_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(address, IpAddr::V4),
        _ => address,
    }
}

pub fn normalize(endpoint: SocketAddr) -> SocketAddr {
    SocketAddr::new(normalize_ip(endpoint.ip()), endpoint.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_and_unmaps() {
        let v4: IpAddr = "26.1.2.3".parse().unwrap();
        let mapped: IpAddr = "::ffff:26.1.2.3".parse().unwrap();
        let v6: IpAddr = "fd00::1".parse().unwrap();
        assert_eq!(for_bind(v4, true), mapped);
        assert_eq!(for_bind("0.0.0.0".parse().unwrap(), true), "::".parse::<IpAddr>().unwrap());
        assert_eq!(for_bind(mapped, false), v4);
        assert_eq!(for_bind(v6, true), v6);
        assert_eq!(normalize_ip(mapped), v4);
        assert_eq!(normalize_ip(v6), v6);
        let endpoint = SocketAddr::new(v4, 47800);
        assert_eq!(for_socket(endpoint, true), SocketAddr::new(mapped, 47800));
        assert_eq!(for_socket(SocketAddr::new(mapped, 47800), false), endpoint);
        assert_eq!(normalize(for_socket(endpoint, true)), endpoint);
    }
}
