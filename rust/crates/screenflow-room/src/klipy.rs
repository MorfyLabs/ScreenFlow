//! (1.7.2) A biblioteca pública de GIFs e figurinhas do KLIPY, como a versão em C# (`Chat/KlipyApi.cs`): a URL da
//! busca, a leitura das respostas (o `JsonDocument` do .NET) e os endereços aceitos; e o catálogo de emojis do chat.
//! Quem baixa é o app (a parte de rede entra com a interface).

use crate::json_doc::{parse_document, Json};
use crate::text;

/// O que buscar no KLIPY.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KlipyKind {
    Gifs,
    Stickers,
}

/// Um GIF ou figurinha do KLIPY: a miniatura para a grade e o arquivo que vai para o chat (endereços já normalizados
/// como o `Uri.AbsoluteUri` do .NET).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KlipyItem {
    pub slug: String,
    pub title: String,
    pub preview: String,
    pub file: String,
    pub width: i32,
    pub height: i32,
    pub size: i64,
}

/// Uma página de resultados e se há mais.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KlipyPage {
    pub items: Vec<KlipyItem>,
    pub has_next: bool,
}

/// Por que a resposta não serviu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KlipyError {
    /// Não é JSON (o `JsonException` do C#: "O KLIPY mandou uma resposta que o app não entendeu.").
    Json,
    /// O KLIPY recusou (`result: false`), com a frase para mostrar.
    Refused(String),
}

pub const BASE_URL: &str = "https://api.klipy.com/api/v1/";

/// O texto da caixa de busca (obrigatório pelas regras de uso do KLIPY).
pub const SEARCH_PLACEHOLDER: &str = "Search KLIPY";

/// Onde pegar a chave grátis.
pub const KEY_PAGE: &str = "https://klipy.com/developers";

/// (1.8.3) A chave do ScreenFlow para todo mundo: quem não colou a própria usa esta. Ela vai dentro do programa (e deste
/// repositório público), a pedido do dono do projeto: é uma chave grátis só de busca de GIFs; se for abusada, é só gerar
/// outra no painel do KLIPY e trocar aqui (e na versão em C#).
pub const BUILT_IN_KEY: &str = "qrkJ4CreOIG5twQiDAZN25QARDTgtO0BoGeoLtQoTOmb4xtSQMnnvPJDbYmvx4kM";

/// O maior arquivo que vai para o chat.
pub const MAX_FILE_BYTES: i64 = 8 * 1024 * 1024;

pub const PAGE_SIZE: i32 = 24;

/// A chave tem cara de chave (letras, números, - e _): nada que mude o caminho da URL.
pub fn is_valid_key(key: Option<&str>) -> bool {
    key.is_some_and(|k| (8..=128).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'))
}

/// `Uri.EscapeDataString`: só letras, números e `-._~` ficam; o resto vira `%XX` do UTF-8.
pub fn escape_data_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A busca (ou os em alta, sem `query`). `customer_id` é o id aleatório deste app; `locale`, o país (duas letras).
/// `None` para uma chave inválida (o C# lança `ArgumentException`).
pub fn search_url(key: &str, kind: KlipyKind, query: Option<&str>, page: i32, customer_id: &str, locale: Option<&str>, per_page: i32) -> Option<String> {
    if !is_valid_key(Some(key)) {
        return None;
    }
    let path = if kind == KlipyKind::Stickers { "stickers" } else { "gifs" };
    let query = query.filter(|q| !text::is_null_or_white_space(Some(q)));
    let mut parameters = Vec::with_capacity(7);
    if let Some(q) = query {
        parameters.push(format!("q={}", escape_data_string(&cut_utf16(text::trim(q), 100))));
    }
    parameters.push(format!("page={}", page.max(1)));
    parameters.push(format!("per_page={}", per_page.clamp(8, 50)));
    parameters.push(format!("customer_id={}", escape_data_string(customer_id)));
    parameters.push("content_filter=medium".into());
    // Só os formatos que o app mostra e manda sem conversor.
    parameters.push(if kind == KlipyKind::Stickers { "format_filter=gif,png" } else { "format_filter=gif,jpg" }.into());
    if let Some(l) = locale.filter(|l| l.len() == 2 && l.bytes().all(|b| b.is_ascii_alphabetic())) {
        parameters.push(format!("locale={}", l.to_ascii_lowercase()));
    }
    Some(format!("{BASE_URL}{key}/{path}/{}?{}", if query.is_some() { "search" } else { "trending" }, parameters.join("&")))
}

/// Os primeiros `max` caracteres UTF-16 (o `[..max]` do C#). Se o corte parte um emoji, a metade que sobra vira U+FFFD,
/// que é o que o `EscapeDataString` do .NET faz com ela.
fn cut_utf16(value: &str, max: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in value.chars() {
        let n = c.len_utf16();
        if units + n > max {
            if units < max {
                out.push('\u{FFFD}');
            }
            break;
        }
        units += n;
        out.push(c);
    }
    out
}

// ── Endereços ──

/// Um endereço https lido como o `Uri` do .NET o normaliza (`AbsoluteUri`) e o host dele.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpsUrl {
    pub absolute: String,
    pub host: String,
}

