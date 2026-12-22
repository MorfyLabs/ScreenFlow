//! Endereços https lidos como o `Uri` do .NET: o endereço de um link achado numa página (relativo à página ou não) e as
//! partes que as regras de download conferem. A leitura é a do KLIPY (`screenflow_room::klipy::parse_https`): um
//! endereço fora do comum é recusado mesmo que o .NET o aceite.

use screenflow_room::klipy;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// O `AbsoluteUri` do .NET.
    pub absolute: String,
    /// O servidor, em minúsculas.
    pub host: String,
    /// Tem usuário ("https://usuário@servidor/").
    pub has_user: bool,
    /// A porta, quando não é a 443.
    pub port: Option<u32>,
    /// O `AbsolutePath`.
    pub path: String,
}

impl Link {
    /// `Path.GetFileName(AbsolutePath)`.
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }

    /// O endereço é https, na porta padrão e sem usuário.
    pub fn is_plain_https(&self) -> bool {
        !self.has_user && self.port.is_none()
    }
}

/// Um endereço `https://` absoluto (com espaços em volta tirados, como o `Uri.TryCreate`).
pub fn parse(text: &str) -> Option<Link> {
    let url = klipy::parse_https(text)?;
    let rest = url.absolute.strip_prefix("https://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let has_user = authority.contains('@');
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let port = host_port.split_once(':').and_then(|(_, p)| p.parse().ok());
    let tail = &rest[authority_end..];
    let path = &tail[..tail.find(['?', '#']).unwrap_or(tail.len())];
    let path = if path.is_empty() { "/".to_string() } else { path.to_string() };
    Some(Link { absolute: url.absolute.clone(), host: url.host, has_user, port, path })
}

/// `Uri.TryCreate(página, link)`: o link resolvido a partir da página (que é https). `None` se não der um endereço https.
pub fn resolve(page: &str, link: &str) -> Option<Link> {
    let scheme = link.find(':').filter(|&colon| {
        let name = &link[..colon];
        !name.is_empty() && name.as_bytes()[0].is_ascii_alphabetic() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    if scheme.is_some() {
        return parse(link);
    }
    let base = parse(page)?;
    let origin_end = "https://".len() + base.absolute["https://".len()..].find(['/', '?', '#']).unwrap_or(base.absolute.len() - "https://".len());
    let origin = &base.absolute[..origin_end];
    let without_fragment = &base.absolute[..base.absolute.find('#').unwrap_or(base.absolute.len())];
    let combined = if let Some(rest) = link.strip_prefix("//") {
        format!("https://{rest}")
    } else if link.starts_with('/') {
        format!("{origin}{link}")
    } else if link.starts_with('?') {
        format!("{}{link}", &without_fragment[..without_fragment.find('?').unwrap_or(without_fragment.len())])
    } else if link.starts_with('#') {
        format!("{without_fragment}{link}")
    } else if link.is_empty() {
        without_fragment.to_string()
    } else {
        let directory = &base.path[..=base.path.rfind('/').unwrap_or(0)];
        format!("{origin}{directory}{link}")
    };
    parse(&combined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_like_dotnet() {
        let page = "https://www.radmin-vpn.com/a/b.html?x#y";
        assert_eq!(resolve(page, "c.exe").unwrap().absolute, "https://www.radmin-vpn.com/a/c.exe");
        assert_eq!(resolve(page, "/c.exe").unwrap().absolute, "https://www.radmin-vpn.com/c.exe");
        assert_eq!(resolve(page, "//download.radmin-vpn.com/c.exe").unwrap().absolute, "https://download.radmin-vpn.com/c.exe");
        assert_eq!(resolve(page, "../c.exe").unwrap().absolute, "https://www.radmin-vpn.com/c.exe");
        assert_eq!(resolve(page, "?z").unwrap().absolute, "https://www.radmin-vpn.com/a/b.html?z");
        assert_eq!(resolve(page, "http://x/c.exe"), None);
        let link = parse("https://u@Host.com:8443/p/q.exe?a#b").unwrap();
        assert!(link.has_user);
        assert_eq!((link.host.as_str(), link.port, link.path.as_str(), link.file_name()), ("host.com", Some(8443), "/p/q.exe", "q.exe"));
        assert!(parse("https://host.com:443/").unwrap().is_plain_https());
    }
}
