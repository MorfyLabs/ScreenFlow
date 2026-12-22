//! O texto como o .NET o trata. O C# percorre o texto em unidades UTF-16 (`char`): um emoji fora do plano básico são
//! duas unidades "surrogate", que nunca são controle nem "formato". Estas funções repetem isso em Rust para dar os
//! mesmos nomes, mensagens e cortes que a versão em C#.

use unicode_general_category::{get_general_category, GeneralCategory};

/// Fora do plano básico (no C#, um par de surrogates).
pub fn is_supplementary(c: char) -> bool {
    c as u32 > 0xFFFF
}

/// `char.IsControl` (categoria Cc).
pub fn is_control(c: char) -> bool {
    !is_supplementary(c) && c.is_control()
}

/// `char.IsWhiteSpace`.
pub fn is_white_space(c: char) -> bool {
    !is_supplementary(c) && c.is_whitespace()
}

/// `char.GetUnicodeCategory(c) == Format` (só no plano básico: as metades de um par são "Surrogate" no C#).
pub fn is_format(c: char) -> bool {
    !is_supplementary(c) && get_general_category(c) == GeneralCategory::Format
}

/// `char.IsLetterOrDigit` (letras e dígitos decimais, só no plano básico).
pub fn is_letter_or_digit(c: char) -> bool {
    !is_supplementary(c)
        && matches!(
            get_general_category(c),
            GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
                | GeneralCategory::DecimalNumber
        )
}

pub fn is_other_symbol(c: char) -> bool {
    !is_supplementary(c) && get_general_category(c) == GeneralCategory::OtherSymbol
}

pub fn is_non_spacing_mark(c: char) -> bool {
    !is_supplementary(c) && get_general_category(c) == GeneralCategory::NonspacingMark
}

/// Tamanho em unidades UTF-16 (o `Length` do C#).
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Corta em `max` unidades UTF-16 sem partir um emoji (o `Truncate` do C#).
pub fn truncate(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..i];
        }
    }
    text
}

/// Tira letras do fim até caber em `max_bytes` de UTF-8.
pub fn trim_to_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = 0;
    for (i, c) in text.char_indices() {
        if i + c.len_utf8() > max_bytes {
            break;
        }
        end = i + c.len_utf8();
    }
    &text[..end]
}

/// Espaços em volta tirados como o `Trim()` do .NET.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_white_space)
}

pub fn is_null_or_white_space(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.chars().all(is_white_space))
}

/// Junta espaços repetidos e tira os das pontas (`string.Join(' ', s.Split(' ', RemoveEmptyEntries))`).
pub fn collapse_spaces(text: &str) -> String {
    text.split(' ').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

/// UTF-8 como o `Encoding.UTF8.GetString` (bytes inválidos viram U+FFFD).
pub fn decode_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Nome de quem aparece na sala: sem caracteres de controle nem invisíveis, sem espaços sobrando, até 40 letras.
pub fn clean_name(name: Option<&str>) -> String {
    const MAX_NAME_LENGTH: usize = 40;
    let Some(name) = name.filter(|n| !is_null_or_white_space(Some(n))) else { return String::new() };
    let mut builder = String::with_capacity(name.len());
    for c in name.chars() {
        if is_white_space(c) {
            builder.push(' ');
        } else if !is_control(c) && !is_format(c) {
            builder.push(c);
        }
    }
    truncate(&collapse_spaces(&builder), MAX_NAME_LENGTH).to_string()
}

const BIDI: [char; 6] = ['\u{202E}', '\u{202D}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'];

/// Texto do chat: mantém quebras de linha (no máximo 2 seguidas) e tira o resto dos controles.
pub fn clean_text(text: Option<&str>, max_length: usize) -> String {
    let Some(text) = text.filter(|t| !is_null_or_white_space(Some(t))) else { return String::new() };
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut builder = String::with_capacity(normalized.len());
    let mut newlines = 0;
    for c in normalized.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                builder.push('\n');
            }
            continue;
        }
        if c == '\t' {
            builder.push(' ');
            newlines = 0;
            continue;
        }
        if is_control(c) || BIDI.contains(&c) {
            continue;
        }
        newlines = 0;
        builder.push(c);
    }
    trim(truncate(trim(&builder), max_length)).to_string()
}