/// Lê um endereço `https://` como o `Uri.TryCreate(..., Absolute)` do .NET e devolve o `AbsoluteUri`. Só o que o app usa:
/// um endereço fora do comum (host com letras fora do ASCII, `@` repetido, caracteres estranhos no usuário) é recusado,
/// mesmo que o .NET o aceite. Outros esquemas também ficam de fora.
pub fn parse_https(value: &str) -> Option<HttpsUrl> {
    let value = text::trim(value);
    let colon = value.find(':')?;
    if !value[..colon].eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &value[colon + 1..];
    let b = rest.as_bytes();
    if b.len() < 2 || !matches!(b[0], b'/' | b'\\') || !matches!(b[1], b'/' | b'\\') {
        return None;
    }
    let rest = &rest[2..];
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    if rest[end..].starts_with('\\') {
        return None;
    }
    let authority = &rest[..end];
    let tail = &rest[end..];
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
        None => (None, authority),
    };
    if let Some(user) = userinfo
        && !user.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:".contains(&c))
    {
        return None;
    }
    let (host, port) = match hostport.find(':') {
        Some(at) => (&hostport[..at], Some(&hostport[at + 1..])),
        None => (hostport, None),
    };
    if host.is_empty() || !host.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')) {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let last = labels.len() - 1;
    if labels.iter().enumerate().any(|(i, l)| l.is_empty() && i != last) || (labels.len() == 1 && host.ends_with('.')) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let port = match port {
        None | Some("") => None,
        Some(p) => {
            if !p.bytes().all(|c| c.is_ascii_digit()) || p.len() > 10 {
                return None;
            }
            let n: u32 = p.parse().ok()?;
            if n > 65535 {
                return None;
            }
            (n != 443).then_some(n)
        }
    };
    // O resto: caminho, busca e fragmento. No caminho a barra invertida vale "/"; na busca e no fragmento ela é escapada.
    let (before_fragment, fragment) = match tail.find('#') {
        Some(at) => (&tail[..at], Some(&tail[at + 1..])),
        None => (tail, None),
    };
    let (path, query) = match before_fragment.find('?') {
        Some(at) => (&before_fragment[..at], Some(&before_fragment[at + 1..])),
        None => (before_fragment, None),
    };
    let path = path.replace('\\', "/");
    let path = remove_dot_segments(&normalize_part(&path));
    let path = if path.is_empty() { "/".to_owned() } else { path };
    let mut absolute = String::from("https://");
    if let Some(user) = userinfo {
        absolute.push_str(user);
        absolute.push('@');
    }
    absolute.push_str(&host);
    if let Some(p) = port {
        absolute.push_str(&format!(":{p}"));
    }
    absolute.push_str(&path);
    if let Some(q) = query {
        absolute.push('?');
        absolute.push_str(&normalize_part(q));
    }
    if let Some(f) = fragment {
        absolute.push('#');
        absolute.push_str(&normalize_part(f));
    }
    Some(HttpsUrl { absolute, host })
}

