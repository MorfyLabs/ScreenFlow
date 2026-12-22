//! O Tailscale (`Tailscale.cs`, desde a 1.4.1): o estado lido de `tailscale status --json`, o link de login que o
//! `tailscale up` imprime e de onde baixar o MSI (a página oficial de pacotes, só por HTTPS). Nunca usa chave de
//! autenticação: quem instala entra na própria conta pelo navegador.

use crate::dotnet_version;
use crate::weblink::{self, Link};
use regex::Regex;
use screenflow_room::json_doc::{self, Json};
use screenflow_room::{spaces, text};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::LazyLock;

pub use crate::local_networks::{is_tailscale, is_tailscale_adapter_name};

/// Um PC da rede do Tailscale, como o `tailscale status --json` mostra.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailscalePeer {
    pub host_name: String,
    pub dns_name: String,
    pub address: Ipv4Addr,
    pub os: String,
    pub online: bool,
}

/// O estado do Tailscale neste PC: se está ligado, o endereço deste PC e os outros PCs da rede. O Tailscale não repassa
/// broadcast, então a sala e a descoberta falam direto com o endereço de cada PC daqui.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailscaleStatus {
    pub backend_state: String,
    pub self_address: Option<Ipv4Addr>,
    pub self_name: Option<String>,
    pub peers: Vec<TailscalePeer>,
    pub auth_url: Option<String>,
}

/// O máximo de PCs lidos da lista.
pub const MAX_PEERS: usize = 512;

impl TailscaleStatus {
    pub fn running(&self) -> bool {
        self.backend_state == "Running"
    }

    /// Precisa entrar na conta (o Tailscale está instalado mas ainda não logou).
    pub fn needs_login(&self) -> bool {
        matches!(self.backend_state.as_str(), "NeedsLogin" | "NoState") || self.auth_url.as_deref().is_some_and(|u| !u.is_empty())
    }

    /// Lê a saída de `tailscale status --json`. `None` se não for o que o Tailscale imprime.
    ///
    /// Diferença de propósito: um texto com uma metade de emoji solta faz o C# soltar uma exceção que não é a de JSON
    /// inválido; aqui dá `None`, como qualquer saída estranha.
    pub fn parse(json: &str) -> Option<TailscaleStatus> {
        let root = json_doc::parse_document_with_depth(json, 16)?;
        if !matches!(root, Json::Object(_)) {
            return None;
        }
        let state = match root.get("BackendState") {
            Some(Json::Text(value)) => value.clone().ok()?,
            _ => String::new(),
        };
        let auth = match root.get("AuthURL") {
            Some(Json::Text(value)) => {
                let link = value.clone().ok()?;
                (!link.is_empty() && is_login_url(Some(&link))).then_some(link)
            }
            _ => None,
        };
        let (mut self_address, mut self_name) = (None, None);
        if let Some(me @ Json::Object(_)) = root.get("Self") {
            self_address = first_ipv4(me);
            self_name = text_of(me, "HostName")?;
        }
        if self_address.is_none() {
            self_address = root.get("TailscaleIPs").and_then(first_ipv4);
        }
        let mut peers = Vec::new();
        if let Some(Json::Object(map)) = root.get("Peer") {
            for (_, peer) in map {
                if peers.len() >= MAX_PEERS {
                    break;
                }
                if !matches!(peer, Json::Object(_)) {
                    continue;
                }
                let Some(address) = first_ipv4(peer) else { continue };
                peers.push(TailscalePeer {
                    host_name: text_of(peer, "HostName")?.unwrap_or_else(|| address.to_string()),
                    dns_name: text_of(peer, "DNSName")?.unwrap_or_default().trim_end_matches('.').to_string(),
                    address,
                    os: text_of(peer, "OS")?.unwrap_or_default(),
                    online: matches!(peer.get("Online"), Some(Json::Bool(true))),
                });
            }
        }
        Some(TailscaleStatus { backend_state: state, self_address, self_name, peers, auth_url: auth })
    }
}

/// Um campo de texto: `Some(None)` quando falta ou não é texto; `None` quando o texto tem uma metade de emoji solta.
fn text_of(element: &Json, name: &str) -> Option<Option<String>> {
    match element.get(name) {
        Some(Json::Text(value)) => value.clone().ok().map(Some),
        _ => Some(None),
    }
}

/// O primeiro IPv4 do Tailscale em "TailscaleIPs" (o objeto do PC ou a própria lista).
fn first_ipv4(element: &Json) -> Option<Ipv4Addr> {
    let list = match element {
        Json::Object(_) => element.get("TailscaleIPs")?,
        other => other,
    };
    let Json::Array(items) = list else { return None };
    items.iter().find_map(|item| match item {
        Json::Text(Ok(text)) => spaces::parse_ipv4(text).filter(|a| is_tailscale(IpAddr::V4(*a))),
        _ => None,
    })
}

