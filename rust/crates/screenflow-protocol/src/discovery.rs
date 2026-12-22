//! Anúncio de transmissão por broadcast UDP (porta 47802). Porta de `ScreenFlow.Core/Protocol/Discovery.cs`:
//! JSON em camelCase, campos nulos omitidos, o modo como número.

use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

pub const APP_NAME: &str = "ScreenFlow";
pub const DISCOVERY_PORT: u16 = 47802;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryAnnouncement {
    pub app: String,
    pub protocol: i32,
    pub host_name: String,
    pub address: String,
    pub control_port: i32,
    pub version: String,
    pub pin_required: bool,
    pub viewers: i32,
    /// 0 = tela, 1 = câmera, 2 = só áudio.
    #[serde(default)]
    pub mode: i32,
    #[serde(default)]
    pub camera_overlay: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addresses: Option<Vec<String>>,
    #[serde(default)]
    pub members_only: bool,
}

impl DiscoveryAnnouncement {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("anúncio sempre serializa")
    }

    /// Lê um anúncio. `None` para lixo, mais de 2048 bytes, outro app ou sem endereço.
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.is_empty() || data.len() > 2048 {
            return None;
        }
        let announcement: Self = serde_json::from_slice(data).ok()?;
        (announcement.app == APP_NAME && !announcement.address.trim().is_empty()).then_some(announcement)
    }

    /// Todos os IPv4 para tentar: o principal primeiro, depois os outros válidos, sem repetir (no máximo 9).
    pub fn watch_addresses(&self) -> Vec<Ipv4Addr> {
        let mut list = Vec::new();
        let extra = self.addresses.iter().flatten();
        for text in std::iter::once(&self.address).chain(extra) {
            let Ok(address) = text.parse::<Ipv4Addr>() else { continue };
            if address.is_unspecified() || address.is_broadcast() || list.contains(&address) {
                continue;
            }
            list.push(address);
            if list.len() > 8 {
                break;
            }
        }
        list
    }

    /// Chave na lista: o endereço e, num servidor, o id da transmissão.
    pub fn key(&self) -> String {
        match &self.stream {
            Some(stream) if !stream.is_empty() => format!("{}/{}", self.address, stream),
            _ => self.address.clone(),
        }
    }
}
