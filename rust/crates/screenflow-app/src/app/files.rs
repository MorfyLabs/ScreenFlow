//! Os arquivos do chat neste PC (`FileService`): prepara o que você anexa (SHA-256 e prévia), entrega a quem tem a
//! mensagem e baixa o que os outros mandaram, na pasta que você escolhe, até 3 ao mesmo tempo, retomando de onde parou.
//! Nada que chega é aberto sozinho.

use super::App;
use super::Command;
use super::jobs::Post;
use super::menus::MenuRows;
use crate::desk::{FileDialog, Filter};
use crate::model::{FileCard, PendingRow};
use crate::pages::chat::FileAct;
use crate::pictures::{self, Prepared};
use crate::platform::VideoPreview;
use crate::room::direct::Routes;
use crate::ui::dialog::Dialog;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_net::local_networks::{LocalNetworkAddress, NetworkKind};
use screenflow_room::attachments::ChatFile;
use screenflow_room::attachments::transfer::MAX_FILE_BYTES;
use screenflow_room::file_download::{FileDownload, FileDownloadState, FileDownloadStatus};
use screenflow_room::file_server::{FileTransferServer, FileUploadProgress};
use screenflow_room::file_shares::{FileReceipts, FileShareRegistry, hash_file, ticks_of};
use screenflow_room::files::{self, ChatFileKind};
use screenflow_room::log;
use screenflow_room::net_time::NetTime;
use screenflow_room::notifications::{NotificationKind, NotificationRecord};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

pub(super) const MAX_FILES_PER_SEND: usize = 10;
const MAX_PARALLEL: usize = 3;
/// Um download parado há mais tempo que isso é apagado.
const PARTIAL_LIFETIME: Duration = Duration::from_secs(14 * 24 * 3600);
/// A maior imagem que ganha prévia.
const MAX_PREVIEW_BYTES: i64 = 100 * 1024 * 1024;
const NOT_WORKING: &str = "Os arquivos do chat não estão funcionando neste PC.";

// ───────────────────────── Os que vão ─────────────────────────

/// Um arquivo escolhido para mandar, em cima da caixa de escrever.
pub(super) struct PendingFile {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    size: i64,
    written: Option<SystemTime>,
    pub kind: ChatFileKind,
    /// Quanto já foi conferido, em milésimos.
    progress: Arc<AtomicU32>,
    hash: Option<[u8; 32]>,
    pub preview: Option<Prepared>,
    pub duration: i32,
    pub error: Option<String>,
}

impl PendingFile {
    /// Um arquivo que já está neste PC, conferido e pronto para mandar (encaminhar). Demora: fora da tela.
    pub fn ready_from(path: &Path, name: &str, video: Option<VideoPreview>) -> Result<PendingFile, String> {
        let (size, written) = facts(path).ok_or("O arquivo não existe mais.")?;
        let name = files::clean(Some(name));
        let kind = files::kind_of(&name);
        let ready = prepare(path, (size, written), kind, &AtomicU32::new(0), video)?;
        let (hash, preview, duration) = (Some(ready.hash), ready.preview, ready.duration);
        Ok(PendingFile { id: 0, path: path.to_owned(), name, size, written, kind, progress: Arc::default(), hash, preview, duration, error: None })
    }

    pub fn is_ready(&self) -> bool {
        self.hash.is_some() && self.error.is_none()
    }

    pub fn is_preparing(&self) -> bool {
        self.hash.is_none() && self.error.is_none()
    }

    /// O nome da prévia entre as imagens da tela.
    pub fn picture(&self) -> String {
        format!("anexo:{}", self.id)
    }

    pub fn row(&self) -> PendingRow {
        let dangerous = files::is_dangerous(&self.name);
        let size = files::size_text(self.size);
        let progress = self.progress.load(Ordering::Relaxed) as f32 / 1000.0;
        PendingRow {
            id: self.id,
            name: self.name.clone(),
            glyph: glyph_for(self.kind, &self.name),
            status: match &self.error {
                Some(error) => error.clone(),
                None if self.is_ready() && dangerous => format!("{size} · pode rodar programas"),
                None if self.is_ready() => size,
                None => format!("{size} · conferindo {:.0}%", progress * 100.0),
            },
            warning: self.error.is_some() || dangerous,
            progress: self.is_preparing().then_some(progress),
            picture: self.preview.is_some().then(|| self.picture()),
        }
    }
}

/// O que sai da preparação de um arquivo.
struct Prepared3 {
    hash: [u8; 32],
    preview: Option<Prepared>,
    duration: i32,
}

