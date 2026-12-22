//! As regras de segurança da atualização pelo app (`UpdateIntegrity` da versão em C#, desde a 1.4.0): o instalador e o
//! SHA-256 só vêm por HTTPS de endereços do GitHub, o SHA-256 é obrigatório e precisa ter o formato certo, e o tamanho
//! baixado tem que bater com o anunciado. Qualquer falha cancela a atualização antes de rodar o instalador.

use crate::release::ReleaseInfo;
use screenflow_room::text;

/// Onde o GitHub guarda os arquivos dos releases (o download começa no github.com e é redirecionado para cá).
pub const TRUSTED_HOSTS: [&str; 5] = [
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// O maior instalador aceito quando o GitHub não informa o tamanho (o de verdade tem uns 90 MB).
pub const MAX_INSTALLER_BYTES: i64 = 1024 * 1024 * 1024;

/// O endereço é HTTPS, na porta padrão, sem usuário e de um dos servidores do GitHub (inclusive depois de um
/// redirecionamento).
///
/// Diferença de propósito: a leitura é mais estrita que a do `Uri` do .NET. Só aceita o nome do servidor escrito em
/// ASCII; o .NET também aceitaria, por exemplo, "ｇｉｔｈｕｂ.com" (letras largas), um hífen invisível no meio do nome
/// ou o ponto ideográfico "。", que ele converte para o mesmo endereço. Nada que o .NET recusa é aceito aqui.
pub fn is_trusted_url(url: Option<&str>) -> bool {
    let Some(url) = url else { return false };
    let url = url.trim_matches(|c: char| c <= ' ');
    let Some(scheme_end) = url.find("://") else { return false };
    if !url[..scheme_end].eq_ignore_ascii_case("https") {
        return false;
    }
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    if rest[authority_end..].starts_with('\\') {
        return false;
    }
    let mut authority = &rest[..authority_end];
    if let Some(at) = authority.rfind('@') {
        if at > 0 {
            return false;
        }
        authority = &authority[1..];
    }
    let (host, port) = match authority.find(':') {
        Some(colon) => (&authority[..colon], Some(&authority[colon + 1..])),
        None => (authority, None),
    };
    if let Some(port) = port
        && !port.is_empty()
        && !(port.bytes().all(|b| b.is_ascii_digit()) && port.trim_start_matches('0') == "443")
    {
        return false;
    }
    if rest[authority_end..].chars().any(|c| c.is_control()) {
        return false;
    }
    TRUSTED_HOSTS.iter().any(|trusted| host.eq_ignore_ascii_case(trusted))
}

/// O hash do arquivo .sha256 (o formato do `sha256sum`: "hash  nome" ou só o hash), em minúsculas. `None` se não tiver
/// um hash de 64 dígitos hexadecimais no começo.
pub fn parse_checksum(text_in: Option<&str>) -> Option<String> {
    let text_in = text_in?;
    if text_in.chars().all(text::is_white_space) {
        return None;
    }
    let trimmed = text::trim(text_in).trim_start_matches('\u{FEFF}');
    let first = trimmed.split([' ', '\t', '\r', '\n', '*']).find(|part| !part.is_empty())?;
    (first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

/// O que falta para o release poder ser instalado pelo app. `None` se está tudo certo.
pub fn problem(release: &ReleaseInfo) -> Option<&'static str> {
    problem_with(release, is_trusted_url)
}

/// [`problem`] com outra regra de confiança (nos testes, um servidor local).
pub fn problem_with(release: &ReleaseInfo, trusted: fn(Option<&str>) -> bool) -> Option<&'static str> {
    let Some(installer) = release.installer_url.as_deref() else {
        return Some("O release não tem o instalador.");
    };
    if !trusted(Some(installer)) {
        return Some("O instalador não vem por HTTPS do GitHub. Atualização cancelada.");
    }
    let Some(sha) = release.sha256_url.as_deref() else {
        return Some("O release não tem o arquivo .sha256 do instalador. Sem ele não dá para conferir o download, então a atualização foi cancelada.");
    };
    if !trusted(Some(sha)) {
        return Some("O arquivo .sha256 não vem por HTTPS do GitHub. Atualização cancelada.");
    }
    None
}

/// O download chegou inteiro (o GitHub informa o tamanho do arquivo; 0 quando não informa).
pub fn size_matches(expected: i64, actual: i64) -> bool {
    expected <= 0 || expected == actual
}

/// O download já passou do que podia ter: do tamanho anunciado ou, sem ele, de [`MAX_INSTALLER_BYTES`].
pub fn too_large(expected: i64, received: i64) -> bool {
    received > if expected > 0 { expected } else { MAX_INSTALLER_BYTES }
}
