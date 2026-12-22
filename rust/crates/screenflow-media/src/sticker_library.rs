//! (1.5.0) As figurinhas deste PC: os pacotes, as favoritas e as recentes, e o arquivo de pacote (.sfpack) para mandar a
//! outra pessoa. Cada figurinha fica num arquivo com o id dela (o começo do SHA-256), conferido toda vez que é lido; a
//! lista fica em "biblioteca.json" no mesmo formato que a versão em C# grava (a atualização lê a lista que já existe).
//! Porta de `Media/StickerLibrary.cs`.

use crate::sticker::{self, Sticker};
use screenflow_room::attachments::sticker_clean_name;
use screenflow_room::json::IndentedWriter;
use screenflow_room::net_time::NetTime;
use screenflow_room::stj::{self, Bad, Read};
use screenflow_room::{blob, log, text};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

/// Os limites das figurinhas (os das Configurações ficam entre o mínimo e o máximo daqui).
pub mod limits {
    pub const DEFAULT_MAX_KB: i32 = 1024;
    pub const MIN_KB: i32 = 128;
    /// Com folga para caber como anexo da sala (2 MB, cifrado no privado).
    pub const MAX_KB: i32 = 1900;
    pub const DEFAULT_MAX_SECONDS: i32 = 6;
    pub const MIN_SECONDS: i32 = 1;
    pub const MAX_SECONDS: i32 = 10;
    pub const DEFAULT_MAX_AUDIO_SECONDS: i32 = 15;
    pub const MIN_AUDIO_SECONDS: i32 = 1;
    pub const MAX_AUDIO_SECONDS: i32 = 30;
    pub const MAX_STICKERS_PER_PACK: usize = 120;
    pub const MAX_PACKS: usize = 100;
    pub const MAX_RECENTS: usize = 32;
    pub const MAX_FAVORITES: usize = 500;
    pub const MAX_TAGS: usize = 8;
    pub const MAX_TAG_LENGTH: usize = 24;
    pub const MAX_PACK_NAME_LENGTH: usize = 40;
}

pub const FILE_EXTENSION: &str = ".sfst";
pub const PACK_EXTENSION: &str = ".sfpack";
const INDEX_NAME: &str = "biblioteca.json";
const INDEX_VERSION: i32 = 1;

/// Uma figurinha guardada neste PC (o arquivo fica em "stickers/<id>.sfst").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StickerInfo {
    /// O começo do SHA-256 do arquivo (o mesmo id do anexo da sala: quem já tem não baixa de novo).
    pub id: String,
    pub name: String,
    pub tags: Vec<String>,
    pub size: i32,
    pub width: i32,
    pub height: i32,
    pub animated: bool,
    pub audio_ms: i32,
    /// Criada neste PC (as suas dá para apagar de vez).
    pub mine: bool,
    pub added: NetTime,
}

impl StickerInfo {
    pub fn has_audio(&self) -> bool {
        self.audio_ms > 0
    }

    pub fn description(&self) -> String {
        sticker::describe(self.animated, self.audio_ms)
    }
}

/// Um pacote (coleção) de figurinhas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StickerPack {
    pub id: Uuid,
    pub name: String,
    /// A figurinha da capa (nada: a primeira).
    pub cover: Option<String>,
    pub created: NetTime,
    /// Quem criou o pacote (o nome de quando criou) e o id da pessoa (vazio se não souber).
    pub creator: String,
    pub creator_id: Uuid,
    /// Veio de um arquivo de pacote (de outra pessoa ou de outro PC).
    pub imported: bool,
    pub stickers: Vec<String>,
}

impl StickerPack {
    /// A capa que vale: a escolhida, se ainda está no pacote, ou a primeira.
    pub fn cover_id(&self) -> Option<&str> {
        match &self.cover {
            Some(cover) if self.stickers.contains(cover) => Some(cover),
            _ => self.stickers.first().map(String::as_str),
        }
    }
}

/// O que aconteceu ao importar um pacote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickerImportResult {
    pub pack: StickerPack,
    pub added: usize,
    pub already_had: usize,
    pub skipped: usize,
    pub merged: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Index {
    version: i32,
    stickers: Vec<StickerInfo>,
    packs: Vec<StickerPack>,
    favorites: Vec<String>,
    recents: Vec<String>,
}

type Listener = Arc<dyn Fn() + Send + Sync>;

/// A biblioteca. Segura entre threads; os avisos de mudança saem fora da trava.
pub struct StickerLibrary {
    folder: PathBuf,
    stickers: PathBuf,
    index: PathBuf,
    now: Box<dyn Fn() -> NetTime + Send + Sync>,
    data: Mutex<Index>,
    listeners: Mutex<Vec<Listener>>,
}

