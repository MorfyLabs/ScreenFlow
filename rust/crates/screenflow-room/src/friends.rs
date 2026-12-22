//! Nomes de amigos que se parecem demais ("J0ão" e "joao"): para avisar quando alguém pode estar se passando por outro.
//! Porta de `FriendNames.cs`.

use unicode_general_category::{get_general_category, GeneralCategory};
use unicode_normalization::UnicodeNormalization;

use crate::text;

/// O nome reduzido ao que se vê: sem acentos, minúsculas, letras parecidas trocadas ("0" por "o", "а" cirílico por "a").
pub fn fold(name: Option<&str>) -> String {
    if text::is_null_or_white_space(name) {
        return String::new();
    }
    let mut kept = String::new();
    for c in name.unwrap_or_default().nfkd() {
        // O C# olha unidade por unidade UTF-16: as metades de um emoji não são marca, espaço nem letra e ficam como estão.
        if text::is_supplementary(c) {
            kept.push(c);
            continue;
        }
        if matches!(
            get_general_category(c),
            GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::Format
                | GeneralCategory::Control
        ) {
            continue;
        }
        if text::is_white_space(c) || matches!(c, '_' | '-' | '.') {
            if !kept.is_empty() && !kept.ends_with(' ') {
                kept.push(' ');
            }
            continue;
        }
        let lower = text::lower_invariant(c.encode_utf8(&mut [0; 4])).chars().next().unwrap_or(c);
        kept.push(match lower {
            '0' => 'o',
            '1' | 'i' | '|' => 'l',
            '3' => 'e',
            '4' | '@' => 'a',
            '5' | '$' => 's',
            'а' | 'α' => 'a',
            'е' | 'ε' => 'e',
            'о' | 'ο' => 'o',
            'р' | 'ρ' => 'p',
            'с' => 'c',
            'у' | 'γ' => 'y',
            'х' | 'χ' => 'x',
            'к' | 'κ' => 'k',
            'і' | 'ι' => 'l',
            'ѕ' => 's',
            'ј' => 'j',
            'ν' => 'v',
            'т' | 'τ' => 't',
            'н' | 'η' => 'n',
            other => other,
        });
    }
    text::trim(&kept).to_string()
}

pub fn look_alike(first: Option<&str>, second: Option<&str>) -> bool {
    let a = fold(first);
    !a.is_empty() && a == fold(second)
}