/// Escapa o que o .NET escapa e abre os `%XX` das letras que não precisam de escape.
fn normalize_part(part: &str) -> String {
    let b = part.as_bytes();
    let mut out = String::with_capacity(part.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' {
            if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
                let value = u8::from_str_radix(&part[i + 1..i + 3], 16).unwrap_or(0);
                if value.is_ascii_alphanumeric() || matches!(value, b'-' | b'.' | b'_' | b'~') {
                    out.push(value as char);
                } else {
                    out.push_str(&part[i..i + 3]);
                }
                i += 3;
            } else {
                out.push_str("%25");
                i += 1;
            }
            continue;
        }
        let plain = c.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?[]#".contains(&c);
        if plain {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
        i += 1;
    }
    out
}

/// Tira os segmentos "." e ".." do caminho (RFC 3986).
fn remove_dot_segments(path: &str) -> String {
    let mut output: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let count = segments.len();
    for (i, segment) in segments.iter().enumerate().skip(1) {
        let last = i == count - 1;
        match *segment {
            "." => {
                if last {
                    output.push("");
                }
            }
            ".." => {
                output.pop();
                if last {
                    output.push("");
                }
            }
            s => output.push(s),
        }
    }
    if output.is_empty() {
        return if path.is_empty() { String::new() } else { "/".to_owned() };
    }
    format!("/{}", output.join("/"))
}

/// A URL é https e de um endereço do KLIPY (nada de baixar de outro lugar por causa de uma resposta estranha).
pub fn is_klipy_url(url: &HttpsUrl) -> bool {
    url.host == "klipy.com" || url.host.ends_with(".klipy.com")
}

// ── Respostas ──

/// A mensagem do .NET ao ler um texto com uma metade de emoji solta (o C# a mostra como está).
const BROKEN_TEXT: &str = "Cannot read incomplete UTF-16 JSON text as string with missing low surrogate.";

/// O `Text` do C#: texto, ou um número como foi escrito. `Err`: o texto tem uma metade de emoji solta.
fn text_of(element: &Json, name: &str) -> Result<Option<String>, KlipyError> {
    match element.get(name) {
        Some(Json::Text(Ok(s))) => Ok(Some(s.clone())),
        Some(Json::Text(Err(()))) => Err(KlipyError::Refused(BROKEN_TEXT.into())),
        Some(Json::Number(n)) => Ok(Some(n.clone())),
        _ => Ok(None),
    }
}

/// O `Number` do C#: um inteiro de 64 bits escrito sem fração nem expoente, nunca negativo; o resto vale 0.
fn number_of(element: &Json, name: &str) -> i64 {
    match element.get(name) {
        Some(Json::Number(n)) => n.parse::<i64>().map_or(0, |v| v.max(0)),
        _ => 0,
    }
}

/// Lê a resposta: `{ result, data: { data: [ { slug, title, type, file: { hd|md|sm|xs: { gif|png|jpg: { url, width,
/// height, size } } } } ], has_next } }`. Anúncios e itens sem arquivo utilizável ficam de fora, e só valem URLs https do
/// próprio KLIPY.
pub fn parse(json: &str) -> Result<KlipyPage, KlipyError> {
    let root = parse_document(json).ok_or(KlipyError::Json)?;
    if !matches!(root, Json::Object(_)) {
        return Ok(KlipyPage::default());
    }
    if matches!(root.get("result"), Some(Json::Bool(false))) {
        return Err(KlipyError::Refused(error_of(&root)?));
    }
    let Some(data @ Json::Object(_)) = root.get("data") else { return Ok(KlipyPage::default()) };
    let has_next = matches!(data.get("has_next"), Some(Json::Bool(true)));
    let Some(Json::Array(list)) = data.get("data") else { return Ok(KlipyPage { items: Vec::new(), has_next }) };
    let mut items = Vec::new();
    for entry in list {
        if !matches!(entry, Json::Object(_)) {
            continue;
        }
        if text_of(entry, "type")?.is_some_and(|t| t.eq_ignore_ascii_case("ad")) {
            continue;
        }
        let Some(file @ Json::Object(_)) = entry.get("file") else { continue };
        let slug = match text_of(entry, "slug")? {
            Some(s) => Some(s),
            None => text_of(entry, "id")?,
        };
        let Some(slug) = slug.filter(|s| !s.is_empty()) else { continue };
        let preview = pick(file, &["xs", "sm", "md"], &["gif", "png", "jpg"], i64::MAX)?;
        let send = pick(file, &["md", "sm", "hd", "xs"], &["gif", "png"], MAX_FILE_BYTES)?;
        let (Some(preview), Some(send)) = (preview, send) else { continue };
        items.push(KlipyItem {
            slug,
            title: text_of(entry, "title")?.unwrap_or_default(),
            preview: preview.0,
            file: send.0,
            width: send.1,
            height: send.2,
            size: send.3,
        });
    }
    Ok(KlipyPage { items, has_next })
}