impl StickerLibrary {
    /// A pasta das figurinhas (fica criada). Usa a hora do relógio.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self::with_clock(folder, Box::new(NetTime::now_local))
    }

    pub fn with_clock(folder: impl Into<PathBuf>, now: Box<dyn Fn() -> NetTime + Send + Sync>) -> Self {
        let folder = folder.into();
        let stickers = folder.join("stickers");
        let index = folder.join(INDEX_NAME);
        if let Err(error) = fs::create_dir_all(&stickers) {
            log::warn(&format!("A pasta das figurinhas não foi criada: {error}"));
        }
        let library = StickerLibrary { folder, stickers, index, now, data: Mutex::new(Index { version: INDEX_VERSION, ..Index::default() }), listeners: Mutex::new(Vec::new()) };
        let loaded = library.load();
        *library.data.lock().unwrap() = loaded;
        library
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Avisa quando alguma coisa mudou (pode vir de qualquer thread).
    pub fn on_changed(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.listeners.lock().unwrap().push(Arc::new(listener));
    }

    fn changed(&self) {
        let listeners: Vec<Listener> = self.listeners.lock().unwrap().clone();
        for listener in listeners {
            listener();
        }
    }

    pub fn packs(&self) -> Vec<StickerPack> {
        self.data.lock().unwrap().packs.clone()
    }

    pub fn find_pack(&self, id: Uuid) -> Option<StickerPack> {
        self.data.lock().unwrap().packs.iter().find(|p| p.id == id).cloned()
    }

    pub fn find(&self, id: &str) -> Option<StickerInfo> {
        info(&self.data.lock().unwrap(), id).cloned()
    }

    pub fn has(&self, id: &str) -> bool {
        let data = self.data.lock().unwrap();
        info(&data, id).is_some() && self.path_of(id).is_file()
    }

    pub fn in_pack(&self, pack_id: Uuid) -> Vec<StickerInfo> {
        let data = self.data.lock().unwrap();
        data.packs.iter().find(|p| p.id == pack_id).map_or_else(Vec::new, |pack| infos(&data, &pack.stickers))
    }

    pub fn favorites(&self) -> Vec<StickerInfo> {
        let data = self.data.lock().unwrap();
        infos(&data, &data.favorites)
    }

    pub fn recents(&self) -> Vec<StickerInfo> {
        let data = self.data.lock().unwrap();
        infos(&data, &data.recents)
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.data.lock().unwrap().favorites.iter().any(|f| f == id)
    }

    /// As figurinhas cujo nome, etiquetas ou pacote têm todas as palavras procuradas (sem ligar para acentos).
    pub fn search(&self, query: Option<&str>) -> Vec<StickerInfo> {
        let folded = fold(query);
        let words: Vec<&str> = folded.split(' ').filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let data = self.data.lock().unwrap();
        let mut result = Vec::new();
        for info in &data.stickers {
            let packs: Vec<&str> = data.packs.iter().filter(|p| p.stickers.contains(&info.id)).map(|p| p.name.as_str()).collect();
            let text = fold(Some(&format!("{} {} {}", info.name, info.tags.join(" "), packs.join(" "))));
            if words.iter().all(|w| text.contains(w)) {
                result.push(info.clone());
            }
        }
        result
    }

    /// O arquivo da figurinha, conferido pelo SHA-256 (nada se não tiver ou se o arquivo mudou).
    pub fn read(&self, id: &str) -> Option<Vec<u8>> {
        if !blob::is_valid_id(Some(id)) {
            return None;
        }
        let path = self.path_of(id);
        let length = fs::metadata(&path).ok().filter(|m| m.is_file())?.len();
        if length == 0 || length > sticker::MAX_BYTES as u64 {
            return None;
        }
        let data = fs::read(&path).ok()?;
        (blob::id_of(&data) == id).then_some(data)
    }

    /// Guarda uma figurinha (conferida) e, com `pack_id`, põe no pacote. Se já tiver, só atualiza o nome quando ele
    /// estiver vazio (ou se for sua). Nada se o arquivo não for uma figurinha válida ou o pacote estiver cheio.
    pub fn add(&self, data: &[u8], name: Option<&str>, tags: Option<&[String]>, pack_id: Option<Uuid>, mine: bool) -> Option<StickerInfo> {
        let sticker = Sticker::try_read(data)?;
        let id = blob::id_of(data);
        let result;
        {
            let mut guard = self.data.lock().unwrap();
            let index = &mut *guard;
            let pack = match pack_id {
                Some(wanted) => {
                    let position = index.packs.iter().position(|p| p.id == wanted)?;
                    let pack = &index.packs[position];
                    if !pack.stickers.contains(&id) && pack.stickers.len() >= limits::MAX_STICKERS_PER_PACK {
                        return None;
                    }
                    Some(position)
                }
                None => None,
            };
            if !self.write_sticker(&id, data) {
                return None;
            }
            let now = &self.now;
            let position = match index.stickers.iter().position(|s| s.id == id) {
                Some(position) => position,
                None => {
                    index.stickers.push(StickerInfo { id: id.clone(), added: now(), ..StickerInfo::default() });
                    index.stickers.len() - 1
                }
            };
            let info = &mut index.stickers[position];
            info.size = data.len() as i32;
            info.width = sticker.width;
            info.height = sticker.height;
            info.animated = sticker.is_animated();
            info.audio_ms = sticker.audio_ms();
            info.mine |= mine;
            let clean = sticker_clean_name(name);
            if !clean.is_empty() && (info.name.is_empty() || mine) {
                info.name = clean;
            }
            if let Some(tags) = tags {
                info.tags = clean_tags(tags.iter().map(|t| Some(t.as_str())));
            }
            result = info.clone();
            if let Some(position) = pack
                && !index.packs[position].stickers.contains(&id)
            {
                index.packs[position].stickers.push(id);
            }
            self.save(index);
        }
        self.changed();
        Some(result)
    }

    pub fn create_pack(&self, name: Option<&str>, creator: &str, creator_id: Uuid) -> Option<StickerPack> {
        let pack;
        {
            let mut index = self.data.lock().unwrap();
            if index.packs.len() >= limits::MAX_PACKS {
                return None;
            }
            let clean = clean_pack_name(name);
            pack = StickerPack {
                id: Uuid::new_v4(),
                name: if clean.is_empty() { "Minhas figurinhas".into() } else { clean },
                created: (self.now)(),
                creator: text::clean_name(Some(creator)),
                creator_id,
                ..StickerPack::default()
            };
            index.packs.push(pack.clone());
            self.save(&mut index);
        }
        self.changed();
        Some(pack)
    }

    pub fn rename_pack(&self, pack_id: Uuid, name: Option<&str>) -> bool {
        self.change(|index| {
            let clean = clean_pack_name(name);
            match index.packs.iter_mut().find(|p| p.id == pack_id) {
                Some(pack) if !clean.is_empty() => {
                    pack.name = clean;
                    true
                }
                _ => false,
            }
        })
    }

    /// Apaga o pacote (as figurinhas dele que não estão em outro lugar somem também).
    pub fn delete_pack(&self, pack_id: Uuid) -> bool {
        self.change(|index| {
            let before = index.packs.len();
            index.packs.retain(|p| p.id != pack_id);
            index.packs.len() < before
        })
    }

    pub fn add_to_pack(&self, pack_id: Uuid, sticker_id: &str) -> bool {
        self.change(|index| {
            let known = info(index, sticker_id).is_some();
            match index.packs.iter_mut().find(|p| p.id == pack_id) {
                Some(pack) if known && !pack.stickers.iter().any(|s| s == sticker_id) && pack.stickers.len() < limits::MAX_STICKERS_PER_PACK => {
                    pack.stickers.push(sticker_id.to_string());
                    true
                }
                _ => false,
            }
        })
    }

    pub fn remove_from_pack(&self, pack_id: Uuid, sticker_id: &str) -> bool {
        self.change(|index| {
            let Some(pack) = index.packs.iter_mut().find(|p| p.id == pack_id) else { return false };
            remove_first(&mut pack.stickers, sticker_id)
        })
    }

    /// Muda a figurinha de lugar dentro do pacote (para organizar).
    pub fn move_sticker(&self, pack_id: Uuid, sticker_id: &str, index: i32) -> bool {
        self.change(|data| {
            let Some(pack) = data.packs.iter_mut().find(|p| p.id == pack_id) else { return false };
            let Some(from) = pack.stickers.iter().position(|s| s == sticker_id) else { return false };
            let to = index.clamp(0, pack.stickers.len() as i32 - 1) as usize;
            if from == to {
                return false;
            }
            let item = pack.stickers.remove(from);
            pack.stickers.insert(to, item);
            true
        })
    }

    /// Muda o pacote de lugar na lista.
    pub fn move_pack(&self, pack_id: Uuid, index: i32) -> bool {
        self.change(|data| {
            let Some(from) = data.packs.iter().position(|p| p.id == pack_id) else { return false };
            let to = index.clamp(0, data.packs.len() as i32 - 1) as usize;
            if from == to {
                return false;
            }
            let pack = data.packs.remove(from);
            data.packs.insert(to, pack);
            true
        })
    }

    pub fn set_cover(&self, pack_id: Uuid, sticker_id: &str) -> bool {
        self.change(|index| match index.packs.iter_mut().find(|p| p.id == pack_id) {
            Some(pack) if pack.stickers.iter().any(|s| s == sticker_id) && pack.cover.as_deref() != Some(sticker_id) => {
                pack.cover = Some(sticker_id.to_string());
                true
            }
            _ => false,
        })
    }

    pub fn rename(&self, sticker_id: &str, name: Option<&str>, tags: Option<&[String]>) -> bool {
        self.change(|index| {
            let Some(info) = index.stickers.iter_mut().find(|s| s.id == sticker_id) else { return false };
            info.name = sticker_clean_name(name);
            if let Some(tags) = tags {
                info.tags = clean_tags(tags.iter().map(|t| Some(t.as_str())));
            }
            true
        })
    }

    pub fn set_favorite(&self, sticker_id: &str, favorite: bool) -> bool {
        self.change(|index| {
            if info(index, sticker_id).is_none() {
                return false;
            }
            if !favorite {
                return remove_first(&mut index.favorites, sticker_id);
            }
            if index.favorites.iter().any(|f| f == sticker_id) {
                return false;
            }
            index.favorites.insert(0, sticker_id.to_string());
            index.favorites.truncate(limits::MAX_FAVORITES);
            true
        })
    }

    /// A figurinha foi usada agora: vai para o começo das recentes.
    pub fn mark_used(&self, sticker_id: &str) {
        self.change(|index| {
            if info(index, sticker_id).is_none() || index.recents.first().is_some_and(|r| r == sticker_id) {
                return false;
            }
            remove_first(&mut index.recents, sticker_id);
            index.recents.insert(0, sticker_id.to_string());
            index.recents.truncate(limits::MAX_RECENTS);
            true
        });
    }

    /// Apaga a figurinha de tudo (pacotes, favoritas e recentes) e o arquivo dela.
    pub fn delete(&self, sticker_id: &str) -> bool {
        self.change(|index| {
            if info(index, sticker_id).is_none() {
                return false;
            }
            for pack in &mut index.packs {
                remove_first(&mut pack.stickers, sticker_id);
            }
            remove_first(&mut index.favorites, sticker_id);
            remove_first(&mut index.recents, sticker_id);
            true
        })
    }

    // ───────────────────────── Arquivo de pacote (.sfpack) ─────────────────────────

    /// O pacote num arquivo .sfpack (um zip com "pack.json" e as figurinhas em "stickers/"), para mandar pelo chat ou
    /// guardar. Erro (com o texto para a pessoa) se o pacote não existir ou estiver vazio.
    pub fn export_pack(&self, pack_id: Uuid) -> Result<Vec<u8>, String> {
        let (pack, items) = {
            let index = self.data.lock().unwrap();
            let pack = index.packs.iter().find(|p| p.id == pack_id).cloned().ok_or("Esse pacote não existe mais.")?;
            let items: Vec<(StickerInfo, Vec<u8>)> = infos(&index, &pack.stickers).into_iter().filter_map(|info| self.read(&info.id).map(|data| (info, data))).collect();
            (pack, items)
        };
        if items.is_empty() {
            return Err("O pacote está vazio.".into());
        }
        pack_file::write(&pack, &items).map_err(|error| format!("O pacote não foi gravado: {error}"))
    }

    /// Importa um arquivo .sfpack (conferido: cada figurinha bate com o id e abre inteira; o resto é ignorado). Um pacote
    /// com o mesmo id de um que já existe ganha as figurinhas que faltam. Erro (com o texto para a pessoa) quando o
    /// arquivo não é um pacote do ScreenFlow ou já há pacotes demais.
    pub fn import_pack(&self, file: &[u8]) -> Result<StickerImportResult, String> {
        let read = pack_file::read(file)?;
        let (mut added, mut had, mut skipped) = (0, 0, read.skipped);
        let result;
        let merged;
        {
            let mut guard = self.data.lock().unwrap();
            let index = &mut *guard;
            let position = match index.packs.iter().position(|p| p.id == read.pack.id) {
                Some(position) => {
                    merged = true;
                    position
                }
                None => {
                    merged = false;
                    if index.packs.len() >= limits::MAX_PACKS {
                        return Err(format!("Você já tem {} pacotes. Apague algum para importar.", limits::MAX_PACKS));
                    }
                    index.packs.push(StickerPack {
                        id: read.pack.id,
                        name: read.pack.name.clone(),
                        created: read.pack.created,
                        creator: read.pack.creator.clone(),
                        creator_id: read.pack.creator_id,
                        imported: true,
                        ..StickerPack::default()
                    });
                    index.packs.len() - 1
                }
            };
            for (meta, data) in &read.stickers {
                if index.packs[position].stickers.contains(&meta.id) {
                    had += 1;
                    continue;
                }
                if index.packs[position].stickers.len() >= limits::MAX_STICKERS_PER_PACK || !self.write_sticker(&meta.id, data) {
                    skipped += 1;
                    continue;
                }
                let Some(sticker) = Sticker::try_read(data) else {
                    skipped += 1;
                    continue;
                };
                let at = match index.stickers.iter().position(|s| s.id == meta.id) {
                    Some(at) => {
                        had += 1;
                        at
                    }
                    None => {
                        index.stickers.push(StickerInfo {
                            id: meta.id.clone(),
                            name: meta.name.clone(),
                            tags: meta.tags.clone(),
                            added: (self.now)(),
                            ..StickerInfo::default()
                        });
                        added += 1;
                        index.stickers.len() - 1
                    }
                };
                let info = &mut index.stickers[at];
                info.size = data.len() as i32;
                info.width = sticker.width;
                info.height = sticker.height;
                info.animated = sticker.is_animated();
                info.audio_ms = sticker.audio_ms();
                index.packs[position].stickers.push(meta.id.clone());
            }
            let pack = &mut index.packs[position];
            if let Some(cover) = &read.pack.cover
                && pack.stickers.contains(cover)
                && pack.cover.is_none()
            {
                pack.cover = Some(cover.clone());
            }
            self.save(index);
            result = index.packs[position].clone();
        }
        self.changed();
        Ok(StickerImportResult { pack: result, added, already_had: had, skipped, merged })
    }

    // ───────────────────────── Por dentro ─────────────────────────

    fn path_of(&self, id: &str) -> PathBuf {
        self.stickers.join(format!("{id}{FILE_EXTENSION}"))
    }

    fn write_sticker(&self, id: &str, data: &[u8]) -> bool {
        let path = self.path_of(id);
        if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == data.len() as u64) {
            return true;
        }
        let temp = PathBuf::from(format!("{}.tmp", path.display()));
        match fs::write(&temp, data).and_then(|_| fs::rename(&temp, &path)) {
            Ok(()) => true,
            Err(error) => {
                log::warn(&format!("Não deu para guardar a figurinha: {error}"));
                false
            }
        }
    }

    fn change(&self, change: impl FnOnce(&mut Index) -> bool) -> bool {
        {
            let mut index = self.data.lock().unwrap();
            if !change(&mut index) {
                return false;
            }
            self.save(&mut index);
        }
        self.changed();
        true
    }

    /// Tira o que não está em lugar nenhum (e o arquivo) e grava a lista.
    fn save(&self, index: &mut Index) {
        let used: HashSet<&String> = index.packs.iter().flat_map(|p| p.stickers.iter()).chain(index.favorites.iter()).chain(index.recents.iter()).collect();
        let orphans: Vec<String> = index.stickers.iter().filter(|s| !used.contains(&s.id)).map(|s| s.id.clone()).collect();
        for orphan in &orphans {
            if let Some(at) = index.stickers.iter().position(|s| &s.id == orphan) {
                index.stickers.remove(at);
            }
            let path = self.path_of(orphan);
            if let Err(error) = fs::remove_file(&path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                log::debug(&format!("Figurinha sem uso não apagada: {error}"));
            }
        }
        for pack in &mut index.packs {
            if pack.cover.as_ref().is_some_and(|cover| !pack.stickers.contains(cover)) {
                pack.cover = None;
            }
        }
        let temp = PathBuf::from(format!("{}.tmp", self.index.display()));
        if let Err(error) = fs::write(&temp, format!("\u{FEFF}{}", index_json(index))).and_then(|_| fs::rename(&temp, &self.index)) {
            log::warn(&format!("Não deu para gravar a lista de figurinhas: {error}"));
        }
    }

    fn load(&self) -> Index {
        let empty = Index { version: INDEX_VERSION, ..Index::default() };
        if !self.index.is_file() {
            return empty;
        }
        let parsed = fs::read(&self.index)
            .map_err(|error| error.to_string())
            .and_then(|bytes| parse_index(&bytes).map_err(|_| "o arquivo não está no formato esperado".to_string()));
        match parsed {
            Ok(Some(index)) => self.clean(index),
            Ok(None) => empty,
            Err(reason) => {
                log::warn(&format!("A lista de figurinhas não abriu ({reason}); começando uma nova (a antiga fica como .bad)."));
                if let Err(error) = fs::copy(&self.index, format!("{}.bad", self.index.display())) {
                    log::debug(&error.to_string());
                }
                empty
            }
        }
    }

    /// Confere o que veio do disco: ids válidos, sem repetir, e só o que tem arquivo.
    fn clean(&self, data: Index) -> Index {
        let mut clean = Index { version: INDEX_VERSION, ..Index::default() };
        let mut seen: HashSet<String> = HashSet::new();
        for mut info in data.stickers {
            if !blob::is_valid_id(Some(&info.id)) || seen.contains(&info.id) || !self.path_of(&info.id).is_file() {
                continue;
            }
            seen.insert(info.id.clone());
            info.name = sticker_clean_name(Some(&info.name));
            info.tags = clean_tags(info.tags.iter().map(|t| Some(t.as_str())));
            clean.stickers.push(info);
        }
        let mut packs = HashSet::new();
        for mut pack in data.packs {
            if pack.id.is_nil() || !packs.insert(pack.id) || clean.packs.len() >= limits::MAX_PACKS {
                continue;
            }
            let name = clean_pack_name(Some(&pack.name));
            pack.name = if name.is_empty() { "Figurinhas".into() } else { name };
            pack.creator = text::clean_name(Some(&pack.creator));
            pack.stickers = distinct_known(&pack.stickers, &seen, limits::MAX_STICKERS_PER_PACK);
            clean.packs.push(pack);
        }
        clean.favorites = distinct_known(&data.favorites, &seen, limits::MAX_FAVORITES);
        clean.recents = distinct_known(&data.recents, &seen, limits::MAX_RECENTS);
        clean
    }
}