fn prepare(path: &Path, (size, written): (i64, Option<SystemTime>), kind: ChatFileKind, progress: &AtomicU32, video: Option<VideoPreview>) -> Result<Prepared3, String> {
    let hash = hash_file(path, |done| progress.store((done * 1000.0) as u32, Ordering::Relaxed)).map_err(|e| format!("Não deu para ler o arquivo: {e}"))?;
    if facts(path) != Some((size, written)) {
        return Err("O arquivo mudou enquanto era preparado. Tire e anexe de novo.".into());
    }
    let (preview, duration) = match kind {
        ChatFileKind::Image if size <= MAX_PREVIEW_BYTES => (pictures::load_file(path).ok(), 0),
        ChatFileKind::Video => video.map_or((None, 0), |video| {
            let (frame, duration) = video(path);
            (frame.map(Into::into), duration)
        }),
        _ => (None, 0),
    };
    Ok(Prepared3 { hash, preview: preview.and_then(|image| pictures::make_chat_image(&image).ok()), duration: duration.clamp(0, 7 * 24 * 3600) })
}

/// O tamanho e a data de um arquivo.
fn facts(path: &Path) -> Option<(i64, Option<SystemTime>)> {
    let data = std::fs::metadata(path).ok()?;
    Some((data.len() as i64, data.modified().ok()))
}

// ───────────────────────── Os das mensagens ─────────────────────────

/// Um arquivo de uma mensagem (o mesmo para todas as mensagens com ele).
struct Item {
    file: ChatFile,
    author: Uuid,
    author_name: String,
    mine: bool,
    status: Option<FileDownloadStatus>,
    /// Onde ficou o que você baixou, e onde está o que você mandou.
    saved: Option<String>,
    shared: Option<String>,
    upload: Option<String>,
    stopped: bool,
}

impl Item {
    fn state(&self) -> Option<FileDownloadState> {
        self.status.as_ref().map(|status| status.state)
    }

    fn saved_here(&self) -> Option<&str> {
        self.saved.as_deref().filter(|path| self.state() == Some(FileDownloadState::Completed) && Path::new(path).is_file())
    }

    /// Onde o arquivo está neste PC: baixado e conferido, ou o seu.
    fn local(&self) -> Option<&str> {
        self.saved_here().or(self.shared.as_deref().filter(|path| self.mine && Path::new(path).is_file()))
    }

    fn state_text(&self, saved_here: bool) -> String {
        let name = &self.author_name;
        if self.mine {
            if self.stopped {
                return "Você parou de compartilhar este arquivo.".into();
            }
            let resting = "Fica no seu PC: quem está na conversa baixa direto daqui enquanto o ScreenFlow estiver aberto.";
            return self.upload.clone().unwrap_or_else(|| resting.into());
        }
        let Some(status) = &self.status else {
            return format!("Fica no PC de {name}: baixe enquanto ele estiver com o ScreenFlow aberto.");
        };
        match status.state {
            FileDownloadState::Waiting => "Na fila (até 3 downloads ao mesmo tempo).".into(),
            FileDownloadState::Connecting => format!("Conectando ao PC de {name}…"),
            FileDownloadState::Downloading => {
                let of = if crate::i18n::english() { "of" } else { "de" };
                let mut line = format!("{} {of} {}", files::size_text(status.received), self.file.size_text());
                if status.bytes_per_second > 1.0 {
                    let left = ((self.file.size - status.received) as f64 / status.bytes_per_second).ceil() as i32;
                    let (speed, left) = (files::speed_text(status.bytes_per_second), duration_text(left));
                    line += &if crate::i18n::english() { format!(" · {speed} · {left} left") } else { format!(" · {speed} · falta {left}") };
                }
                line
            }
            FileDownloadState::Verifying => "Conferindo o arquivo (SHA-256)…".into(),
            FileDownloadState::Completed if saved_here => {
                let folder = self.saved.as_deref().and_then(|path| Path::new(path).parent()).map(|p| p.to_string_lossy().into_owned());
                format!("Baixado e conferido · {}", folder.unwrap_or_default())
            }
            FileDownloadState::Completed => "Baixado, mas o arquivo não está mais na pasta.".into(),
            FileDownloadState::Paused => status.error.clone().unwrap_or_else(|| format!("Pausado em {:.0}% · clique em continuar", self.fraction() * 100.0)),
            FileDownloadState::Failed => status.error.clone().unwrap_or_else(|| "O download parou.".into()),
            FileDownloadState::Canceled => "Download cancelado.".into(),
        }
    }

