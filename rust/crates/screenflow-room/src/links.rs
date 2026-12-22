//! Links no texto do chat e as prévias de vídeo (YouTube, Instagram, TikTok, Vimeo, Dailymotion, Streamable, Google
//! Drive e Docs). Porta de `ChatLinks.cs` e `EmbedLinks.cs`. O C# lê os endereços com o `Uri` do .NET; aqui é o crate
//! `url` (padrão WHATWG), conferido com os mesmos casos.

use url::Url;

use crate::text;

pub const MAX_URL_LENGTH: usize = 2048;

/// Um pedaço do texto: comum ou link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTextPart {
    pub text: String,
    pub url: Option<Url>,
}

impl ChatTextPart {
    pub fn is_link(&self) -> bool {
        self.url.is_some()
    }
}

fn letter_or_number(c: char) -> bool {
    use unicode_general_category::{get_general_category as cat, GeneralCategory as G};
    // O C# olha a unidade UTF-16 de antes: a metade de um emoji não é letra nem número.
    !text::is_supplementary(c)
        && matches!(
            cat(c),
            G::UppercaseLetter
                | G::LowercaseLetter
                | G::TitlecaseLetter
                | G::ModifierLetter
                | G::OtherLetter
                | G::DecimalNumber
                | G::LetterNumber
                | G::OtherNumber
        )
}

/// `\s` das regex do .NET: os espaços do Unicode (categoria Z) e \t \n \v \f \r e U+0085.
fn regex_space(c: char) -> bool {
    use unicode_general_category::{get_general_category as cat, GeneralCategory as G};
    matches!(c, '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | '\u{0085}')
        || matches!(cat(c), G::SpaceSeparator | G::LineSeparator | G::ParagraphSeparator)
}

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Os candidatos a link: "http://", "https://" ou "www." no começo de uma palavra, até um espaço, "<", ">" ou aspas.
fn candidates(text: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut previous: Option<char> = None;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let c = rest.chars().next().unwrap();
        if previous.is_none_or(|p| !letter_or_number(p)) {
            let prefix = ["https://", "http://", "www."].into_iter().find(|p| starts_with_ignore_ascii_case(rest, p)).map(str::len);
            if let Some(prefix) = prefix {
                let body: usize = rest[prefix..].chars().take_while(|c| !regex_space(*c) && !matches!(c, '<' | '>' | '"')).map(char::len_utf8).sum();
                if body > 0 {
                    let end = i + prefix + body;
                    found.push((i, end));
                    previous = text[..end].chars().next_back();
                    i = end;
                    continue;
                }
            }
        }
        previous = Some(c);
        i += c.len_utf8();
    }
    found
}

/// Tira pontuação do fim do link ("veja www.x.com." não leva o ponto) e parênteses que não abriram no link.
fn trim_token(token: &str) -> &str {
    let mut end = token.len();
    while let Some(c) = token[..end].chars().next_back() {
        let open = match c {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            _ => None,
        };
        let drop = matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '…')
            || open.is_some_and(|open| token[..end].matches(open).count() < token[..end].matches(c).count());
        if !drop {
            break;
        }
        end -= c.len_utf8();
    }
    &token[..end]
}

/// Separa o texto em pedaços comuns e links.
pub fn split(text: Option<&str>) -> Vec<ChatTextPart> {
    let Some(text) = text.filter(|t| !t.is_empty()) else { return Vec::new() };
    let mut parts = Vec::new();
    let mut last = 0;
    for (start, end) in candidates(text) {
        let token = trim_token(&text[start..end]);
        let Some(url) = parse(Some(token)) else { continue };
        if start > last {
            parts.push(ChatTextPart { text: text[last..start].to_string(), url: None });
        }
        parts.push(ChatTextPart { text: token.to_string(), url: Some(url) });
        last = start + token.len();
    }
    if last < text.len() {
        parts.push(ChatTextPart { text: text[last..].to_string(), url: None });
    }
    parts
}

