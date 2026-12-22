//! Leitura de JSON como o `System.Text.Json` (do .NET) lê as classes do ScreenFlow: campo faltando vale o padrão, tipo
//! errado invalida o registro, Guid só no formato "D" e `byte[]` em base64. Usado pelo chat guardado e pelas conversas
//! privadas.

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::attachments::{ChatFile, ChatSticker, ChatVoice};

/// Erro de leitura (o `JsonException` do C#: a linha toda é ignorada).
pub struct Bad;

pub type Read<T> = Result<T, Bad>;

/// Os campos como o `System.Text.Json` lê: faltando vale o padrão; o tipo errado invalida a linha.
pub fn string_field(object: &Map<String, Value>, key: &str) -> Read<Option<String>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Err(Bad),
    }
}

pub fn int_field<T: TryFrom<i64> + Default>(object: &Map<String, Value>, key: &str) -> Read<T> {
    match object.get(key) {
        None => Ok(T::default()),
        Some(Value::Number(n)) => n.as_i64().and_then(|v| T::try_from(v).ok()).ok_or(Bad),
        _ => Err(Bad),
    }
}

pub fn u64_field(object: &Map<String, Value>, key: &str) -> Read<u64> {
    match object.get(key) {
        None => Ok(0),
        Some(Value::Number(n)) => n.as_u64().ok_or(Bad),
        _ => Err(Bad),
    }
}

pub fn bool_field(object: &Map<String, Value>, key: &str) -> Read<bool> {
    match object.get(key) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(Bad),
    }
}

/// Um Guid no formato "D" (36 letras, com traços), maiúsculas ou minúsculas.
pub fn guid_field(object: &Map<String, Value>, key: &str) -> Read<Uuid> {
    match object.get(key) {
        None => Ok(Uuid::nil()),
        Some(Value::String(s)) => {
            let b = s.as_bytes();
            let shape = b.len() == 36
                && b.iter().enumerate().all(|(i, &c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() });
            if shape { Uuid::parse_str(s).map_err(|_| Bad) } else { Err(Bad) }
        }
        _ => Err(Bad),
    }
}

/// Base64 estrito (sem espaços, com o `=` certo), como o `System.Text.Json` lê `byte[]`.
pub fn bytes_field(object: &Map<String, Value>, key: &str) -> Read<Option<Vec<u8>>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            // Como o Base64 do .NET: espaço, tab e quebras de linha no meio são ignorados.
            let compact: String = s.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
            if !compact.len().is_multiple_of(4) {
                return Err(Bad);
            }
            screenflow_security::b64::decode(&compact).map(Some).ok_or(Bad)
        }
        _ => Err(Bad),
    }
}

pub fn object_field<'a>(object: &'a Map<String, Value>, key: &str) -> Read<Option<&'a Map<String, Value>>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(o)) => Ok(Some(o)),
        _ => Err(Bad),
    }
}

/// Um enum como o `JsonStringEnumConverter` lê: número (dentro do tipo), ou texto com o nome (sem diferenciar
/// maiúsculas, com espaços em volta e nomes juntados por vírgula) ou com o número.
pub fn enum_value(value: &Value, names: &[(&str, i64)], min: i64, max: i64) -> Read<i64> {
    let in_range = |n: i64| if (min..=max).contains(&n) { Ok(n) } else { Err(Bad) };
    match value {
        Value::Number(n) => in_range(n.as_i64().ok_or(Bad)?),
        Value::String(text) => {
            let trimmed = text.trim();
            let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return in_range(trimmed.parse::<i64>().map_err(|_| Bad)?);
            }
            // Uma vírgula no fim ainda vale ("Invite,"); duas, não.
            let list = trimmed.strip_suffix(',').unwrap_or(trimmed);
            if list.is_empty() {
                return Err(Bad);
            }
            let mut total = 0;
            for part in list.split(',') {
                let part = part.trim();
                let (_, value) = names.iter().find(|(name, _)| name.eq_ignore_ascii_case(part)).ok_or(Bad)?;
                total |= value;
            }
            Ok(total)
        }
        _ => Err(Bad),
    }
}

pub(crate) fn read_file(object: &Map<String, Value>) -> Read<Option<ChatFile>> {
    let share = string_field(object, "Share")?;
    let name = string_field(object, "Name")?;
    let size = int_field::<i64>(object, "Size")?;
    let hash = string_field(object, "Hash")?;
    let key = string_field(object, "Key")?;
    let port = int_field::<i32>(object, "Port")?;
    let kind = int_field::<u8>(object, "Kind")?;
    let duration = int_field::<i32>(object, "Duration")?;
    let addresses = match object.get("Addresses") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => list.push(s.clone()),
                    // Um item nulo não tem IP: no C# ele só some da lista de endereços.
                    Value::Null => list.push(String::new()),
                    _ => return Err(Bad),
                }
            }
            Some(list)
        }
        _ => return Err(Bad),
    };
    // Com algum texto nulo o arquivo não vale (no C# o `IsValid` dá falso ou quebra).
    let (Some(share), Some(name), Some(hash), Some(key)) = (share, name, hash, key) else { return Ok(None) };
    Ok(Some(ChatFile { share, name, size, hash, key, port, kind, duration, addresses }))
}

pub(crate) fn read_voice(object: &Map<String, Value>) -> Read<Option<ChatVoice>> {
    let id = string_field(object, "Id")?;
    let size = int_field::<i32>(object, "Size")?;
    let duration_ms = int_field::<i32>(object, "DurationMs")?;
    let waveform = bytes_field(object, "Waveform")?;
    let key = bytes_field(object, "Key")?;
    let (Some(id), Some(waveform)) = (id, waveform) else { return Ok(None) };
    Ok(Some(ChatVoice { id, size, duration_ms, waveform, key }))
}

pub(crate) fn read_sticker(object: &Map<String, Value>) -> Read<Option<ChatSticker>> {
    let id = string_field(object, "Id")?;
    let size = int_field::<i32>(object, "Size")?;
    let width = int_field::<i32>(object, "Width")?;
    let height = int_field::<i32>(object, "Height")?;
    let animated = bool_field(object, "Animated")?;
    let audio_ms = int_field::<i32>(object, "AudioMs")?;
    let name = string_field(object, "Name")?;
    let key = bytes_field(object, "Key")?;
    let (Some(id), Some(name)) = (id, name) else { return Ok(None) };
    Ok(Some(ChatSticker { id, size, width, height, animated, audio_ms, name, key }))
}