    fn fraction(&self) -> f32 {
        self.status.as_ref().map_or(0.0, |status| (status.received as f64 / self.file.size.max(1) as f64) as f32)
    }

    /// Passa para o cartão da mensagem o estado de agora.
    fn fill(&self, card: &mut FileCard) {
        use FileDownloadState::*;
        let state = self.state();
        let saved = self.saved_here();
        let local = self.local();
        card.state_text = self.state_text(saved.is_some());
        card.state_warning = state == Some(Failed) || (state == Some(Paused) && self.status.as_ref().is_some_and(|s| s.error.is_some()));
        card.progress = matches!(state, Some(Connecting | Downloading | Verifying | Paused)).then(|| self.fraction());
        card.verified = state == Some(Completed);
        card.can_download = !self.mine && (matches!(state, None | Some(Failed | Canceled)) || (state == Some(Completed) && saved.is_none()));
        card.can_pause = matches!(state, Some(Connecting | Downloading | Waiting));
        card.can_resume = state == Some(Paused);
        card.can_cancel = matches!(state, Some(Connecting | Downloading | Paused | Waiting));
        // O nome salvo também conta: na hora de salvar dá para trocar a extensão ("foto.png" salvo como "foto.bat").
        card.can_open = saved.is_some_and(|path| !files::is_dangerous(path)) && !self.file.is_dangerous();
        card.can_show = local.is_some();
        card.can_stop = self.mine && !self.stopped && self.shared.is_some();
        card.can_import = card.pack && local.is_some();
    }
}

/// "45 s", "3:25", "1 h 05 min".
pub(crate) fn duration_text(seconds: i32) -> String {
    match seconds {
        ..60 => format!("{} s", seconds.max(1)),
        60..3600 => format!("{}:{:02}", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} min", seconds / 3600, seconds % 3600 / 60),
    }
}

pub(crate) fn glyph_for(kind: ChatFileKind, name: &str) -> &'static str {
    match kind {
        ChatFileKind::Image => "\u{EB9F}",
        ChatFileKind::Video => "\u{E714}",
        ChatFileKind::Audio => "\u{E8D6}",
        ChatFileKind::File if files::is_dangerous(name) => "\u{E7BA}",
        ChatFileKind::File if [".zip", ".rar", ".7z", ".tar", ".gz"].contains(&files::extension(name).as_str()) => "\u{F012}",
        ChatFileKind::File => "\u{E8A5}",
    }
}

/// O cartão de um arquivo, antes de se saber como ele está neste PC.
pub(crate) fn card(file: &ChatFile, author: Uuid, author_name: &str, mine: bool) -> FileCard {
    let kind = file.kind().unwrap_or_default();
    let extension = files::extension(&file.name);
    let label = match kind {
        ChatFileKind::Image => "Imagem".to_owned(),
        ChatFileKind::Video => "Vídeo".into(),
        ChatFileKind::Audio => "Áudio".into(),
        ChatFileKind::File if extension.len() > 1 => extension[1..].to_uppercase(),
        ChatFileKind::File => "Arquivo".into(),
    };
    let duration = if file.duration > 0 { duration_text(file.duration) } else { String::new() };
    FileCard {
        author,
        author_name: author_name.to_owned(),
        mine,
        glyph: glyph_for(kind, &file.name),
        summary: if duration.is_empty() { format!("{label} · {}", file.size_text()) } else { format!("{label} · {} · {duration}", file.size_text()) },
        video: kind == ChatFileKind::Video,
        gif: kind == ChatFileKind::Image && extension == ".gif",
        duration,
        dangerous: file.is_dangerous(),
        pack: extension == ".sfpack",
        file: file.clone(),
        ..Default::default()
    }
}

// ───────────────────────── O serviço ─────────────────────────

#[derive(Default)]
pub(super) struct Files {
    folder: PathBuf,
    key: Vec<u8>,
    shares: Option<Arc<FileShareRegistry>>,
    receipts: Option<FileReceipts>,
    server: Option<FileTransferServer>,
    /// Por que não funcionam agora.
    problem: Option<String>,
    items: HashMap<String, Item>,
    downloads: HashMap<String, FileDownload>,
    uploads: HashMap<String, Uploads>,
    routes: Routes,
    next: u64,
    /// Algum cartão mudou.
    changed: bool,
}

/// Quem está baixando um arquivo seu e quantas vezes ele já foi.
#[derive(Default)]
struct Uploads {
    active: HashMap<IpAddr, FileUploadProgress>,
    done: usize,
}