/// Um link que abre no navegador: http ou https, sem usuário e senha, com um host de verdade (com ponto, ou localhost,
/// ou um IP).
pub fn parse(text: Option<&str>) -> Option<Url> {
    let text = text.filter(|t| !text::is_null_or_white_space(Some(t)) && text::utf16_len(t) <= MAX_URL_LENGTH)?;
    let mut raw = text::trim(text).to_string();
    if starts_with_ignore_ascii_case(&raw, "www.") {
        raw = format!("https://{raw}");
    }
    if !dotnet_authority_ok(&raw) {
        return None;
    }
    let escaped = escape_like_dotnet(&raw);
    let url = Url::parse(&escaped).ok().or_else(|| Url::parse(&punycode_host(&escaped)?).ok())?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    // O .NET recusa nomes com um pedaço vazio ("https://.com", "x..com").
    if let Some(url::Host::Domain(domain)) = url.host()
        && (domain.starts_with('.') || domain.contains(".."))
    {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str().filter(|h| !h.is_empty())?;
    if !host.contains('.') && !host.contains(':') && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    (url.as_str().len() <= MAX_URL_LENGTH).then_some(url)
}

/// O pedaço entre "://" e o caminho, como o .NET o separa ("\" também fecha).
fn authority(raw: &str) -> Option<&str> {
    let rest = &raw[raw.find("://")? + 3..];
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// O .NET só aceita no nome do host letras, números, "-", "_", "." e caracteres fora do ASCII; a porta é um número de
/// 0 a 65535 (vazia vale a padrão). O `url` aceita mais coisa ("x.com(a)"), então a checagem vem antes.
fn dotnet_authority_ok(raw: &str) -> bool {
    let Some(auth) = authority(raw) else { return true };
    // Usuário e senha são recusados depois, e o .NET os separa pelo último "@".
    let host_port = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    if host_port.starts_with('[') {
        return true;
    }
    let (host, port) = host_port.split_once(':').map_or((host_port, None), |(h, p)| (h, Some(p)));
    let host_ok = !host.is_empty() && host.chars().all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let port_ok = port.is_none_or(|p| p.is_empty() || (p.len() <= 10 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u64>().is_ok_and(|n| n <= 65535)));
    host_ok && port_ok
}

/// O .NET guarda um nome fora do ASCII como está ("x.com…a"); o `url` passa o nome pelo IDN e recusa o que o IDN
/// recusa ("…" vira "..."). Nesse caso cada pedaço com caractere fora do ASCII vira "u" + o UTF-8 em hexadecimal, só
/// para o endereço existir: o texto do link continua o original, e um nome assim não abre em navegador nenhum (o
/// Windows também o passa pelo IDN), como no C#.
fn punycode_host(text: &str) -> Option<String> {
    let auth = authority(text)?;
    let start = auth.as_ptr() as usize - text.as_ptr() as usize;
    let (user, host_port) = auth.rsplit_once('@').map_or(("", auth), |(u, h)| (u, h));
    let (host, port) = host_port.split_once(':').map_or((host_port, None), |(h, p)| (h, Some(p)));
    if host.is_ascii() {
        return None;
    }
    let labels: Vec<String> = host
        .split('.')
        .map(|label| if label.is_ascii() { label.to_string() } else { label.bytes().fold(String::from("u"), |s, b| s + &format!("{b:02x}")) })
        .collect();
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..start]);
    if !user.is_empty() {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&labels.join("."));
    if let Some(port) = port {
        out.push(':');
        out.push_str(port);
    }
    out.push_str(&text[start + auth.len()..]);
    Some(out)
}

/// Escapa como o .NET grava: um "%" que não começa um escape vira "%25", e "{", "}", "|", "^" e "`" fora do host
/// viram "%7B" etc. (o `url` os deixa como estão).
fn escape_like_dotnet(text: &str) -> String {
    let path_start = authority(text).map_or(0, |a| a.as_ptr() as usize - text.as_ptr() as usize + a.len());
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let escape = c == '%' && bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
        match c {
            '%' if !escape => out.push_str("%25"),
            '{' | '}' | '|' | '^' | '`' if i >= path_start => out.push_str(&format!("%{:02X}", c as u32)),
            '\u{AD}' if i < path_start => {} // o hífen invisível some do nome, como no IDN
            _ => out.push(c),
        }
    }
    out
}

// ───────────────────────── Prévias de vídeo ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedInfo {
    pub provider: &'static str,
    pub title: &'static str,
    pub embed_url: String,
    pub source: Url,
    pub allowed_hosts: &'static [&'static str],
}

const YOUTUBE_HOSTS: [&str; 6] = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be", "www.youtu.be"];

fn all_bytes(text: &str, min: usize, max: usize, ok: impl Fn(u8) -> bool) -> bool {
    (min..=max).contains(&text.len()) && text.bytes().all(ok)
}

