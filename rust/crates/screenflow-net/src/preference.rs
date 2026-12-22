//! A rede que a pessoa prefere para transmitir e para a call (`NetworkPreference.cs`): "auto", "radmin", "tailscale" ou
//! "local". A escolha só decide qual rede vem primeiro; se ela não estiver ligada, cai no automático, que põe o
//! Tailscale primeiro e só usa o Radmin VPN quando o Tailscale não está ligado (depois a rede local).

use crate::local_networks::NetworkKind;
use screenflow_room::text;

pub const AUTO: &str = "auto";

pub const VALUES: [&str; 4] = [AUTO, "radmin", "tailscale", "local"];

/// A ordem do automático: Tailscale, Radmin VPN, rede local, outras.
pub const AUTO_ORDER: [NetworkKind; 4] = [NetworkKind::Tailscale, NetworkKind::Radmin, NetworkKind::Local, NetworkKind::Other];

/// O valor guardado, ou "auto" quando vier vazio ou desconhecido (arquivo de configuração editado à mão).
pub fn clean(value: Option<&str>) -> &'static str {
    let Some(value) = value else { return AUTO };
    let lower = text::lower_invariant(text::trim(value));
    VALUES.iter().copied().find(|v| *v == lower).unwrap_or(AUTO)
}

pub fn kind_of(value: Option<&str>) -> Option<NetworkKind> {
    match clean(value) {
        "radmin" => Some(NetworkKind::Radmin),
        "tailscale" => Some(NetworkKind::Tailscale),
        "local" => Some(NetworkKind::Local),
        _ => None,
    }
}

pub fn label(value: Option<&str>) -> &'static str {
    match clean(value) {
        "radmin" => "Radmin VPN",
        "tailscale" => "Tailscale",
        "local" => "Rede local",
        _ => "Automática (Tailscale primeiro)",
    }
}

/// A posição da rede no automático (menor vem antes).
pub fn rank(kind: NetworkKind) -> i32 {
    match kind {
        NetworkKind::Tailscale => 0,
        NetworkKind::Radmin => 1,
        NetworkKind::Local => 2,
        NetworkKind::Other => 3,
    }
}

/// A opção que vale: a da rede preferida (se existir), senão a primeira na ordem do automático. `None` quando não há
/// opção nenhuma.
pub fn pick<'a, T>(preference: Option<&str>, options: &'a [T], kind_of_option: impl Fn(&T) -> NetworkKind) -> Option<&'a T> {
    if let Some(wanted) = kind_of(preference)
        && let Some(chosen) = options.iter().find(|o| kind_of_option(o) == wanted)
    {
        return Some(chosen);
    }
    AUTO_ORDER.iter().find_map(|kind| options.iter().find(|o| kind_of_option(o) == *kind)).or(options.first())
}