impl Files {
    /// Abre os registros do disco, passa a entregar os seus e devolve os downloads que estavam no meio, pausados.
    pub fn open(data: &Path, key: Vec<u8>, port: i32, routes: Routes, post: &Post) -> Self {
        let folder = data.join("arquivos");
        let mut files = Files { key, routes, folder, ..Default::default() };
        if let Err(error) = std::fs::create_dir_all(files.states()) {
            let problem = format!("Os arquivos do chat não funcionam neste PC: {error}");
            log::warn(&problem);
            files.problem = Some(problem);
            return files;
        }
        files.shares = Some(Arc::new(FileShareRegistry::new(Some(&files.folder.join("mandados.dat")), Some(&files.key))));
        files.receipts = Some(FileReceipts::new(Some(&files.folder.join("baixados.dat")), Some(&files.key)));
        files.listen(port, post);
        files.restore(post);
        files
    }

    fn states(&self) -> PathBuf {
        self.folder.join("baixando")
    }

    /// Passa a entregar nesta porta.
    pub fn listen(&mut self, port: i32, post: &Post) {
        let Some(shares) = &self.shares else { return };
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
        let mut server = FileTransferServer::new(shares.clone());
        let post = post.clone();
        server.on_progress(move |progress| {
            let progress = progress.clone();
            post.send(move |app, _| app.files.uploaded(progress));
        });
        match server.start(port as u16, None) {
            Ok(()) => {
                self.problem = None;
                self.server = Some(server);
            }
            Err(error) => {
                log::warn(&format!("Arquivos do chat: a porta {port} não abriu ({error})."));
                self.problem = Some(format!(
                    "A porta TCP {port} dos arquivos está em uso por outro programa: ninguém consegue baixar o que você manda. Troque a porta em Configurações › Rede e firewall."
                ));
            }
        }
    }