fn youtube_id(text: &str) -> bool {
    all_bytes(text, 11, 11, |b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn generic_id(text: &str) -> bool {
    all_bytes(text, 5, 64, |b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn digits(text: &str) -> bool {
    all_bytes(text, 5, 25, |b| b.is_ascii_digit())
}

fn user_name(text: &str) -> bool {
    all_bytes(text, 1, 40, |b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
}

fn make(provider: &'static str, title: &'static str, embed: String, source: &Url, hosts: &'static [&'static str]) -> Option<EmbedInfo> {
    Some(EmbedInfo { provider, title, embed_url: embed, source: source.clone(), allowed_hosts: hosts })
}

/// A prévia de um link de vídeo ou documento que abre dentro do chat (`None`: fica só como link).
pub fn resolve(url: &Url) -> Option<EmbedInfo> {
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    let query = parse_query(url.query().unwrap_or(""));

    if YOUTUBE_HOSTS.contains(&host.as_str()) {
        return youtube(url, &host, &segments, &query);
    }
    match host.as_str() {
        "instagram.com" | "www.instagram.com" => {
            let i = usize::from(segments.len() >= 3 && user_name(segments[0]));
            if segments.len() == i + 2 && matches!(segments[i], "p" | "reel" | "reels" | "tv") && generic_id(segments[i + 1]) {
                return make(
                    "Instagram",
                    "Vídeo do Instagram",
                    format!("https://www.instagram.com/p/{}/embed/", segments[i + 1]),
                    url,
                    &["www.instagram.com", "instagram.com", "static.cdninstagram.com", "scontent.cdninstagram.com"],
                );
            }
            None
        }
        "tiktok.com" | "www.tiktok.com" | "m.tiktok.com" => {
            if segments.len() == 3 && segments[0].starts_with('@') && segments[1] == "video" && digits(segments[2]) {
                return make("TikTok", "Vídeo do TikTok", format!("https://www.tiktok.com/embed/v2/{}", segments[2]), url, &[
                    "www.tiktok.com",
                    "tiktok.com",
                ]);
            }
            None
        }
        "vimeo.com" | "www.vimeo.com" | "player.vimeo.com" => {
            let last = *segments.last()?;
            if digits(last) && segments.len() <= 2 && (segments.len() == 1 || segments[0] == "video") {
                return make("Vimeo", "Vídeo do Vimeo", format!("https://player.vimeo.com/video/{last}"), url, &["player.vimeo.com", "vimeo.com"]);
            }
            None
        }
        "dailymotion.com" | "www.dailymotion.com" => {
            if segments.len() == 2 && segments[0] == "video" && generic_id(segments[1]) {
                return make("Dailymotion", "Vídeo do Dailymotion", format!("https://www.dailymotion.com/embed/video/{}", segments[1]), url, &[
                    "www.dailymotion.com",
                    "dailymotion.com",
                    "geo.dailymotion.com",
                ]);
            }
            None
        }
        "streamable.com" | "www.streamable.com" => {
            let id = match segments.as_slice() {
                [id] => *id,
                ["e", id] => *id,
                _ => return None,
            };
            if all_bytes(id, 4, 12, |b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
                return make("Streamable", "Vídeo do Streamable", format!("https://streamable.com/e/{id}"), url, &["streamable.com"]);
            }
            None
        }
        "drive.google.com" => {
            if segments.len() >= 3 && segments[0] == "file" && segments[1] == "d" && generic_id(segments[2]) {
                return make("Google Drive", "Arquivo do Google Drive", format!("https://drive.google.com/file/d/{}/preview", segments[2]), url, &[
                    "drive.google.com",
                    "drive.usercontent.google.com",
                    "accounts.google.com",
                    "docs.google.com",
                ]);
            }
            None
        }
        "docs.google.com" => {
            if segments.len() >= 3 && segments[1] == "d" && generic_id(segments[2]) {
                let (title, tail) = match segments[0] {
                    "document" => ("Documento do Google", "preview"),
                    "spreadsheets" => ("Planilha do Google", "preview"),
                    "presentation" => ("Apresentação do Google", "embed"),
                    _ => return None,
                };
                return make("Google Docs", title, format!("https://docs.google.com/{}/d/{}/{tail}", segments[0], segments[2]), url, &[
                    "docs.google.com",
                    "accounts.google.com",
                    "drive.google.com",
                ]);
            }
            None
        }
        _ => None,
    }
}

fn youtube(url: &Url, host: &str, segments: &[&str], query: &[(String, String)]) -> Option<EmbedInfo> {
    let get = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let id = if host.ends_with("youtu.be") {
        (segments.len() == 1).then(|| segments[0])
    } else if segments == ["watch"] {
        get("v")
    } else if segments.len() == 2 && matches!(segments[0], "shorts" | "embed" | "live" | "v") {
        Some(segments[1])
    } else {
        None
    };
    let id = id.filter(|id| youtube_id(id))?;
    let mut embed = format!("https://www.youtube-nocookie.com/embed/{id}?rel=0&playsinline=1");
    if let Some(t) = get("t").or_else(|| get("start")) {
        let seconds = parse_seconds(Some(t));
        if seconds > 0 {
            embed.push_str(&format!("&start={seconds}"));
        }
    }
    make("YouTube", "Vídeo do YouTube", embed, url, &[
        "www.youtube-nocookie.com",
        "youtube-nocookie.com",
        "www.youtube.com",
        "youtube.com",
        "accounts.google.com",
    ])
}

/// O `int.TryParse` do .NET: espaços nas pontas, sinal, só algarismos (e zeros nulos no fim).
fn dotnet_int(text: &str) -> Option<i64> {
    let trimmed = text.trim_end_matches('\0');
    let space = |c: char| matches!(c, '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ');
    let trimmed = trimmed.trim_matches(space);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = digits.trim_start_matches('0').parse().unwrap_or(if digits.bytes().all(|b| b == b'0') { 0 } else { i64::MAX });
    let value = if negative { -value } else { value };
    (i32::MIN as i64..=i32::MAX as i64).contains(&value).then_some(value)
}

/// "90", "1m30s", "1h2m3s" em segundos (até 24 h). Zero se não entende.
pub fn parse_seconds(text: Option<&str>) -> i32 {
    let Some(text) = text.filter(|t| !t.is_empty()) else { return 0 };
    if let Some(plain) = dotnet_int(text) {
        return plain.clamp(0, 86_400) as i32;
    }
    // ^(?:(\d{1,2})h)?(?:(\d{1,3})m)?(?:(\d{1,5})s)?$ (o "$" do .NET aceita um "\n" no fim).
    let mut rest = text.strip_suffix('\n').unwrap_or(text);
    let mut total: i64 = 0;
    for (unit, max, factor) in [('h', 2, 3600), ('m', 3, 60), ('s', 5, 1)] {
        let count = rest.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=max).contains(&count) && rest[count..].starts_with(unit) {
            total += rest[..count].parse::<i64>().unwrap() * factor;
            rest = &rest[count + 1..];
        }
    }
    if !rest.is_empty() {
        return 0;
    }
    total.clamp(0, 86_400) as i32
}

/// `Uri.UnescapeDataString`: "%xx" viram bytes; o que não forma UTF-8 válido fica como estava.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            // Junta a sequência de escapes seguidos e decodifica o que for UTF-8 válido.
            let mut decoded = Vec::new();
            let mut j = i;
            while j + 2 < bytes.len() && bytes[j] == b'%' && bytes[j + 1].is_ascii_hexdigit() && bytes[j + 2].is_ascii_hexdigit() {
                decoded.push(u8::from_str_radix(&text[j + 1..j + 3], 16).unwrap());
                j += 3;
            }
            if decoded.is_empty() {
                out.push('%');
                i += 1;
                continue;
            }
            match String::from_utf8(decoded) {
                Ok(s) => out.push_str(&s),
                Err(_) => out.push_str(&text[i..j]),
            }
            i = j;
            continue;
        }
        let c = text[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    let mut result: Vec<(String, String)> = Vec::new();
    for pair in query.trim_start_matches('?').split('&').filter(|p| !p.is_empty()) {
        let Some(eq) = pair.find('=').filter(|eq| *eq > 0) else { continue };
        let key = unescape(&pair[..eq]);
        if !result.iter().any(|(k, _)| *k == key) {
            result.push((key, unescape(&pair[eq + 1..])));
        }
    }
    result
}

fn html_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '\u{A0}'..='\u{FF}' => out.push_str(&format!("&#{};", c as u32)),
            c if text::is_supplementary(c) => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// A página que mostra a prévia: só o iframe do serviço, com a política de conteúdo presa aos hosts dele.
pub fn build_host_page(info: &EmbedInfo) -> String {
    let sources = info.allowed_hosts.iter().map(|h| format!("https://{h}")).collect::<Vec<_>>().join(" ");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"strict-origin-when-cross-origin\">\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; frame-src {sources}; style-src 'unsafe-inline'\">\
<style>html,body{{margin:0;height:100%;background:#000;overflow:hidden}}iframe{{border:0;width:100%;height:100%}}</style></head><body>\
<iframe src=\"{}\" referrerpolicy=\"strict-origin-when-cross-origin\" \
allow=\"autoplay; clipboard-write; encrypted-media; fullscreen; picture-in-picture; web-share\" allowfullscreen></iframe></body></html>",
        html_encode(&info.embed_url)
    )
}
