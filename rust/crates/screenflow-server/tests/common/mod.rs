//! Ajudantes dos testes de compatibilidade com a versão em C#: hexa e as linhas dos vetores.
#![allow(dead_code)]

pub fn lines(vectors: &'static str, tag: &str) -> Vec<Vec<&'static str>> {
    let found: Vec<Vec<&str>> =
        vectors.lines().filter(|l| l.split('\t').next() == Some(tag)).map(|l| l.split('\t').skip(1).collect()).collect();
    assert!(!found.is_empty(), "sem linhas {tag}");
    found
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Texto em hexa ("-" é nulo).
pub fn s(value: Option<&str>) -> String {
    value.map_or("-".into(), |v| hex(v.as_bytes()))
}

pub fn text_of(field: &str) -> Option<String> {
    (field != "-").then(|| String::from_utf8(unhex(field)).unwrap())
}

pub fn b(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}
