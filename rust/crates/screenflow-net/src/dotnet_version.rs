//! O `System.Version` do .NET: de 2 a 4 números separados por ponto, comparados parte a parte (a parte que falta vale
//! -1, então "1.10" vem antes de "1.10.0").

/// `Version.TryParse` para textos só de dígitos e pontos (como os que as páginas de download mostram).
pub fn parse(text: &str) -> Option<[i64; 4]> {
    let parts: Vec<&str> = text.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    let mut version = [-1i64; 4];
    for (slot, part) in version.iter_mut().zip(parts) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: i64 = part.parse().ok().filter(|v| *v <= i64::from(i32::MAX))?;
        *slot = value;
    }
    Some(version)
}