    fn restore(&mut self, post: &Post) {
        let Ok(states) = std::fs::read_dir(self.states()) else { return };
        for path in states.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "state")) {
            let old = facts(&path).and_then(|(_, written)| written?.elapsed().ok()).is_some_and(|age| age > PARTIAL_LIFETIME);
            match FileDownload::restore(&path, &self.key) {
                None if old => _ = std::fs::remove_file(&path),
                None => {}
                Some(download) if old => download.cancel(),
                Some(download) => self.watch(download, post),
            }
        }
    }

    fn watch(&mut self, download: FileDownload, post: &Post) {
        let (post, share) = (post.clone(), download.file().share.clone());
        let name = share.clone();
        download.on_changed(move |status| {
            let (share, status) = (name.clone(), status.clone());
            post.send(move |app, ctx| app.download_changed(ctx, &share, status));
        });
        self.downloads.insert(share, download);
    }

    /// A pasta dos GIFs das conversas.
    pub fn gifs(&self) -> PathBuf {
        self.folder.join("gifs")
    }

    /// O arquivo de um GIF e, se ele já está neste PC, onde.
    pub fn gif(&self, share: &str) -> Option<(ChatFile, Option<PathBuf>, PathBuf)> {
        let item = self.items.get(share)?;
        let name: String = item.file.hash.chars().filter(char::is_ascii_alphanumeric).collect();
        let cached = self.gifs().join(format!("{name}.gif"));
        let found = self.local(share).into_iter().chain([cached.clone()]).find(|path| path.is_file());
        Some((item.file.clone(), found, cached))
    }

    /// Começa a trazer um GIF para a pasta deles, sem perguntar nada e sem aparecer como download.
    pub fn fetch_gif(&self, file: ChatFile, cached: &Path, done: impl Fn(FileDownloadState) + Send + Sync + 'static) -> Option<FileDownload> {
        let states = self.gifs().join("baixando");
        std::fs::create_dir_all(&states).ok()?;
        let download = FileDownload::new(file, &cached.to_string_lossy(), &states, &self.key).ok()?;
        download.on_changed(move |status| done(status.state));
        self.go(&download);
        Some(download)
    }

    pub fn stop(&mut self) {
        for download in self.downloads.values() {
            download.pause();
        }
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Passa a compartilhar um arquivo pronto e devolve o anexo da mensagem.
    pub fn share(&mut self, pending: &PendingFile, peer: Option<Uuid>, me: (Uuid, &str), networks: &[LocalNetworkAddress]) -> Result<ChatFile, String> {
        let (Some(shares), Some(server)) = (&self.shares, &self.server) else {
            return Err(self.problem.clone().unwrap_or_else(|| NOT_WORKING.into()));
        };
        let hash = pending.hash.ok_or_else(|| pending.error.clone().unwrap_or_else(|| "O arquivo ainda está sendo preparado.".into()))?;
        if facts(&pending.path) != Some((pending.size, pending.written)) {
            return Err(format!("\"{}\" mudou depois de anexado. Tire e anexe de novo.", pending.name));
        }
        let path = pending.path.to_string_lossy();
        let written = pending.written.map(ticks_of).unwrap_or_default();
        let entry = shares.add(&path, &hash, pending.size, written, peer, Some(&pending.name)).ok_or("O arquivo não foi enviado.")?;
        let mut addresses: Vec<String> = Vec::new();
        for network in networks.iter().filter(|n| n.is_up && n.kind != NetworkKind::Other) {
            let address = network.address.to_string();
            if !addresses.contains(&address) && addresses.len() < ChatFile::MAX_ADDRESSES {
                addresses.push(address);
            }
        }
        let file = entry.to_chat_file(server.port().into(), pending.kind, pending.duration, &addresses);
        self.item(&file, me.0, me.1, true).shared = Some(path.into_owned());
        Ok(file)
    }

    fn item(&mut self, file: &ChatFile, author: Uuid, author_name: &str, mine: bool) -> &mut Item {
        if !self.items.contains_key(&file.share) {
            let mut item = Item {
                file: file.clone(),
                author,
                author_name: author_name.to_owned(),
                mine,
                status: None,
                saved: None,
                shared: None,
                upload: None,
                stopped: false,
            };
            if mine {
                item.shared = self.shares.as_ref().and_then(|shares| shares.find(&file.share)).map(|entry| entry.path);
                item.stopped = item.shared.is_none();
            } else if let Some(download) = self.downloads.get(&file.share).filter(|download| download.file().hash == file.hash) {
                item.status = Some(download.status());
            } else if let Some(receipt) = self.receipts.as_ref().and_then(|receipts| receipts.find(&file.share)) {
                item.saved = Some(receipt.path);
                item.status = Some(FileDownloadStatus { state: FileDownloadState::Completed, received: file.size, bytes_per_second: 0.0, error: None });
            }
            self.items.insert(file.share.clone(), item);
        }
        let item = self.items.get_mut(&file.share).expect("acabou de entrar");
        if !author_name.is_empty() && item.author_name != author_name {
            item.author_name = author_name.to_owned();
        }
        item
    }

    pub fn fill(&mut self, card: &mut FileCard) {
        let (file, name) = (card.file.clone(), card.author_name.clone());
        self.item(&file, card.author, &name, card.mine).fill(card);
    }

    fn running(&self) -> usize {
        self.downloads.values().filter(|download| download.is_running()).count()
    }

    fn start(&self, download: &FileDownload) {
        if self.running() >= MAX_PARALLEL {
            // Já tem 3 baixando: este espera a vez.
            return download.queue();
        }
        self.go(download);
    }

    fn go(&self, download: &FileDownload) {
        let file = download.file().clone();
        let author = self.items.get(&file.share).map_or(Uuid::nil(), |item| item.author);
        let routes = self.routes.clone();
        // O endereço de onde a pessoa fala com as salas abertas e, depois, os que vieram na mensagem.
        download.start(move || {
            let mut sources: Vec<SocketAddr> = Vec::new();
            let live = routes.rooms().into_iter().filter_map(|room| room.address_of(author));
            for address in live.chain(file.address_list().into_iter().map(IpAddr::V4)) {
                let source = SocketAddr::new(address, file.port as u16);
                if !sources.contains(&source) {
                    sources.push(source);
                }
            }
            sources
        });
    }

    fn start_next(&self) {
        let waiting: Vec<&FileDownload> = self.downloads.values().filter(|download| download.state() == FileDownloadState::Waiting).collect();
        for download in waiting.into_iter().take(MAX_PARALLEL.saturating_sub(self.running())) {
            self.start(download);
        }
    }

    fn uploaded(&mut self, progress: FileUploadProgress) {
        let Some(item) = self.items.get_mut(&progress.share) else { return };
        let uploads = self.uploads.entry(progress.share.clone()).or_default();
        if progress.finished || progress.failed {
            uploads.active.remove(&progress.remote);
            uploads.done += usize::from(progress.finished);
        } else {
            uploads.active.insert(progress.remote, progress);
        }
        item.upload = match (uploads.active.len(), uploads.done) {
            (0, 0) => None,
            (0, 1) => Some("Baixado 1 vez direto do seu PC.".into()),
            (0, n) => Some(format!("Baixado {n} vezes direto do seu PC.")),
            (1, _) => uploads.active.values().next().map(|first| {
                let peer = self.routes.rooms().iter().find_map(|room| room.peers().into_iter().find(|p| p.direct_end_point().is_some_and(|direct| direct.ip() == first.remote)));
                let who = peer.map_or_else(|| first.remote.to_string(), |peer| peer.presence.name);
                format!("{who} está baixando · {:.0}%", first.sent as f64 * 100.0 / first.total.max(1) as f64)
            }),
            (n, _) => Some(format!("{n} pessoas baixando agora")),
        };
        self.changed = true;
    }

    /// Para de compartilhar um arquivo seu.
    pub fn stop_sharing(&mut self, share: &str) {
        if let Some(shares) = &self.shares {
            shares.remove(share);
        }
        if let Some(item) = self.items.get_mut(share).filter(|item| item.mine) {
            item.stopped = true;
            item.upload = None;
            self.changed = true;
        }
    }

    /// Onde o arquivo está neste PC, se estiver.
    pub fn local(&self, share: &str) -> Option<PathBuf> {
        self.items.get(share)?.local().map(PathBuf::from)
    }
}