fn info<'a>(index: &'a Index, id: &str) -> Option<&'a StickerInfo> {
    index.stickers.iter().find(|s| s.id == id)
}

fn infos(index: &Index, ids: &[String]) -> Vec<StickerInfo> {
    ids.iter().filter_map(|id| info(index, id).cloned()).collect()
}

fn remove_first(list: &mut Vec<String>, item: &str) -> bool {
    match list.iter().position(|s| s == item) {
        Some(at) => {
            list.remove(at);
            true
        }
        None => false,
    }
}

/// Os ids que existem, sem repetir, até `max` (a ordem fica).
fn distinct_known(list: &[String], known: &HashSet<String>, max: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    list.iter().filter(|id| known.contains(*id) && seen.insert(id.as_str())).take(max).cloned().collect()
}

/// O nome do pacote: limpo como o da figurinha e com até 40 letras.
pub fn clean_pack_name(name: Option<&str>) -> String {
    let clean = sticker_clean_name(name);
    if text::utf16_len(&clean) <= limits::MAX_PACK_NAME_LENGTH {
        return clean;
    }
    text::trim_end(&text::cut_utf16(&clean, limits::MAX_PACK_NAME_LENGTH)).to_string()
}

/// As etiquetas: limpas, em minúsculas, com até 24 letras, sem repetir e no máximo 8.
pub fn clean_tags<'a>(tags: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.into_iter()
        .map(|t| text::lower_invariant(&sticker_clean_name(t)))
        .map(|t| if text::utf16_len(&t) > limits::MAX_TAG_LENGTH { text::trim_end(&text::cut_utf16(&t, limits::MAX_TAG_LENGTH)).to_string() } else { t })
        .filter(|t| !t.is_empty() && seen.insert(t.clone()))
        .take(limits::MAX_TAGS)
        .collect()
}

