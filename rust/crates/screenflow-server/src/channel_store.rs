//! Os canais de um servidor ScreenFlow (1.4.1), guardados num arquivo: qualquer pessoa no servidor cria, renomeia e
//! apaga, e eles continuam lá quando o servidor reinicia. O chat "geral" e a voz "Geral" existem sempre e não mudam (as
//! versões antigas só conhecem eles). Um canal de texto renomeado leva a conversa junto: o servidor lembra o nome antigo
//! e manda o histórico dele com o nome novo. Porta de `Server/ChannelStore.cs`: os mesmos `canais.json` e
//! `canais-renomeados.json`, que abrem nas duas versões.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use screenflow_room::channels::{self, MAX_PER_SERVER, RoomChannel, RoomChannelKind};
use screenflow_room::json;
use screenflow_room::json_doc::{Json, parse_document};
use screenflow_room::log;
use screenflow_room::server::RoomChannelOperation;

const MAX_RENAMES: usize = 64;
const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

#[derive(Default)]
struct Inner {
    channels: Vec<RoomChannel>,
    /// Nome antigo de um canal de texto (a chave) → o nome de agora, na ordem em que foram renomeados.
    renames: Vec<(String, String)>,
}

pub struct ChannelStore {
    file: Option<PathBuf>,
    renames_file: Option<PathBuf>,
    inner: Mutex<Inner>,
}

/// O motivo de uma mudança não valer nesta lista de canais (`None`: vale). O app usa antes de mandar a mudança para o
/// servidor, para avisar na hora em vez de esperar a lista não mudar.
pub fn problem(channels: &[RoomChannel], operation: RoomChannelOperation, channel: &RoomChannel, renamed: Option<&RoomChannel>) -> Option<String> {
    let index = index_of(channels, channel);
    let message = match operation {
        RoomChannelOperation::Create => {
            if channel.is_default() || index.is_some() {
                "Esse canal já existe.".to_string()
            } else if channels.len() >= MAX_PER_SERVER {
                format!("O servidor já tem {MAX_PER_SERVER} canais. Apague um para criar outro.")
            } else {
                return None;
            }
        }
        RoomChannelOperation::Rename => {
            let Some(renamed) = renamed.filter(|r| !channel.is_default() && !r.is_default()) else {
                return Some("O chat geral e a voz Geral não mudam de nome.".into());
            };
            let Some(index) = index else { return Some("Esse canal não existe mais.".into()) };
            if renamed.kind != channel.kind {
                "Um canal não muda de tipo.".to_string()
            } else if index_of(channels, renamed).is_some_and(|clash| clash != index) {
                "Já existe um canal com esse nome.".to_string()
            } else {
                return None;
            }
        }
        RoomChannelOperation::Delete => {
            if channel.is_default() {
                "O chat geral e a voz Geral não podem ser apagados.".to_string()
            } else if index.is_none() {
                "Esse canal não existe mais.".to_string()
            } else {
                return None;
            }
        }
    };
    Some(message)
}

/// A mensagem de uma operação que esta versão não conhece.
pub const UNKNOWN_OPERATION: &str = "Operação desconhecida.";

fn index_of(channels: &[RoomChannel], channel: &RoomChannel) -> Option<usize> {
    channels.iter().position(|c| c.same(channel))
}

impl ChannelStore {
    /// A lista guardada em `file` (`None`: só na memória). O arquivo dos renomeados fica ao lado, com
    /// `-renomeados.json` no nome.
    pub fn new(file: Option<PathBuf>) -> Self {
        let renames_file = file.as_ref().map(|f| {
            let folder = f.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            folder.join(format!("{stem}-renomeados.json"))
        });
        let store = Self { file, renames_file, inner: Mutex::new(Inner::default()) };
        store.load();
        store
    }

    pub fn all(&self) -> Vec<RoomChannel> {
        self.inner.lock().unwrap().channels.clone()
    }