type Picked = (String, i32, i32, i64);

fn pick(file: &Json, sizes: &[&str], formats: &[&str], max_bytes: i64) -> Result<Option<Picked>, KlipyError> {
    for size in sizes {
        let Some(variants @ Json::Object(_)) = file.get(size) else { continue };
        for format in formats {
            let Some(media @ Json::Object(_)) = variants.get(format) else { continue };
            let Some(url) = text_of(media, "url")?.as_deref().and_then(parse_https).filter(is_klipy_url) else { continue };
            let bytes = number_of(media, "size");
            if bytes > max_bytes {
                continue;
            }
            // `(int)` do C#: um número grande demais dá a volta.
            return Ok(Some((url.absolute, number_of(media, "width") as i32, number_of(media, "height") as i32, bytes)));
        }
    }
    Ok(None)
}

fn error_of(root: &Json) -> Result<String, KlipyError> {
    if let Some(errors @ Json::Object(_)) = root.get("errors")
        && let Some(Json::Array(messages)) = errors.get("message")
    {
        for message in messages {
            match message {
                Json::Text(Err(())) => return Err(KlipyError::Refused(BROKEN_TEXT.into())),
                Json::Text(Ok(text)) if !text.is_empty() => {
                    return Ok(if text.to_ascii_lowercase().contains("key") {
                        "A chave do KLIPY não foi aceita. Confira se copiou a chave inteira.".into()
                    } else {
                        text.clone()
                    });
                }
                _ => {}
            }
        }
    }
    Ok("O KLIPY não respondeu direito. Tente de novo daqui a pouco.".into())
}

// ── Emojis ──

/// Um emoji do padrão Unicode, o nome em inglês (para a busca) e o grupo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiEntry {
    pub emoji: String,
    pub name: String,
    pub group: String,
}

/// Os emojis do padrão Unicode guardados no app. Formato: "#Grupo" (sem tab) abre um grupo; cada linha é "emoji\tnome";
/// "# " é comentário.
pub fn parse_emojis(content: &str) -> Vec<EmojiEntry> {
    let mut list = Vec::new();
    let mut group: Option<String> = None;
    for raw in content.split('\n') {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() || line.starts_with("# ") {
            continue;
        }
        // "#️⃣" (o emoji do jogo da velha) também começa com #: grupo é só a linha sem tab.
        if line.starts_with('#') && !line.contains('\t') {
            group = Some(text::trim(&line[1..]).to_owned());
            continue;
        }
        let Some(group) = &group else { continue };
        let Some(tab) = line.find('\t').filter(|&t| t > 0) else { continue };
        list.push(EmojiEntry { emoji: line[..tab].to_owned(), name: text::trim(&line[tab + 1..]).to_owned(), group: group.clone() });
    }
    list
}

/// Os que têm todas as palavras da busca no nome (sem diferença de maiúsculas).
pub fn search_emojis<'a>(all: &'a [EmojiEntry], query: &str) -> Vec<&'a EmojiEntry> {
    let words: Vec<String> = query.split(' ').map(text::trim).filter(|w| !w.is_empty()).map(ordinal_upper).collect();
    if words.is_empty() {
        return all.iter().collect();
    }
    all.iter()
        .filter(|e| {
            let name = ordinal_upper(&e.name);
            words.iter().all(|w| name.contains(w.as_str()))
        })
        .collect()
}

/// A maiúscula que o `OrdinalIgnoreCase` do .NET usa: letra a letra, sem juntar "ı" com "I" nem "ſ" com "S".
fn ordinal_upper(value: &str) -> String {
    value.chars().map(|c| if matches!(c, '\u{131}' | '\u{17F}') { c } else { text::upper_invariant(c.encode_utf8(&mut [0; 4])).chars().next().unwrap_or(c) }).collect()
}
