//! Comparação de textos como o .NET faz com `CurrentCultureIgnoreCase` em pt-BR (ICU): ignora maiúsculas, diferencia
//! acentos, trata "e" + acento combinado igual a "é" e ignora caracteres invisíveis.

use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::CollatorBorrowed;
use icu_locale_core::locale;

fn collator() -> &'static CollatorBorrowed<'static> {
    static COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    COLLATOR.get_or_init(|| {
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Secondary);
        CollatorBorrowed::try_new(locale!("pt-BR").into(), options).expect("dados do ICU embutidos")
    })
}

fn collator_with_case() -> &'static CollatorBorrowed<'static> {
    static COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    COLLATOR.get_or_init(|| {
        let mut options = CollatorOptions::default();
        options.strength = Some(Strength::Tertiary);
        CollatorBorrowed::try_new(locale!("pt-BR").into(), options).expect("dados do ICU embutidos")
    })
}

/// Como o `CurrentCulture` do .NET em pt-BR (o `OrderBy` de textos): as letras primeiro, maiúscula e minúscula só
/// desempatam ("a" antes de "A", e os dois antes de "b").
pub fn compare(a: &str, b: &str) -> Ordering {
    collator_with_case().compare(a, b)
}

pub fn compare_ignore_case(a: &str, b: &str) -> Ordering {
    collator().compare(a, b)
}

pub fn compare_ignore_case_utf16(a: &[u16], b: &[u16]) -> Ordering {
    collator().compare_utf16(a, b)
}
