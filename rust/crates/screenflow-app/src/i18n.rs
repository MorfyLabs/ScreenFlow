//! (2.1.1) Português (o texto do código) ou inglês. O português é a chave: quem desenha texto chama [`tr`], que procura
//! a frase em `assets/en.txt`. Frases montadas com `format!` casam pelo molde (`Liberado: {}.`). O que não está na lista
//! aparece em português.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// Um molde: os pedaços fixos da frase em português (um a mais que as lacunas) e a tradução, com `{}` na mesma ordem
/// ou `{1}`, `{2}`… quando a ordem muda.
struct Pattern {
    parts: Vec<&'static str>,
    english: &'static str,
}

struct Table {
    exact: HashMap<String, &'static str>,
    patterns: Vec<Pattern>,
}

const SOURCE: &str = include_str!("../assets/en.txt");

/// Os pedaços fixos de um texto de `format!`: cada `{…}` é uma lacuna.
fn split(key: &'static str) -> Vec<&'static str> {
    let mut parts = Vec::new();
    let mut rest = key;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        parts.push(&rest[..open]);
        rest = &rest[open + close + 1..];
    }
    parts.push(rest);
    parts
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let unescape = |text: &str| text.replace("\\n", "\n").replace("\\\"", "\"");
    let mut exact = HashMap::new();
    let mut patterns = Vec::new();
    for line in SOURCE.lines() {
        let Some((pt, en)) = line.split_once('\t') else { continue };
        let pt: &'static str = Box::leak(unescape(pt).into_boxed_str());
        let en: &'static str = Box::leak(unescape(en).into_boxed_str());
        let parts = split(pt);
        if parts.len() == 1 {
            exact.insert(pt.to_owned(), en);
        } else if parts.iter().map(|p| p.trim().len()).sum::<usize>() >= 3 {
            // Um molde quase vazio casaria com qualquer coisa.
            patterns.push(Pattern { parts, english: en });
        }
    }
    // O molde com mais texto fixo ganha.
    patterns.sort_by_key(|p| std::cmp::Reverse(p.parts.iter().map(|part| part.len()).sum::<usize>()));
    Table { exact, patterns }
});

fn captures<'a>(parts: &[&str], text: &'a str) -> Option<Vec<&'a str>> {
    let (first, last) = (parts.first()?, parts.last()?);
    let mut rest = text.strip_prefix(first)?.strip_suffix(last)?;
    let mut found = Vec::with_capacity(parts.len() - 1);
    for part in &parts[1..parts.len() - 1] {
        let at = if part.is_empty() { 0 } else { rest.find(part)? };
        found.push(&rest[..at]);
        rest = &rest[at + part.len()..];
    }
    found.push(rest);
    Some(found)
}

fn fill(english: &str, values: &[String]) -> String {
    let mut out = String::new();
    let mut rest = english;
    let mut next = 0;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        out.push_str(&rest[..open]);
        let inside = &rest[open + 1..open + close];
        let index = inside.parse::<usize>().ok().map_or_else(
            || {
                next += 1;
                next - 1
            },
            |n| n.saturating_sub(1),
        );
        out.push_str(values.get(index).map_or("", String::as_str));
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

fn translate(text: &str, depth: u8) -> Option<String> {
    let table = &*TABLE;
    if let Some(found) = table.exact.get(text) {
        return Some((*found).to_owned());
    }
    if depth > 2 {
        return None;
    }
    table.patterns.iter().find_map(|pattern| {
        let values = captures(&pattern.parts, text)?;
        // O que entrou na lacuna também pode ter tradução ("mouse e teclado").
        let values: Vec<String> = values.iter().map(|v| translate(v, depth + 1).unwrap_or_else(|| (*v).to_owned())).collect();
        Some(fill(pattern.english, &values))
    })
}

/// Textos escritos por pessoas, que `tr` devolve como estão.
static KEPT: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Mutex::default);

pub fn keep(text: &str) {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() > 2000 {
        kept.clear();
    }
    kept.insert(text.to_owned());
}

/// O texto na língua escolhida.
pub fn tr(text: &str) -> Cow<'_, str> {
    if !english() || text.is_empty() || KEPT.lock().unwrap_or_else(PoisonError::into_inner).contains(text) {
        return Cow::Borrowed(text);
    }
    // Procurar nos moldes a cada quadro seria caro: o resultado fica guardado.
    static DONE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);
    let mut done = DONE.lock().unwrap_or_else(PoisonError::into_inner);
    if done.len() > 4000 {
        done.clear();
    }
    let found = done.entry(text.to_owned()).or_insert_with(|| translate(text, 0)).clone();
    found.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Os jeitos do egui de escrever, já na língua escolhida.
pub trait PainterTr {
    fn label(&self, pos: egui::Pos2, anchor: egui::Align2, text: impl ToString, font: egui::FontId, color: egui::Color32) -> egui::Rect;
}

impl PainterTr for egui::Painter {
    fn label(&self, pos: egui::Pos2, anchor: egui::Align2, text: impl ToString, font: egui::FontId, color: egui::Color32) -> egui::Rect {
        let text = text.to_string();
        self.text(pos, anchor, tr(&text), font, color)
    }
}

pub trait ResponseTr {
    fn hint(self, text: impl ToString) -> Self;
}

impl ResponseTr for egui::Response {
    fn hint(self, text: impl ToString) -> Self {
        let text = text.to_string();
        self.on_hover_text(tr(&text).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_and_reordered_gaps() {
        assert_eq!(captures(&["Liberado: ", ", por ", " min."], "Liberado: mouse, por 5 min."), Some(vec!["mouse", "5"]));
        assert_eq!(captures(&["Oi ", ""], "Tchau"), None);
        assert_eq!(fill("{2} for {1}", &["5 min".into(), "mouse".into()]), "mouse for 5 min");
        assert_eq!(fill("Allowed: {}{}.", &["a".into(), "b".into()]), "Allowed: ab.");
    }

    #[test]
    fn every_line_keeps_the_gaps() {
        for (number, line) in SOURCE.lines().enumerate() {
            let Some((pt, en)) = line.split_once('\t') else { panic!("linha {} sem tradução: {line}", number + 1) };
            let gaps = |text: &str| text.matches('{').count();
            assert_eq!(gaps(pt), gaps(en), "lacunas diferentes na linha {}: {line}", number + 1);
        }
    }
}