    /// Muda a lista. Retorna `None` se deu certo, ou o motivo de não ter mudado.
    pub fn apply(&self, operation: RoomChannelOperation, channel: &RoomChannel, renamed: Option<&RoomChannel>) -> Option<String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(problem) = problem(&inner.channels, operation, channel, renamed) {
            return Some(problem);
        }
        let index = index_of(&inner.channels, channel);
        match operation {
            RoomChannelOperation::Create => {
                inner.channels.push(channel.clone());
                // Um canal novo com o nome antigo de outro não herda a conversa de lá.
                if channel.kind == RoomChannelKind::Text {
                    let key = channel.key();
                    inner.renames.retain(|(from, _)| *from != key);
                }
            }
            RoomChannelOperation::Rename => {
                let index = index.expect("conferido em problem");
                let renamed = renamed.expect("conferido em problem").clone();
                let old = std::mem::replace(&mut inner.channels[index], renamed.clone());
                if old.kind == RoomChannelKind::Text {
                    remember(&mut inner.renames, &old, &renamed);
                }
            }
            RoomChannelOperation::Delete => {
                inner.channels.remove(index.expect("conferido em problem"));
            }
        }
        self.save(&inner);
        None
    }

    /// O nome de agora de um canal de texto que pode ter sido renomeado (o próprio nome, se não foi).
    pub fn current_text_name(&self, channel: Option<&str>) -> Option<String> {
        let channel = channel?;
        if channels::is_default_text(Some(channel)) {
            return Some(channel.to_string());
        }
        let key = channels::key(Some(channel));
        let inner = self.inner.lock().unwrap();
        Some(inner.renames.iter().find(|(from, _)| *from == key).map_or_else(|| channel.to_string(), |(_, to)| to.clone()))
    }

    fn load(&self) {
        let Some(file) = self.file.as_ref().filter(|f| f.is_file()) else { return };
        let mut inner = self.inner.lock().unwrap();
        match read_text(file).and_then(|t| read_channels(&t)) {
            Some(read) => inner.channels = channels::normalize(&read, MAX_PER_SERVER),
            None => log::warn("Servidor: os canais guardados não abriram (o arquivo está estragado ou não pôde ser lido). Começando sem canais."),
        }
        if let Some(renames_file) = self.renames_file.as_ref().filter(|f| f.is_file()) {
            match read_text(renames_file).and_then(|t| read_renames(&t)) {
                Some(read) => {
                    let mut clean: Vec<(String, String)> = read
                        .into_iter()
                        .filter(|(k, v)| k.as_deref().is_some_and(|k| !k.is_empty()) && channels::create(RoomChannelKind::Text, v.as_deref()).is_some())
                        .map(|(k, v)| (channels::key(k.as_deref()), channels::clean_name(RoomChannelKind::Text, v.as_deref())))
                        .collect();
                    if clean.len() > MAX_RENAMES {
                        clean.drain(..clean.len() - MAX_RENAMES);
                    }
                    inner.renames = clean;
                }
                None => log::warn("Servidor: a lista de canais renomeados não abriu (o arquivo está estragado ou não pôde ser lido)."),
            }
        }
    }

    fn save(&self, inner: &Inner) {
        let Some(file) = &self.file else { return };
        let result = (|| -> std::io::Result<()> {
            if let Some(folder) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(folder)?;
            }
            write_atomic(file, &channels_json(&inner.channels))?;
            if let Some(renames_file) = &self.renames_file {
                write_atomic(renames_file, &renames_json(&inner.renames))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            log::warn(&format!("Servidor: não deu para guardar os canais: {error}"));
        }
    }
}