impl App {
    fn download_changed(&mut self, ctx: &Context, share: &str, status: FileDownloadStatus) {
        let state = status.state;
        let destination = self.files.downloads.get(share).map(|download| download.destination().to_owned());
        // Um download trocado por outro (cancelado e baixado de novo) não fala mais por este arquivo.
        let current = self.files.downloads.get(share).is_none_or(|download| download.state() == state || download.is_running());
        self.files.changed = true;
        if let Some(item) = self.files.items.get_mut(share).filter(|_| current) {
            item.status = Some(status.clone());
            if state == FileDownloadState::Completed {
                item.saved.clone_from(&destination);
            }
        }
        let name = self.files.items.get(share).map(|item| item.file.name.clone());
        match state {
            FileDownloadState::Completed => {
                if let Some((path, receipts)) = destination.zip(self.files.receipts.as_ref()) {
                    receipts.add(share, &path, NetTime::now());
                }
                self.files.downloads.remove(share);
                if let Some(name) = name {
                    let record = NotificationRecord {
                        id: format!("file:{}", screenflow_room::net_time::NetTime::now().to_unix_ms()),
                        kind: NotificationKind::FILE_RECEIVED,
                        title: format!("\"{}\" baixado", screenflow_room::text::truncate(&name, 80)),
                        body: "Baixado e conferido.".into(),
                        ..Default::default()
                    };
                    self.notice(ctx, record, Some(("Mostrar na pasta", Command::ShowFile(share.to_owned()))));
                }
            }
            FileDownloadState::Failed => {
                if let Some((name, problem)) = name.zip(status.error) {
                    self.toasts.push(ToastKind::Warning, format!("\"{name}\": {problem}"));
                }
            }
            FileDownloadState::Paused | FileDownloadState::Canceled => {}
            _ => return,
        }
        self.files.start_next();
    }

    /// Os cartões de arquivo das duas conversas, com o estado de agora.
    pub(super) fn fill_files(&mut self) {
        for view in [&mut self.model.chat, &mut self.model.direct_chat] {
            for card in view.messages.iter_mut().filter_map(|message| message.file.as_deref_mut()) {
                self.files.fill(card);
            }
        }
    }

    // ───────────────────────── Anexar ─────────────────────────

    pub(super) fn pick_files(&mut self, title: &str, filter: Option<(&str, &str)>, more: Option<(&str, &str)>) {
        let all = ("Todos os arquivos", "*.*");
        let filters = filter.into_iter().chain([all]).chain(more).map(|(name, patterns)| Filter { name: name.into(), patterns: patterns.into() }).collect();
        let direct = self.in_direct();
        let place = self.place(direct);
        self.pick(FileDialog::Open { title: title.into(), filters, many: true }, move |app, _, paths| {
            if app.place(direct) == place {
                app.attach_files(direct, paths);
            }
        });
    }

