//! Menções no chat ("@nome" e "@todos") e o "@" que a pessoa está digitando. Porta de `ChatMentions.cs`. As posições
//! contam unidades UTF-16, como no C# (a caixa de texto converte).

use std::cmp::Ordering;

use crate::{culture, text};

pub const EVERYONE: &str = "todos";

fn letter_or_digit(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(text::is_letter_or_digit)
}

fn white_space(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(text::is_white_space)
}

/// O texto menciona "@todos" ou "@nome" (sem diferença de maiúsculas, com palavra inteira)?
pub fn mentions(text: Option<&str>, name: Option<&str>) -> bool {
    let Some(text) = text.filter(|t| t.contains('@')) else { return false };
    let units: Vec<u16> = text.encode_utf16().collect();
    find(&units, EVERYONE) || (!text::is_null_or_white_space(name) && find(&units, text::trim(name.unwrap_or_default())))
}

fn find(text: &[u16], word: &str) -> bool {
    let word: Vec<u16> = word.encode_utf16().collect();
    let mut from = 0;
    while from < text.len() {
        let Some(at) = text[from..].iter().position(|&u| u == b'@' as u16).map(|i| i + from) else { return false };
        if at + 1 + word.len() > text.len() {
            return false;
        }
        let before = at == 0 || !letter_or_digit(text[at - 1]);
        let end = at + 1 + word.len();
        let after = end == text.len() || !letter_or_digit(text[end]);
        if before && after && culture::compare_ignore_case_utf16(&text[at + 1..end], &word) == Ordering::Equal {
            return true;
        }
        from = at + 1;
    }
    false
}

/// O "@" que está sendo digitado antes do cursor (até 32 letras): a posição dele e o que já foi digitado depois.
pub fn partial(text: &str, caret: usize) -> Option<(usize, String)> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if caret < 1 || caret > units.len() {
        return None;
    }
    let mut i = caret - 1;
    loop {
        if caret - i > 33 {
            return None;
        }
        let c = units[i];
        if c == b'@' as u16 {
            if i > 0 && letter_or_digit(units[i - 1]) {
                return None;
            }
            return Some((i, String::from_utf16_lossy(&units[i + 1..caret])));
        }
        if white_space(c) {
            return None;
        }
        if i == 0 {
            return None;
        }
        i -= 1;
    }
}