fn remember(renames: &mut Vec<(String, String)>, old: &RoomChannel, renamed: &RoomChannel) {
    // Quem apontava para o nome antigo passa a apontar para o novo (renomear duas vezes leva a conversa junto).
    for (_, to) in renames.iter_mut() {
        if channels::same_name(Some(to), Some(&old.name)) {
            *to = renamed.name.clone();
        }
    }
    let (old_key, new_key) = (old.key(), renamed.key());
    renames.retain(|(from, _)| *from != old_key && *from != new_key);
    renames.push((old_key, renamed.name.clone()));
    if renames.len() > MAX_RENAMES {
        renames.drain(..renames.len() - MAX_RENAMES);
    }
}

/// O `File.ReadAllText`: UTF-8 (bytes inválidos viram U+FFFD), sem o BOM do começo.
fn read_text(file: &Path) -> Option<String> {
    let bytes = fs::read(file).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(text.strip_prefix('\u{FEFF}').map(str::to_string).unwrap_or(text))
}

fn write_atomic(file: &Path, text: &str) -> std::io::Result<()> {
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, file)
}

/// Um texto como o `JsonSerializer` lê para `string`: `None` com null, erro com outro tipo ou com metade de emoji solta.
fn text_value(value: Option<&Json>) -> Result<Option<String>, ()> {
    match value {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Text(Ok(t))) => Ok(Some(t.clone())),
        _ => Err(()),
    }
}

/// A lista de canais como o `JsonSerializer.Deserialize<List<RoomChannel>>` lê: `None` onde o .NET dá erro (aí nenhum
/// canal vale). Um canal com tipo que esta versão não conhece fica de fora sozinho.
fn read_channels(text: &str) -> Option<Vec<RoomChannel>> {
    let items = match parse_document(text)? {
        Json::Null => return Some(Vec::new()),
        Json::Array(items) => items,
        _ => return None,
    };
    let mut list = Vec::new();
    for item in &items {
        match item {
            Json::Null => continue,
            Json::Object(_) => {}
            _ => return None,
        }
        let kind = match item.get("Kind") {
            None => 0,
            Some(Json::Number(n)) if !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()) => {
                n.parse::<u16>().ok().filter(|k| *k <= 255)? as u8
            }
            Some(_) => return None,
        };
        let name = text_value(item.get("Name")).ok()?;
        if let (Some(kind), Some(name)) = (RoomChannelKind::from_byte(kind), name) {
            list.push(RoomChannel::new(kind, name));
        }
    }
    Some(list)
}

/// A lista de renomeados como o `JsonSerializer.Deserialize<List<KeyValuePair<string, string>>>` lê.
fn read_renames(text: &str) -> Option<Vec<(Option<String>, Option<String>)>> {
    let items = match parse_document(text)? {
        Json::Null => return Some(Vec::new()),
        Json::Array(items) => items,
        _ => return None,
    };
    items
        .iter()
        .map(|item| match item {
            Json::Object(_) => Some((text_value(item.get("Key")).ok()?, text_value(item.get("Value")).ok()?)),
            _ => None,
        })
        .collect()
}

/// O JSON indentado do `JsonSerializer` com `WriteIndented` (a quebra de linha do sistema).
fn indented(objects: impl Iterator<Item = Vec<(&'static str, String)>>) -> String {
    let objects: Vec<String> = objects
        .map(|fields| {
            let lines: Vec<String> = fields.into_iter().map(|(k, v)| format!("    {}: {v}", json::string(k))).collect();
            format!("  {{{NEW_LINE}{}{NEW_LINE}  }}", lines.join(&format!(",{NEW_LINE}")))
        })
        .collect();
    if objects.is_empty() { "[]".into() } else { format!("[{NEW_LINE}{}{NEW_LINE}]", objects.join(&format!(",{NEW_LINE}"))) }
}

fn channels_json(list: &[RoomChannel]) -> String {
    indented(list.iter().map(|c| vec![("Kind", (c.kind as u8).to_string()), ("Name", json::string(&c.name))]))
}

fn renames_json(list: &[(String, String)]) -> String {
    indented(list.iter().map(|(k, v)| vec![("Key", json::string(k)), ("Value", json::string(v))]))
}
