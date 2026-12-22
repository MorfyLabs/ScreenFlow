//! Leitor de JSON como o `System.Text.Json` do .NET lê com as opções padrão: sem comentários nem vírgula sobrando, no
//! máximo 64 níveis, os números com o texto original e os textos com uma metade de emoji solta guardados como erro (o
//! .NET só reclama quando alguém lê o texto). Usado pelo KLIPY e pelos arquivos do servidor dedicado.

/// Um valor JSON como o `JsonDocument` do .NET guarda: os números com o texto original e os textos que podem ter uma
/// metade de emoji solta (que só dá erro quando alguém lê o texto).
#[derive(Clone, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    Text(Result<String, ()>),
    Array(Vec<Json>),
    /// Os campos na ordem; com nome repetido, vale o último (como o `TryGetProperty`).
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, name: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// O `JsonDocument.Parse` do .NET (com as opções padrão): sem comentários, sem vírgula sobrando, no máximo 64 níveis.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    max_depth: usize,
}

pub const MAX_DEPTH: usize = 64;

impl Reader<'_> {
    fn space(&mut self) {
        while self.at < self.b.len() && matches!(self.b[self.at], b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.b.get(self.at) == Some(&c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn literal(&mut self, word: &[u8]) -> Option<()> {
        self.b[self.at..].starts_with(word).then(|| self.at += word.len())
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        self.space();
        match *self.b.get(self.at)? {
            b'{' => {
                if depth >= self.max_depth {
                    return None;
                }
                self.at += 1;
                let mut fields = Vec::new();
                self.space();
                if self.eat(b'}') {
                    return Some(Json::Object(fields));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    if !self.eat(b':') {
                        return None;
                    }
                    let value = self.value(depth + 1)?;
                    fields.push((key.unwrap_or_else(|_| "\u{FFFD}".into()), value));
                    self.space();
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b'}').then_some(Json::Object(fields));
                }
            }
            b'[' => {
                if depth >= self.max_depth {
                    return None;
                }
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.eat(b']') {
                    return Some(Json::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b']').then_some(Json::Array(items));
                }
            }
            b'"' => self.string().map(Json::Text),
            b't' => self.literal(b"true").map(|_| Json::Bool(true)),
            b'f' => self.literal(b"false").map(|_| Json::Bool(false)),
            b'n' => self.literal(b"null").map(|_| Json::Null),
            _ => self.number().map(Json::Number),
        }
    }

    fn number(&mut self) -> Option<String> {
        let start = self.at;
        self.eat(b'-');
        let digits = |r: &mut Self| {
            let s = r.at;
            while r.at < r.b.len() && r.b[r.at].is_ascii_digit() {
                r.at += 1;
            }
            r.at - s
        };
        match self.b.get(self.at) {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return None,
        }
        if self.eat(b'.') && digits(self) == 0 {
            return None;
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if digits(self) == 0 {
                return None;
            }
        }
        // Um número colado em outra coisa ("01", "1x") não vale.
        if self.b.get(self.at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'-' || *c == b'+') {
            return None;
        }
        Some(String::from_utf8_lossy(&self.b[start..self.at]).into_owned())
    }

    /// Um texto entre aspas. `Err(())`: tem uma metade de emoji solta (`\ud800`).
    fn string(&mut self) -> Option<Result<String, ()>> {
        if !self.eat(b'"') {
            return None;
        }
        let mut units: Vec<u16> = Vec::new();
        loop {
            let c = *self.b.get(self.at)?;
            match c {
                b'"' => {
                    self.at += 1;
                    return Some(String::from_utf16(&units).map_err(|_| ()));
                }
                b'\\' => {
                    let e = *self.b.get(self.at + 1)?;
                    self.at += 2;
                    let unit = match e {
                        b'"' => b'"' as u16,
                        b'\\' => b'\\' as u16,
                        b'/' => b'/' as u16,
                        b'b' => 8,
                        b'f' => 12,
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'u' => {
                            let hex = self.b.get(self.at..self.at + 4)?;
                            if !hex.iter().all(u8::is_ascii_hexdigit) {
                                return None;
                            }
                            self.at += 4;
                            u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
                        }
                        _ => return None,
                    };
                    units.push(unit);
                }
                0..=0x1F => return None,
                _ => {
                    // Um caractere inteiro do UTF-8 (o texto de entrada já é UTF-8 válido).
                    let rest = std::str::from_utf8(&self.b[self.at..]).ok().or_else(|| {
                        let len = utf8_len(c);
                        std::str::from_utf8(&self.b[self.at..self.at + len]).ok()
                    })?;
                    let ch = rest.chars().next()?;
                    let mut buffer = [0u16; 2];
                    units.extend_from_slice(ch.encode_utf16(&mut buffer));
                    self.at += ch.len_utf8();
                }
            }
        }
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

pub fn parse_document(json: &str) -> Option<Json> {
    parse_document_with_depth(json, MAX_DEPTH)
}

/// Com outro limite de níveis (o `JsonDocumentOptions.MaxDepth`).
pub fn parse_document_with_depth(json: &str, max_depth: usize) -> Option<Json> {
    let mut reader = Reader { b: json.as_bytes(), at: 0, max_depth };
    let value = reader.value(0)?;
    reader.space();
    (reader.at == reader.b.len()).then_some(value)
}