/// Minúsculas sem acentos, para procurar.
pub fn fold(text_in: Option<&str>) -> String {
    if text::is_null_or_white_space(text_in) {
        return String::new();
    }
    let mut builder = String::new();
    for c in text_in.unwrap_or_default().nfd() {
        // O C# olha unidade por unidade UTF-16: as metades de um caractere fora do plano básico ficam como estão.
        if text::is_supplementary(c) {
            builder.push(c);
        } else if get_general_category(c) != GeneralCategory::NonspacingMark {
            if text::is_white_space(c) {
                builder.push(' ');
            } else {
                builder.push_str(&text::lower_invariant(c.encode_utf8(&mut [0; 4])));
            }
        }
    }
    let composed: String = builder.nfc().collect();
    text::trim(&composed).to_string()
}

// ───────────────────────── A lista em JSON ─────────────────────────

fn guid_text(id: Uuid) -> String {
    id.hyphenated().to_string()
}

fn index_json(index: &Index) -> String {
    let mut w = IndentedWriter::new();
    w.open('{');
    w.raw("version", &index.version.to_string());
    w.key("stickers");
    w.open('[');
    for info in &index.stickers {
        w.item();
        w.open('{');
        w.text("id", Some(&info.id));
        w.text("name", Some(&info.name));
        w.strings("tags", &info.tags);
        w.raw("size", &info.size.to_string());
        w.raw("width", &info.width.to_string());
        w.raw("height", &info.height.to_string());
        w.bool("animated", info.animated);
        w.raw("audioMs", &info.audio_ms.to_string());
        w.bool("mine", info.mine);
        w.text("added", Some(&info.added.to_json()));
        w.close('}');
    }
    w.close(']');
    w.key("packs");
    w.open('[');
    for pack in &index.packs {
        w.item();
        w.open('{');
        w.text("id", Some(&guid_text(pack.id)));
        w.text("name", Some(&pack.name));
        if let Some(cover) = &pack.cover {
            w.text("cover", Some(cover));
        }
        w.text("created", Some(&pack.created.to_json()));
        w.text("creator", Some(&pack.creator));
        w.text("creatorId", Some(&guid_text(pack.creator_id)));
        w.bool("imported", pack.imported);
        w.strings("stickers", &pack.stickers);
        w.close('}');
    }
    w.close(']');
    w.strings("favorites", &index.favorites);
    w.strings("recents", &index.recents);
    w.close('}');
    w.finish()
}