/// Texto curto sem quebras de linha, controles nem invisíveis (o `CleanCustom` do status e o `CleanName` das
/// figurinhas); `keep` diz quais caracteres de formato ficam (o juntador de emojis U+200D, por exemplo).
pub fn clean_short(text: Option<&str>, max_length: usize, keep: &[char]) -> String {
    let Some(text) = text.filter(|t| !is_null_or_white_space(Some(t))) else { return String::new() };
    let mut builder = String::with_capacity(text.len());
    for c in trim(text).chars() {
        if is_white_space(c) {
            builder.push(' ');
        } else if !is_control(c) && (keep.contains(&c) || !is_format(c)) {
            builder.push(c);
        }
    }
    let mut clean = trim(&builder).to_string();
    while clean.contains("  ") {
        clean = clean.replace("  ", " ");
    }
    if utf16_len(&clean) <= max_length {
        return clean;
    }
    truncate(&clean, max_length).trim_end_matches(is_white_space).to_string()
}

/// Uma letra em minúscula como o .NET faz letra a letra (sem expandir: o "İ" fica "İ" no invariante e vira "i" no
/// português, em vez do "i̇" de duas letras do Rust).
fn lower_char(c: char, culture: bool) -> char {
    if c == '\u{130}' {
        return if culture { 'i' } else { c };
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// `ToLowerInvariant()`.
pub fn lower_invariant(text: &str) -> String {
    text.chars().map(|c| lower_char(c, false)).collect()
}

/// `ToLower(pt-BR)`.
pub fn lower_brazil(text: &str) -> String {
    text.chars().map(|c| lower_char(c, true)).collect()
}

/// `ToUpperInvariant()` letra a letra (o "ß" fica "ß").
pub fn upper_invariant(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

/// Hexa em minúsculas (`Convert.ToHexString(...).ToLowerInvariant()`).
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lê hexa (maiúsculas ou minúsculas), como o `Convert.FromHexString`.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Hexa só com minúsculas e do tamanho certo.
pub fn is_hex(text: Option<&str>, bytes: usize) -> bool {
    text.is_some_and(|t| t.len() == bytes * 2 && t.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Os primeiros `max` caracteres UTF-16 como o `texto[..max]` do .NET. Se o corte parte um emoji, a metade que sobra vira
/// U+FFFD (é o que o .NET grava em UTF-8 no lugar dela).
pub fn cut_utf16(text: &str, max: usize) -> String {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        let next = units + c.len_utf16();
        if next > max {
            let mut out = text[..i].to_string();
            if units < max {
                out.push('\u{FFFD}');
            }
            return out;
        }
        units = next;
    }
    text.to_string()
}

/// `TrimEnd()` do .NET.
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_white_space)
}

/// `ReplaceLineEndings(replacement)` do .NET: CR LF, CR, LF, FF, NEL, LS e PS.
pub fn replace_line_endings(text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(replacement);
            }
            '\n' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}' => out.push_str(replacement),
            _ => out.push(c),
        }
    }
    out
}

/// `Encoding.ASCII.GetBytes`: o que não é ASCII vira "?" (um por unidade UTF-16).
pub fn ascii_bytes(value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for c in value.chars() {
        if c.is_ascii() {
            out.push(c as u8);
        } else {
            out.extend(std::iter::repeat_n(b'?', c.len_utf16()));
        }
    }
    out
}

/// Um Guid escrito como o formato "N" do .NET aceita (32 letras hexadecimais, maiúsculas ou minúsculas).
pub fn parse_guid_n(text: &str) -> Option<uuid::Uuid> {
    (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| uuid::Uuid::parse_str(text).ok()).flatten()
}

/// `int.TryParse` (estilo `Integer`): espaços em volta, sinal na frente, só dígitos ASCII, e zeros nulos (`\0`) no fim.
pub fn parse_int(value: &str) -> Option<i32> {
    let white = |c: char| matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ');
    let rest = value.trim_start_matches(white);
    let (negative, rest) = match rest.as_bytes().first() {
        Some(b'-') => (true, &rest[1..]),
        Some(b'+') => (false, &rest[1..]),
        _ => (false, rest),
    };
    let digits_end = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_end == 0 {
        return None;
    }
    let tail = rest[digits_end..].trim_start_matches(white);
    if !tail.chars().all(|c| c == '\0') {
        return None;
    }
    let mut number: i64 = 0;
    for d in rest[..digits_end].bytes() {
        number = number * 10 + (d - b'0') as i64;
        if number > i32::MAX as i64 + 1 {
            return None;
        }
    }
    let number = if negative { -number } else { number };
    i32::try_from(number).ok()
}
