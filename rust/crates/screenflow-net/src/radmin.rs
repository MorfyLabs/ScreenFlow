//! O Radmin VPN (`RadminAddress.cs` e `RadminDownload.cs`): as regras de endereço da rede virtual (26.0.0.0/8) e de onde
//! e como baixar o instalador: o link que está na página oficial (a versão muda de tempos em tempos), só do site da
//! Famatech e por HTTPS. Se a página mudar e o link sumir, usa a última versão conhecida. O instalador é Inno Setup e é
//! assinado pela Famatech; a assinatura é conferida antes de rodar.

use crate::dotnet_version;
use crate::weblink::{self, Link};
use regex::Regex;
use screenflow_room::{spaces, text};
use std::net::Ipv4Addr;
use std::sync::LazyLock;

pub const NETWORK: Ipv4Addr = Ipv4Addr::new(26, 0, 0, 0);
pub const DEFAULT_MASK: Ipv4Addr = Ipv4Addr::new(255, 0, 0, 0);

pub use crate::local_networks::{is_radmin, is_radmin_adapter_name};

/// "26.1.2.3" ou "26.1.2.3:47801" → o IPv4 (lido como o `IPAddress.TryParse` do .NET, com as formas antigas).
pub fn try_parse_host(input: Option<&str>) -> Option<Ipv4Addr> {
    let input = input?;
    if input.chars().all(text::is_white_space) {
        return None;
    }
    let mut host = text::trim(input);
    if let Some(colon) = host.rfind(':')
        && colon > 0
        && host.find(':') == Some(colon)
    {
        host = &host[..colon];
    }
    spaces::parse_ipv4(host)
}

/// O endereço de broadcast da rede (com a máscara do Radmin se não vier outra).
pub fn broadcast_for(address: Ipv4Addr, mask: Option<Ipv4Addr>) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(address) | !u32::from(mask.unwrap_or(DEFAULT_MASK)))
}

pub const HOME_PAGE: &str = "https://www.radmin-vpn.com/";
pub const KNOWN_VERSION: &str = "2.1.4952.2";

/// Quem assina o instalador e os programas do Radmin VPN.
pub const PUBLISHER: &str = "Famatech";

/// Inno Setup sem janelas, sem perguntas e sem reiniciar o PC.
pub const SILENT_ARGUMENTS: &str = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-";

/// O instalador tem uns 55 MB: menos que 1 MB é uma página de erro; mais que 300 MB não é o Radmin.
pub const MIN_BYTES: i64 = 1_000_000;
pub const MAX_BYTES: i64 = 300_000_000;

const HOSTS: [&str; 3] = ["download.radmin-vpn.com", "www.radmin-vpn.com", "radmin-vpn.com"];

pub const KNOWN_INSTALLER: &str = "https://download.radmin-vpn.com/download/files/Radmin_VPN_2.1.4952.2.exe";

static INSTALLER_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)["'](?<url>[^"'<>\s]*?Radmin_VPN_(?<version>\d+(?:\.\d+){1,3})\.exe)["']"#).unwrap());
static INSTALLER_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^Radmin_VPN_(?<version>\d+(?:\.\d+){1,3})\.exe$").unwrap());

/// O link do instalador mais novo que aparece na página (`None` se nenhum link serve).
pub fn find_installer(html: &str, page: &str) -> Option<Link> {
    let mut best: Option<(Link, [i64; 4])> = None;
    for captures in INSTALLER_LINK.captures_iter(html) {
        let Some(url) = weblink::resolve(page, &captures["url"]).filter(is_allowed) else { continue };
        let Some(version) = dotnet_version::parse(&captures["version"]) else { continue };
        if best.as_ref().is_some_and(|(_, v)| version <= *v) {
            continue;
        }
        best = Some((url, version));
    }
    best.map(|(url, _)| url)
}

/// Só HTTPS, só os endereços da Famatech e só um arquivo "Radmin_VPN_x.y.z.exe".
pub fn is_allowed(url: &Link) -> bool {
    url.is_plain_https() && HOSTS.contains(&url.host.as_str()) && INSTALLER_NAME.is_match(url.file_name())
}

/// "2.1.4952.2" a partir do link (vazio se não der).
pub fn version_of(url: &Link) -> String {
    INSTALLER_NAME.captures(url.file_name()).map(|c| c["version"].to_string()).unwrap_or_default()
}

/// O que o código de saída do instalador (Inno Setup) quer dizer; `None` quando deu certo.
pub fn explain_exit_code(code: i32) -> Option<String> {
    Some(match code {
        0 => return None,
        1 | 3 => "O instalador do Radmin VPN não conseguiu começar. Tente de novo.".into(),
        2 | 5 => "A instalação do Radmin VPN foi cancelada.".into(),
        4 => "O instalador do Radmin VPN deu erro no meio da instalação. Tente de novo ou instale pelo site.".into(),
        8 => "O Windows precisa reiniciar antes de instalar o Radmin VPN. Reinicie o PC e tente de novo.".into(),
        _ => format!("O instalador do Radmin VPN terminou com o erro {code}. Tente de novo ou instale pelo site."),
    })
}