/// Uma hora como o `System.Text.Json` lê um `DateTimeOffset`: faltando vale o mínimo; nula ou fora do formato invalida.
fn time_field(object: &Map<String, Value>, key: &str) -> Read<NetTime> {
    match object.get(key) {
        None => Ok(NetTime::MIN),
        Some(Value::String(s)) => NetTime::parse_json(s).ok_or(Bad),
        _ => Err(Bad),
    }
}

/// Uma lista: faltando ou nula vale nada; cada item é lido por `item`.
fn list_field<T>(object: &Map<String, Value>, key: &str, mut item: impl FnMut(&Value) -> Read<T>) -> Read<Option<Vec<T>>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => values.iter().map(&mut item).collect::<Read<Vec<T>>>().map(Some),
        _ => Err(Bad),
    }
}

fn string_item(value: &Value) -> Read<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(Bad),
    }
}

/// Um objeto da lista (nulo vale nada).
fn object_item<T>(value: &Value, read: impl FnOnce(&Map<String, Value>) -> Read<T>) -> Read<Option<T>> {
    match value {
        Value::Null => Ok(None),
        Value::Object(object) => read(object).map(Some),
        _ => Err(Bad),
    }
}

fn read_info(object: &Map<String, Value>) -> Read<StickerInfo> {
    Ok(StickerInfo {
        id: stj::string_field(object, "id")?.unwrap_or_default(),
        name: stj::string_field(object, "name")?.unwrap_or_default(),
        tags: list_field(object, "tags", string_item)?.unwrap_or_default().into_iter().map(Option::unwrap_or_default).collect(),
        size: stj::int_field(object, "size")?,
        width: stj::int_field(object, "width")?,
        height: stj::int_field(object, "height")?,
        animated: stj::bool_field(object, "animated")?,
        audio_ms: stj::int_field(object, "audioMs")?,
        mine: stj::bool_field(object, "mine")?,
        added: time_field(object, "added")?,
    })
}

