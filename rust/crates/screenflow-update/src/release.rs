//! O último release do GitHub (`ReleaseInfo` e `ReleaseParser` da versão em C#).

use screenflow_media::fmt::ordinal_upper;
use screenflow_room::json_doc::{self, Json};
use screenflow_room::text;
use std::fmt;

/// O fim do nome do instalador nos arquivos do release.
pub const INSTALLER_SUFFIX: &str = "-Setup-win-x64.exe";

/// Uma versão do app: maior, menor e correção (a quarta parte do .NET é ignorada, como no C#).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, build: u32) -> Self {
        Self { major, minor, build }
    }

    /// A versão de um tag do GitHub ("v1.8.5", "1.8.5-beta"), como o `ReleaseParser.TryParseVersion`.
    pub fn from_tag(tag: Option<&str>) -> Option<Version> {
        let tag = tag?;
        if tag.chars().all(text::is_white_space) {
            return None;
        }
        let mut text = text::trim(tag).trim_start_matches(['v', 'V']);
        if let Some(dash) = text.find(['-', '+'])
            && dash > 0
        {
            text = &text[..dash];
        }
        let parts = dotnet_version(text)?;
        Some(Version::new(parts[0], parts[1], parts.get(2).copied().unwrap_or(0)))
    }

    /// "1.8.5".
    pub fn display(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

/// `Version.TryParse`: de 2 a 4 partes separadas por ponto, cada uma lida como o `int.TryParse` com
/// `NumberStyles.Integer` e a cultura invariante, e nenhuma negativa.
fn dotnet_version(text: &str) -> Option<Vec<u32>> {
    let parts: Vec<&str> = text.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    parts.into_iter().map(dotnet_component).collect()
}

/// `int.TryParse(texto, NumberStyles.Integer, CultureInfo.InvariantCulture)` seguido de "não pode ser negativo".
fn dotnet_component(text: &str) -> Option<u32> {
    let is_space = |c: char| matches!(c, '\t'..='\r' | ' ');
    let rest = text.trim_start_matches(is_space);
    let (negative, rest) = match rest.as_bytes().first() {
        Some(b'-') => (true, &rest[1..]),
        Some(b'+') => (false, &rest[1..]),
        _ => (false, rest),
    };
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let tail = rest[digits..].trim_start_matches(is_space);
    if !tail.chars().all(|c| c == '\0') {
        return None;
    }
    let mut value: i64 = 0;
    for byte in rest[..digits].bytes() {
        value = value * 10 + i64::from(byte - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    if negative {
        return (value == 0).then_some(0);
    }
    u32::try_from(value).ok().filter(|v| *v <= i32::MAX as u32)
}

/// O release publicado, com o instalador e o arquivo .sha256 dele (quando existem).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: Version,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub installer_url: Option<String>,
    pub installer_name: Option<String>,
    pub installer_size: i64,
    pub sha256_url: Option<String>,
}

/// A resposta do GitHub não está no formato esperado (o C# solta uma exceção, que a verificação mostra como erro).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadRelease;

impl fmt::Display for BadRelease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("A resposta do GitHub sobre o último release veio num formato inesperado.")
    }
}

impl std::error::Error for BadRelease {}

fn boolean(value: &Json) -> Result<bool, BadRelease> {
    match value {
        Json::Bool(b) => Ok(*b),
        _ => Err(BadRelease),
    }
}

/// `JsonElement.GetString`: texto, nulo ou erro (inclusive com uma metade de emoji solta).
fn string(value: &Json) -> Result<Option<String>, BadRelease> {
    match value {
        Json::Null => Ok(None),
        Json::Text(Ok(text)) => Ok(Some(text.clone())),
        _ => Err(BadRelease),
    }
}

/// `JsonElement.GetInt64`: só um número inteiro que cabe em 64 bits ("1.0" e "1e3" não servem).
fn int64(value: &Json) -> Result<i64, BadRelease> {
    match value {
        Json::Number(text) if text.bytes().all(|b| b.is_ascii_digit() || b == b'-') => text.parse().map_err(|_| BadRelease),
        _ => Err(BadRelease),
    }
}

fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    ordinal_upper(text).ends_with(&ordinal_upper(suffix))
}

/// `ReleaseParser.Parse`: `Ok(None)` para rascunho, pré-lançamento ou tag sem versão; `Err` quando o JSON não tem o
/// formato esperado.
pub fn parse(json: &str) -> Result<Option<ReleaseInfo>, BadRelease> {
    let root = json_doc::parse_document(json).ok_or(BadRelease)?;
    if !matches!(root, Json::Object(_)) {
        return Err(BadRelease);
    }
    if let Some(draft) = root.get("draft")
        && boolean(draft)?
    {
        return Ok(None);
    }
    if let Some(pre) = root.get("prerelease")
        && boolean(pre)?
    {
        return Ok(None);
    }
    let tag = string(root.get("tag_name").ok_or(BadRelease)?)?;
    let Some(version) = Version::from_tag(tag.as_deref()) else {
        return Ok(None);
    };
    let tag = tag.unwrap_or_default();

    let (mut url, mut name, mut sha, mut size) = (None, None, None, 0);
    if let Some(assets) = root.get("assets") {
        let Json::Array(assets) = assets else {
            return Err(BadRelease);
        };
        for asset in assets {
            if !matches!(asset, Json::Object(_)) {
                return Err(BadRelease);
            }
            let asset_name = string(asset.get("name").ok_or(BadRelease)?)?.unwrap_or_default();
            let download = string(asset.get("browser_download_url").ok_or(BadRelease)?)?;
            if ends_with_ignore_case(&asset_name, INSTALLER_SUFFIX) {
                url = download;
                name = Some(asset_name);
                size = match asset.get("size") {
                    Some(value) => int64(value)?,
                    None => 0,
                };
            } else if ends_with_ignore_case(&asset_name, &format!("{INSTALLER_SUFFIX}.sha256")) {
                sha = download;
            }
        }
    }

    let release_name = match root.get("name") {
        Some(value) => string(value)?.unwrap_or_else(|| tag.clone()),
        None => tag.clone(),
    };
    let notes = match root.get("body") {
        Some(value) => string(value)?.unwrap_or_default(),
        None => String::new(),
    };
    Ok(Some(ReleaseInfo {
        version,
        tag,
        name: release_name,
        notes,
        installer_url: url,
        installer_name: name,
        installer_size: size,
        sha256_url: sha,
    }))
}

/// `ReleaseParser.IsNewer`: o release é mais novo que a versão em uso.
pub fn is_newer(release: &ReleaseInfo, current: Version) -> bool {
    release.version > current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        assert_eq!(Version::from_tag(Some("v1.8.5")), Some(Version::new(1, 8, 5)));
        assert_eq!(Version::from_tag(Some("2.0-beta")), Some(Version::new(2, 0, 0)));
        assert_eq!(Version::from_tag(Some("1.2.3.4")), Some(Version::new(1, 2, 3)));
        assert_eq!(Version::from_tag(Some("-1.2")), None);
        assert_eq!(Version::from_tag(Some("1")), None);
        assert_eq!(Version::from_tag(None), None);
        assert_eq!(Version::new(1, 8, 5).to_string(), "1.8.5");
    }
}