    /// Anexa arquivos: cada um é conferido (SHA-256) e ganha a prévia antes de poder ir.
    pub(super) fn attach_files(&mut self, direct: bool, paths: Vec<PathBuf>) {
        for path in paths {
            if self.compose(direct).files.len() >= MAX_FILES_PER_SEND {
                self.toasts.push(ToastKind::Info, format!("Até {MAX_FILES_PER_SEND} arquivos por vez: mande estes e anexe o resto depois."));
                break;
            }
            let same = |file: &PendingFile| file.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy());
            if self.compose(direct).files.iter().any(same) {
                continue;
            }
            if let Err(problem) = self.attach_file(direct, path) {
                self.toasts.push(ToastKind::Warning, problem);
            }
        }
        self.show_compose(direct);
        self.view(direct).focus = true;
    }

    fn attach_file(&mut self, direct: bool, path: PathBuf) -> Result<(), String> {
        if path.is_dir() {
            return Err("Pastas não vão pelo chat: compacte numa .zip e mande o arquivo.".into());
        }
        let shown = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let (size, written) = facts(&path).ok_or("O arquivo não existe mais.")?;
        if size == 0 {
            return Err(format!("\"{shown}\" está vazio."));
        }
        if size > MAX_FILE_BYTES {
            return Err(format!("\"{shown}\" passa de 4 GB, o limite do chat."));
        }
        self.files.next += 1;
        let (id, name, progress) = (self.files.next, files::clean(Some(&shown)), Arc::new(AtomicU32::new(0)));
        let kind = files::kind_of(&name);
        let video = self.platform.video_preview();
        let (work_path, work_progress) = (path.clone(), progress.clone());
        self.jobs.run(
            "preparar arquivo",
            move || {
                let ready = prepare(&work_path, (size, written), kind, &work_progress, video);
                let small = ready.as_ref().ok().and_then(|ready| pictures::decode(&ready.preview.as_ref()?.data, 192));
                (ready, small)
            },
            move |app, ctx, (ready, small)| app.file_ready(ctx, id, ready, small),
        );
        self.compose(direct).files.push(PendingFile { id, path, name, size, written, kind, progress, hash: None, preview: None, duration: 0, error: None });
        Ok(())
    }

    fn file_ready(&mut self, ctx: &Context, id: u64, ready: Result<Prepared3, String>, small: Option<image::RgbaImage>) {
        // Pode estar numa conversa que não é mais a aberta.
        let composes = self.compose.iter_mut().chain(self.drafts.values_mut()).chain(self.server_drafts.values_mut());
        let Some(file) = composes.flat_map(|compose| compose.files.iter_mut()).find(|file| file.id == id) else { return };
        match ready {
            Ok(ready) => (file.hash, file.preview, file.duration) = (Some(ready.hash), ready.preview, ready.duration),
            Err(problem) => file.error = Some(problem),
        }
        let name = file.picture();
        if let Some(small) = small {
            self.shell.set_picture(&name, Some(super::chat::texture(ctx, &name, &small)));
        }
        self.show_compose(false);
        self.show_compose(true);
    }

    pub(super) fn preparing_files(&mut self, direct: bool) -> bool {
        self.compose(direct).files.iter().any(PendingFile::is_preparing)
    }

    pub(super) fn remove_file(&mut self, direct: bool, id: u64) {
        self.compose(direct).files.retain(|file| file.id != id);
        self.shell.forget_picture(&format!("anexo:{id}"));
        self.show_compose(direct);
        self.view(direct).focus = true;
    }

    // ───────────────────────── Os cartões ─────────────────────────

    pub(super) fn file_action(&mut self, ctx: &Context, share: &str, act: FileAct) {
        let Some(item) = self.files.items.get(share) else { return };
        let name = item.file.name.clone();
        match act {
            FileAct::Download => self.download(share),
            FileAct::Pause => {
                if let Some(download) = self.files.downloads.get(share) {
                    download.pause();
                }
            }
            FileAct::Resume => {
                if let Some(download) = self.files.downloads.get(share) {
                    self.files.start(download);
                }
            }
            FileAct::Cancel => {
                let text = format!("O que já baixou de \"{name}\" é apagado. Para baixar de novo, começa do zero.");
                let share = share.to_owned();
                self.confirm(Dialog::confirm("Parar e apagar o download?", text, "Parar e apagar", true), move |app, _| {
                    // Pode ter terminado enquanto a pergunta estava na tela.
                    let Some(download) = app.files.downloads.remove(&share) else { return };
                    download.cancel();
                    if let Some(item) = app.files.items.get_mut(&share) {
                        item.status = Some(FileDownloadStatus { state: FileDownloadState::Canceled, received: 0, bytes_per_second: 0.0, error: None });
                    }
                    app.files.changed = true;
                    app.files.start_next();
                });
            }
            FileAct::Open => {
                let video = item.file.kind() == Some(ChatFileKind::Video);
                let path = item.saved_here().filter(|path| !files::is_dangerous(path) && !item.file.is_dangerous()).map(str::to_owned);
                match path {
                    Some(path) if video => self.play_video(ctx, PathBuf::from(path), &name),
                    Some(path) => {
                        if let Err(problem) = self.platform.open(&path) {
                            self.toasts.push(ToastKind::Warning, format!("O Windows não abriu o arquivo: {problem}"));
                        }
                    }
                    None => self.toasts.push(ToastKind::Warning, "Este arquivo não abre pelo ScreenFlow: use Mostrar na pasta."),
                }
            }
            FileAct::Play => match self.files.local(share) {
                Some(path) => self.play_video(ctx, path, &name),
                None if item.mine => {}
                None if matches!(item.state(), None | Some(FileDownloadState::Failed | FileDownloadState::Canceled | FileDownloadState::Completed)) => {
                    self.toasts.push(ToastKind::Info, "Baixe o vídeo para assistir: escolha onde salvar.");
                    self.download(share);
                }
                None => self.toasts.push(ToastKind::Info, "O vídeo ainda está baixando."),
            },
            FileAct::Show => self.show_file(share),
            FileAct::Stop => {
                let text = format!("Quem ainda não baixou \"{name}\" não vai conseguir mais. O arquivo continua no seu PC.");
                let share = share.to_owned();
                self.confirm(Dialog::confirm("Parar de compartilhar?", text, "Parar de compartilhar", true), move |app, _| app.files.stop_sharing(&share));
            }
            FileAct::Import => {
                if let Some(path) = self.files.local(share) {
                    self.import_stickers(path);
                }
            }
            FileAct::Menu => {
                let mut menu = MenuRows::default();
                let (show, stop, hash) = (share.to_owned(), share.to_owned(), item.file.hash.clone());
                let (mine, stopped, shared, local) = (item.mine, item.stopped, item.shared.is_some(), item.local().is_some());
                self.card_quote_items(&mut menu);
                menu.item_if(local, "Mostrar na pasta", "\u{E838}", move |app, _| app.show_file(&show));
                if mine && !stopped && shared {
                    menu.item("Parar de compartilhar", "\u{E711}", move |app, ctx| app.file_action(ctx, &stop, FileAct::Stop));
                }
                menu.item("Copiar o nome", "\u{E8C8}", move |app, ctx| app.copy_text(ctx, name, "Nome copiado."));
                menu.item("Copiar o SHA-256", "\u{E8C8}", move |app, ctx| app.copy_text(ctx, hash, "SHA-256 copiado."));
                self.open_menu(ctx, menu);
            }
        }
    }

    pub(super) fn show_file(&mut self, share: &str) {
        if let Some(path) = self.files.local(share)
            && let Err(problem) = self.platform.reveal(&path)
        {
            log::warn(&format!("O Explorador de Arquivos não abriu: {problem}"));
        }
    }

    /// Baixa: pergunta onde salvar (começando na última pasta usada) e começa, ou entra na fila.
    fn download(&mut self, share: &str) {
        if self.files.downloads.get(share).is_some_and(|d| d.is_running() || d.state() == FileDownloadState::Waiting) {
            return;
        }
        let Some(file) = self.files.items.get(share).filter(|item| !item.mine).map(|item| item.file.clone()) else { return };
        if self.files.shares.is_none() {
            let problem = self.files.problem.clone().unwrap_or_else(|| NOT_WORKING.into());
            return self.toasts.push(ToastKind::Warning, problem);
        }
        let mut filters = vec![Filter { name: "Todos os arquivos".into(), patterns: "*.*".into() }];
        let extension = files::extension(&file.name);
        if extension.len() > 1 {
            filters.insert(0, Filter { name: extension[1..].to_uppercase(), patterns: format!("*{extension}") });
        }
        let start = self.store.current.file_save_folder.as_deref().map(PathBuf::from).filter(|folder| folder.is_dir()).or_else(downloads_folder);
        let dialog = FileDialog::Save { title: format!("Salvar \"{}\"", file.name), name: file.name.clone(), filters, start };
        self.pick(dialog, move |app, _, paths| {
            let Some(path) = paths.into_iter().next() else { return };
            app.store.current.file_save_folder = path.parent().map(|folder| folder.to_string_lossy().into_owned());
            app.save_soon();
            let share = file.share.clone();
            let download = match FileDownload::new(file, &path.to_string_lossy(), &app.files.states(), &app.files.key) {
                Ok(download) => download,
                Err(problem) => return app.toasts.push(ToastKind::Warning, problem),
            };
            if let Some(receipts) = &app.files.receipts {
                receipts.remove(&share);
            }
            if let Some(item) = app.files.items.get_mut(&share) {
                (item.saved, item.status) = (None, Some(download.status()));
            }
            app.files.watch(download, &app.jobs.post());
            app.files.changed = true;
            app.files.start_next();
        });
    }
}

fn downloads_folder() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?);
    [home.join("Downloads"), home].into_iter().find(|folder| folder.is_dir())
}