fn read_pack(object: &Map<String, Value>) -> Read<StickerPack> {
    Ok(StickerPack {
        id: stj::guid_field(object, "id")?,
        name: stj::string_field(object, "name")?.unwrap_or_default(),
        cover: stj::string_field(object, "cover")?,
        created: time_field(object, "created")?,
        creator: stj::string_field(object, "creator")?.unwrap_or_default(),
        creator_id: stj::guid_field(object, "creatorId")?,
        imported: stj::bool_field(object, "imported")?,
        // Um id nulo na lista não existe em lugar nenhum: some na limpeza.
        stickers: list_field(object, "stickers", string_item)?.unwrap_or_default().into_iter().map(Option::unwrap_or_default).collect(),
    })
}

/// Lê a lista como o `System.Text.Json` lê a classe do C#. `Ok(None)` para o JSON `null`; erro se algo vier com o tipo
/// errado (o C# perde a lista inteira nesse caso, guardando a antiga como .bad).
fn parse_index(bytes: &[u8]) -> Read<Option<Index>> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Bad)?;
    let object = match &value {
        Value::Null => return Ok(None),
        Value::Object(object) => object,
        _ => return Err(Bad),
    };
    let stickers = list_field(object, "stickers", |v| object_item(v, read_info))?.unwrap_or_default().into_iter().flatten().collect();
    let packs = list_field(object, "packs", |v| object_item(v, read_pack))?.unwrap_or_default().into_iter().flatten().collect();
    let ids = |key: &str| -> Read<Vec<String>> { Ok(list_field(object, key, string_item)?.unwrap_or_default().into_iter().map(Option::unwrap_or_default).collect()) };
    Ok(Some(Index { version: stj::int_field(object, "version")?, stickers, packs, favorites: ids("favorites")?, recents: ids("recents")? }))
}