/// O link de login que o `tailscale up` imprime: só endereços do próprio Tailscale, por HTTPS.
pub fn is_login_url(text_in: Option<&str>) -> bool {
    text_in.is_some_and(|t| !t.is_empty()) && weblink::parse(text_in.unwrap_or_default()).is_some_and(|u| u.is_plain_https() && u.host == "login.tailscale.com")
}

static LOGIN_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://login\.tailscale\.com/a/[A-Za-z0-9]{4,64}\b").unwrap());

/// O link de login no meio do que o `tailscale up` escreveu (`None` se não tem).
pub fn find_login_url(output: &str) -> Option<String> {
    LOGIN_LINK.find(output).map(|m| m.as_str().to_string())
}

pub const PACKAGES_PAGE: &str = "https://pkgs.tailscale.com/stable/";
pub const HOME_PAGE: &str = "https://tailscale.com/download";
pub const KNOWN_VERSION: &str = "1.104.7";

/// Quem assina o instalador do Tailscale (o nome começa assim: "Tailscale Inc.").
pub const PUBLISHER: &str = "Tailscale";

/// O MSI tem uns 30 MB: menos que 1 MB é uma página de erro; mais que 300 MB não é o Tailscale.
pub const MIN_BYTES: i64 = 1_000_000;
pub const MAX_BYTES: i64 = 300_000_000;

/// MSI sem janelas e sem reiniciar. TS_UNATTENDEDMODE deixa o Tailscale ligado mesmo sem ninguém logado no Windows (o
/// PC servidor continua na rede depois de reiniciar).
pub fn silent_arguments(msi: &str, unattended: bool) -> String {
    format!("/i \"{msi}\" /quiet /norestart{}", if unattended { " TS_UNATTENDEDMODE=always" } else { "" })
}

static MSI_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)tailscale-setup-(?<version>\d+\.\d+\.\d+)-(?<arch>amd64|arm64|x86)\.msi").unwrap());

/// A arquitetura do MSI para este Windows ("amd64", "arm64" ou "x86").
pub fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "amd64",
    }
}

pub fn known_installer(arch: &str) -> String {
    format!("{PACKAGES_PAGE}tailscale-setup-{KNOWN_VERSION}-{arch}.msi")
}

/// O MSI mais novo da página de pacotes para a arquitetura (`None` se nenhum link serve).
pub fn find_installer(html: &str, page: &str, arch: &str) -> Option<Link> {
    let mut best: Option<(Link, [i64; 4])> = None;
    for captures in MSI_NAME.captures_iter(html) {
        if !captures["arch"].eq_ignore_ascii_case(arch) {
            continue;
        }
        let Some(version) = dotnet_version::parse(&captures["version"]) else { continue };
        let Some(url) = weblink::resolve(page, &captures[0]).filter(is_allowed) else { continue };
        if best.as_ref().is_some_and(|(_, v)| version <= *v) {
            continue;
        }
        best = Some((url, version));
    }
    best.map(|(url, _)| url)
}

/// Só HTTPS, só pkgs.tailscale.com e só um arquivo "tailscale-setup-x.y.z-arq.msi" na pasta /stable/.
pub fn is_allowed(url: &Link) -> bool {
    let name = url.file_name();
    url.is_plain_https()
        && url.host == "pkgs.tailscale.com"
        && url.path.starts_with("/stable/")
        && MSI_NAME.find(name).is_some_and(|m| m.len() == name.len())
}

pub fn version_of(url: &Link) -> String {
    MSI_NAME.captures(url.file_name()).map(|c| c["version"].to_string()).unwrap_or_default()
}

/// O SHA-256 em hexadecimal no começo do arquivo ".sha256" (`None` se não for isso).
pub fn parse_sha256(text_in: &str) -> Option<String> {
    let first = text::trim(text_in).split(text::is_white_space).find(|p| !p.is_empty())?;
    (first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

/// O que o código de saída do msiexec quer dizer; `None` quando deu certo.
pub fn explain_exit_code(code: i32) -> Option<String> {
    Some(match code {
        // 3010/1641: instalou e pede para reiniciar; 1638: já tem uma versão instalada.
        0 | 3010 | 1641 | 1638 => return None,
        1602 => "A instalação do Tailscale foi cancelada.".into(),
        1618 => "Outra instalação está rodando no Windows. Espere terminar e tente de novo.".into(),
        1603 => "O instalador do Tailscale deu erro no meio da instalação. Tente de novo ou instale pelo site.".into(),
        _ => format!("O instalador do Tailscale terminou com o erro {code}. Tente de novo ou instale pelo site."),
    })
}
