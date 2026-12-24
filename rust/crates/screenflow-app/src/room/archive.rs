//! O chat guardado numa pasta (a do Google Drive ou outra): abre e fecha conforme as configurações, volta com as últimas
//! conversas e grava o que chega. Só a sala da rede vai para a pasta. A pasta é lida fora da thread da tela.

use super::service::{Event, Network, RoomService};
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_room::archive::ChatArchive;
use screenflow_room::blob_store::RoomBlobStore;
use screenflow_room::packet::RoomChatMessage;
use screenflow_room::{cloud_folders, log};
use screenflow_settings::settings::AppSettings;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Quantas conversas voltam da pasta.
const RECENT: usize = 200;
const CLOSE_WAIT: Duration = Duration::from_secs(3);
const NO_DRIVE: &str = "O Google Drive para computador não foi encontrado neste PC. Instale e entre na sua conta, ou escolha outra pasta.";

/// O que a thread que abre a pasta achou.
pub(super) enum Opened {
    /// É a pasta que já está aberta.
    Same,
    New(Arc<ChatArchive>, Vec<RoomChatMessage>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct Archive {
    /// O que está valendo: ligado e a pasta escolhida (nada: a do Google Drive).
    applied: Option<(bool, Option<String>)>,
    /// O número da última abertura: a resposta de uma anterior não conta.
    turn: u64,
    open: Option<Arc<ChatArchive>>,
    problem: Option<String>,
}

fn close(archive: Arc<ChatArchive>) {
    // Espera o que falta gravar, sem travar a tela.
    let _ = std::thread::Builder::new().name("fechar o chat guardado".into()).spawn(move || {
        archive.flush(CLOSE_WAIT);
        drop(archive);
    });
}

/// Guarda uma mensagem e o que vai junto dela, se já está neste PC.
fn keep(archive: &ChatArchive, blobs: Option<&RoomBlobStore>, stickers: &StickerLibrary, message: &RoomChatMessage) {
    let blob = |id: &str| blobs.and_then(|blobs| blobs.get(id)).map(|data| data.to_vec());
    archive.add(message, message.image.as_ref().and_then(|image| blob(&image.id)));
    if let Some(voice) = &message.voice
        && let Some(data) = blob(&voice.id)
    {
        archive.add_voice(&voice.id, data);
    }
    if let Some(sticker) = message.sticker.as_ref().filter(|sticker| sticker.key.is_none())
        && let Some(data) = blob(&sticker.id).or_else(|| stickers.read(&sticker.id))
    {
        archive.add_sticker(&sticker.id, data);
    }
}

/// Traz da pasta os arquivos das mensagens que não estão mais neste PC.
fn restore(archive: &ChatArchive, blobs: &RoomBlobStore, stickers: &StickerLibrary, message: &RoomChatMessage) {
    let put = |id: &str, data: Option<Vec<u8>>| {
        if let Some(data) = data {
            blobs.save(id, data);
        }
    };
    if let Some(image) = message.image.as_ref().filter(|image| !blobs.has(&image.id)) {
        put(&image.id, archive.read_image(&image.id));
    }
    if let Some(voice) = message.voice.as_ref().filter(|voice| !blobs.has(&voice.id)) {
        put(&voice.id, archive.read_voice(&voice.id));
    }
    if let Some(sticker) = message.sticker.as_ref().filter(|sticker| !blobs.has(&sticker.id) && !stickers.has(&sticker.id)) {
        put(&sticker.id, archive.read_sticker(&sticker.id));
    }
}

impl RoomService {
    /// A pasta em que o chat está sendo guardado.
    pub fn archive_folder(&self) -> Option<PathBuf> {
        self.archive.open.as_ref().map(|archive| archive.folder().to_path_buf())
    }

    /// Por que o chat não está sendo guardado.
    pub fn archive_problem(&self) -> Option<&str> {
        self.archive.problem.as_deref()
    }

    /// Abre ou fecha a pasta conforme as configurações (não faz nada se elas não mudaram).
    pub fn update_archive(&mut self, settings: &AppSettings) {
        let wanted = (settings.chat_archive_enabled, settings.chat_archive_folder.clone());
        if self.kit.network == Network::Off || self.archive.applied.as_ref() == Some(&wanted) {
            return;
        }
        self.archive.applied = Some(wanted.clone());
        self.archive.turn += 1;
        self.archive.problem = None;
        self.changed = true;
        let (enabled, folder) = wanted;
        if !enabled {
            if let Some(open) = self.archive.open.take() {
                close(open);
            }
            return;
        }
        let (turn, sender, wake) = (self.archive.turn, self.sender.clone(), self.wake.clone());
        let current = self.archive.open.as_ref().map(|open| open.root().to_path_buf());
        let (blobs, stickers) = (self.blobs.clone(), self.kit.stickers.clone());
        let open = move || {
            let Some(root) = folder.map(PathBuf::from).or_else(cloud_folders::find_google_drive_here) else { return Opened::Failed(NO_DRIVE.into()) };
            if current.as_ref() == Some(&root) {
                return Opened::Same;
            }
            match ChatArchive::new(root) {
                Ok(archive) => {
                    log::info(&format!("Chat guardado em {}.", archive.folder().display()));
                    let recent = archive.load_recent(RECENT);
                    if let Some(blobs) = &blobs {
                        recent.iter().for_each(|message| restore(&archive, blobs, &stickers, message));
                    }
                    Opened::New(Arc::new(archive), recent)
                }
                Err(error) => Opened::Failed(error.to_string()),
            }
        };
        let run = move || {
            if sender.send(Event::Archive(turn, open())).is_ok() {
                wake();
            }
        };
        if let Err(error) = std::thread::Builder::new().name("chat guardado".into()).spawn(run) {
            self.archive.problem = Some(error.to_string());
        }
    }

    pub(super) fn archive_opened(&mut self, settings: &AppSettings, turn: u64, opened: Opened) {
        if turn != self.archive.turn {
            return;
        }
        self.changed = true;
        match opened {
            Opened::Same => {}
            Opened::Failed(problem) => {
                self.archive.problem = Some(problem);
                if let Some(open) = self.archive.open.take() {
                    close(open);
                }
            }
            Opened::New(archive, recent) => {
                let (sender, wake) = (self.sender.clone(), self.wake.clone());
                archive.on_failure(move |error| {
                    if sender.send(Event::ArchiveFailed(turn, error.to_owned())).is_ok() {
                        wake();
                    }
                });
                if let Some(old) = self.archive.open.replace(archive.clone()) {
                    close(old);
                }
                self.network.show_history(settings, recent);
                self.photos_changed = true;
                // O que já estava na tela antes de a pasta abrir também vai para ela.
                let messages = self.network.kept_messages();
                let (blobs, stickers) = (self.blobs.clone(), self.kit.stickers.clone());
                let _ = std::thread::Builder::new()
                    .name("guardar as conversas".into())
                    .spawn(move || messages.iter().for_each(|message| keep(&archive, blobs.as_deref(), &stickers, message)));
            }
        }
    }

    /// Uma gravação falhou (a pasta sumiu, o Drive está fechado). Devolve se é da pasta em uso.
    pub(super) fn archive_failed(&mut self, turn: u64, error: &str) -> bool {
        let current = turn == self.archive.turn && self.archive.open.is_some();
        if current {
            self.archive.problem = Some(format!("O chat não foi gravado na pasta: {error}"));
            self.changed = true;
        }
        current
    }

    pub(super) fn archive_message(&self, message: &RoomChatMessage) {
        if let Some(archive) = &self.archive.open {
            keep(archive, self.blobs.as_deref(), &self.kit.stickers, message);
        }
    }

    pub(super) fn archive_edit(&self, message: &RoomChatMessage) {
        if let Some(archive) = &self.archive.open {
            archive.edit(message);
        }
    }

    pub(super) fn archive_deletion(&self, author: uuid::Uuid, id: u64) {
        if let Some(archive) = &self.archive.open {
            let time = self.network.find_message(author, id).map_or_else(|| screenflow_room::net_time::NetTime::now().to_unix_ms(), |message| message.time_ms);
            archive.delete(author, id, time);
        }
    }

    /// Chegou o arquivo de uma mensagem que já está guardada.
    pub(super) fn archive_blob(&self, id: &str) {
        let Some(archive) = &self.archive.open else { return };
        let Some(data) = self.blob(id) else { return };
        for message in self.network.messages() {
            if message.image.as_ref().is_some_and(|image| image.id == id) {
                return archive.add_image(id, data.to_vec());
            }
            if message.voice.as_ref().is_some_and(|voice| voice.id == id) {
                return archive.add_voice(id, data.to_vec());
            }
            if message.sticker.as_ref().is_some_and(|sticker| sticker.id == id && sticker.key.is_none()) {
                return archive.add_sticker(id, data.to_vec());
            }
        }
    }

    pub(super) fn close_archive(&mut self) {
        self.archive.turn += 1;
        self.archive.applied = None;
        if let Some(open) = self.archive.open.take() {
            open.flush(CLOSE_WAIT);
        }
    }
}