/// (1.5.0) O arquivo de pacote de figurinhas (.sfpack): um zip com "pack.json" e "stickers/<id>.sfst". Ao ler, nada é
/// extraído para o disco: cada parte é lida para a memória com limite de tamanho, e cada figurinha precisa bater com o
/// id e abrir inteira.
pub mod pack_file {
    use super::*;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipArchive, ZipWriter};

    pub const FORMAT: &str = "screenflow-figurinhas";
    pub const VERSION: i32 = 1;
    pub const MAX_FILE_BYTES: u64 = 300 * 1024 * 1024;
    pub const MAX_ENTRIES: usize = 1000;
    pub const MAX_MANIFEST_BYTES: usize = 512 * 1024;
    const MANIFEST_NAME: &str = "pack.json";
    const STICKERS_PREFIX: &str = "stickers/";

    /// Uma figurinha lida de um arquivo de pacote.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct StickerPackItem {
        pub id: String,
        pub name: String,
        pub tags: Vec<String>,
    }

    /// O que veio num arquivo de pacote (já conferido).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct StickerPackContents {
        pub pack: StickerPack,
        pub stickers: Vec<(StickerPackItem, Vec<u8>)>,
        pub skipped: usize,
    }

    /// Uma data que cabe no zip (de 1980 a 2107), como o relógio dela mostra (o zip não guarda o fuso).
    fn zip_stamp(created: NetTime) -> zip::DateTime {
        let year = NetTime { offset_minutes: 0, ..created }.to_json()[..4].parse::<i32>().unwrap_or(0);
        let fallback = zip::DateTime::from_date_and_time(1981, 1, 1, 0, 0, 0).unwrap_or_default();
        if !(1981..=2106).contains(&year) {
            return fallback;
        }
        let local = NetTime { utc_ticks: created.utc_ticks + created.offset_minutes as i64 * 600_000_000, offset_minutes: 0 }.to_json();
        let field = |range: std::ops::Range<usize>| local.get(range).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
        zip::DateTime::from_date_and_time(field(0..4), field(5..7) as u8, field(8..10) as u8, field(11..13) as u8, field(14..16) as u8, field(17..19) as u8)
            .unwrap_or(fallback)
    }

    fn manifest_json(pack: &StickerPack, stickers: &[(StickerInfo, Vec<u8>)]) -> String {
        let mut w = IndentedWriter::new();
        w.open('{');
        w.text("format", Some(FORMAT));
        w.raw("version", &VERSION.to_string());
        w.text("id", Some(&guid_text(pack.id)));
        w.text("name", Some(&pack.name));
        w.text("creator", Some(&pack.creator));
        if !pack.creator_id.is_nil() {
            w.text("creatorId", Some(&guid_text(pack.creator_id)));
        }
        w.text("created", Some(&pack.created.to_json()));
        if let Some(cover) = pack.cover_id() {
            w.text("cover", Some(cover));
        }
        w.key("stickers");
        w.open('[');
        for (info, _) in stickers {
            w.item();
            w.open('{');
            w.text("id", Some(&info.id));
            w.text("name", Some(&info.name));
            if !info.tags.is_empty() {
                w.strings("tags", &info.tags);
            }
            w.close('}');
        }
        w.close(']');
        w.close('}');
        w.finish()
    }

    /// Monta o zip: o "pack.json" comprimido e as figurinhas sem comprimir de novo (já vão em JPEG, PNG e Opus). A data
    /// de cada parte é a de criação do pacote: o mesmo pacote dá sempre o mesmo arquivo.
    pub fn write(pack: &StickerPack, stickers: &[(StickerInfo, Vec<u8>)]) -> zip::result::ZipResult<Vec<u8>> {
        let stamp = zip_stamp(pack.created);
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let compressed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).last_modified_time(stamp);
        zip.start_file(MANIFEST_NAME, compressed)?;
        zip.write_all(manifest_json(pack, stickers).as_bytes())?;
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored).last_modified_time(stamp);
        for (info, data) in stickers {
            zip.start_file(format!("{STICKERS_PREFIX}{}{FILE_EXTENSION}", info.id), stored)?;
            zip.write_all(data)?;
        }
        Ok(zip.finish()?.into_inner())
    }

    /// Lê a parte do zip para a memória, parando em `max` bytes (nada se passar ou se a parte não abrir).
    fn read_bounded<R: std::io::Read + std::io::Seek>(zip: &mut ZipArchive<R>, index: usize, max: usize) -> Option<Vec<u8>> {
        let entry = zip.by_index(index).ok()?;
        if entry.size() > max as u64 {
            return None;
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry.take(max as u64 + 1).read_to_end(&mut data).ok()?;
        (data.len() <= max).then_some(data)
    }

    struct ManifestSticker {
        id: Option<String>,
        name: Option<String>,
        tags: Option<Vec<Option<String>>>,
    }

    struct Manifest {
        format: Option<String>,
        version: i32,
        id: Uuid,
        name: Option<String>,
        creator: Option<String>,
        creator_id: Option<Uuid>,
        created: NetTime,
        cover: Option<String>,
        stickers: Option<Vec<Option<ManifestSticker>>>,
    }

    fn read_manifest(bytes: &[u8]) -> Read<Option<Manifest>> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Bad)?;
        let object = match &value {
            Value::Null => return Ok(None),
            Value::Object(object) => object,
            _ => return Err(Bad),
        };
        let creator_id = match object.get("creatorId") {
            None | Some(Value::Null) => None,
            Some(_) => Some(stj::guid_field(object, "creatorId")?),
        };
        let stickers = list_field(object, "stickers", |v| {
            object_item(v, |item| {
                Ok(ManifestSticker {
                    id: stj::string_field(item, "id")?,
                    name: stj::string_field(item, "name")?,
                    tags: list_field(item, "tags", string_item)?,
                })
            })
        })?;
        Ok(Some(Manifest {
            format: stj::string_field(object, "format")?,
            version: stj::int_field(object, "version")?,
            id: stj::guid_field(object, "id")?,
            name: stj::string_field(object, "name")?,
            creator: stj::string_field(object, "creator")?,
            creator_id,
            created: time_field(object, "created")?,
            cover: stj::string_field(object, "cover")?,
            stickers,
        }))
    }

    /// Lê e confere o pacote. Erro (com o texto para a pessoa) quando não é um pacote do ScreenFlow.
    pub fn read(file: &[u8]) -> Result<StickerPackContents, String> {
        if file.len() as u64 > MAX_FILE_BYTES {
            return Err("O arquivo de pacote é grande demais.".into());
        }
        let not_pack = "Esse arquivo não é um pacote de figurinhas do ScreenFlow.";
        let mut zip = ZipArchive::new(Cursor::new(file)).map_err(|_| not_pack.to_string())?;
        if zip.len() > MAX_ENTRIES {
            return Err("O pacote tem arquivos demais.".into());
        }
        let names: Vec<String> = (0..zip.len()).map(|i| zip.name_for_index(i).unwrap_or_default().to_string()).collect();
        let manifest_index = names
            .iter()
            .position(|n| n == MANIFEST_NAME)
            .ok_or_else(|| "Esse arquivo não é um pacote de figurinhas do ScreenFlow (falta o pack.json).".to_string())?;
        let bytes = read_bounded(&mut zip, manifest_index, MAX_MANIFEST_BYTES).ok_or("O pack.json é grande demais.")?;
        let manifest = match read_manifest(&bytes) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return Err("O pack.json está vazio.".into()),
            Err(Bad) => return Err("O pack.json não abriu.".into()),
        };
        if manifest.format.as_deref() != Some(FORMAT) || !(1..=VERSION).contains(&manifest.version) {
            return Err("Esse pacote é de um formato que esta versão não conhece.".into());
        }
        if manifest.id.is_nil() {
            return Err("O pacote não tem um id.".into());
        }

        let mut entries: HashMap<&str, usize> = HashMap::new();
        for (i, name) in names.iter().enumerate() {
            if let Some(id) = name.strip_prefix(STICKERS_PREFIX).and_then(|rest| rest.strip_suffix(FILE_EXTENSION)) {
                entries.entry(id).or_insert(i);
            }
        }
        let mut stickers: Vec<(StickerPackItem, Vec<u8>)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut skipped = 0;
        for item in manifest.stickers.unwrap_or_default() {
            if stickers.len() >= limits::MAX_STICKERS_PER_PACK {
                skipped += 1;
                continue;
            }
            let Some(item) = item else {
                skipped += 1;
                continue;
            };
            let entry = match &item.id {
                Some(id) if blob::is_valid_id(Some(id)) && seen.insert(id.clone()) => entries.get(id.as_str()).copied(),
                _ => None,
            };
            let Some(entry) = entry else {
                skipped += 1;
                continue;
            };
            let id = item.id.unwrap_or_default();
            match read_bounded(&mut zip, entry, sticker::MAX_BYTES) {
                Some(data) if blob::id_of(&data) == id && Sticker::try_read(&data).is_some() => {
                    let tags = clean_tags(item.tags.iter().flatten().map(|t| t.as_deref()));
                    stickers.push((StickerPackItem { id, name: sticker_clean_name(item.name.as_deref()), tags }, data));
                }
                _ => skipped += 1,
            }
        }
        if stickers.is_empty() {
            return Err("O pacote não tem nenhuma figurinha que abra.".into());
        }
        let name = clean_pack_name(manifest.name.as_deref());
        let pack = StickerPack {
            id: manifest.id,
            name: if name.is_empty() { "Figurinhas importadas".into() } else { name },
            creator: text::clean_name(Some(manifest.creator.as_deref().unwrap_or_default())),
            creator_id: manifest.creator_id.unwrap_or_default(),
            created: manifest.created,
            cover: manifest.cover.filter(|cover| seen.contains(cover)),
            imported: true,
            stickers: stickers.iter().map(|(meta, _)| meta.id.clone()).collect(),
        };
        Ok(StickerPackContents { pack, stickers, skipped })
    }
}
