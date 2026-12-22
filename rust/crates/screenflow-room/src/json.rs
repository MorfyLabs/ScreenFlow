//! Texto JSON escrito como o `System.Text.Json` do .NET escreve por padrão (o `JavaScriptEncoder.Default`): tudo que não
//! é ASCII e os caracteres sensíveis de HTML viram `\uXXXX`.

use crate::archive::NEW_LINE;

/// Uma string JSON com as aspas, escapada como o .NET escapa.
pub fn string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    let mut units = [0u16; 2];
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' if !matches!(c, '"' | '<' | '>' | '&' | '\'' | '+' | '`') => out.push(c),
            _ => {
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// Escreve JSON indentado como o `System.Text.Json` com `WriteIndented` (dois espaços, `[]` para lista vazia).
pub struct IndentedWriter {
    out: String,
    depth: usize,
    first: Vec<bool>,
}

impl IndentedWriter {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self { out: String::new(), depth: 0, first: Vec::new() }
    }

    pub fn line(&mut self) {
        self.out.push_str(NEW_LINE);
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    /// Antes de um valor dentro de um objeto ou lista: a vírgula e a quebra de linha.
    pub fn item(&mut self) {
        if let Some(first) = self.first.last_mut() {
            if !*first {
                self.out.push(',');
            }
            *first = false;
            self.line();
        }
    }

    pub fn key(&mut self, key: &str) {
        self.item();
        self.out.push_str(&string(key));
        self.out.push_str(": ");
    }

    pub fn open(&mut self, bracket: char) {
        self.out.push(bracket);
        self.depth += 1;
        self.first.push(true);
    }

    pub fn close(&mut self, bracket: char) {
        self.depth -= 1;
        let empty = self.first.pop().unwrap_or(true);
        if !empty {
            self.line();
        }
        self.out.push(bracket);
    }

    pub fn raw(&mut self, key: &str, value: &str) {
        self.key(key);
        self.out.push_str(value);
    }

    pub fn text(&mut self, key: &str, value: Option<&str>) {
        let value = value.map_or("null".to_string(), string);
        self.raw(key, &value);
    }

    /// Um valor já em JSON dentro de uma lista (ou depois de [`Self::key`]): `null`, um número, um texto escapado.
    pub fn value(&mut self, raw: &str) {
        if !self.out.ends_with(": ") {
            self.item();
        }
        self.out.push_str(raw);
    }

    pub fn bool(&mut self, key: &str, value: bool) {
        self.raw(key, if value { "true" } else { "false" });
    }

    pub fn strings(&mut self, key: &str, values: &[String]) {
        self.key(key);
        self.open('[');
        for value in values {
            self.item();
            self.out.push_str(&string(value));
        }
        self.close(']');
    }
}

impl IndentedWriter {
    /// O texto escrito.
    pub fn finish(self) -> String {
        self.out
    }
}
