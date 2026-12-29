//! O conteúdo das conversas na janela: o que está pronto para mandar em cada uma, as imagens, as respostas, as reações,
//! as fixadas, a busca e o que dá para fazer com uma mensagem.

use crate::i18n::PainterTr as _;
use super::App;
use super::viewer::Source;
use super::files::PendingFile;
use super::menus::MenuRows;
use super::windows::Window;
use crate::desk::{FileDialog, Filter, Pasted};
use crate::model::{Center, ChatView};
use crate::pages::chat::{ChatAction, emoji_button};
use crate::pictures::{self, Prepared};
use crate::room::rows::{self, Clock, parse_message_id};
use crate::room::spaces::Link;
use crate::room::social;
use crate::ui::dialog::{Dialog, Field};
use crate::ui::form::Tile;
use crate::ui::fonts::{Weight, font};
use crate::ui::popover::Popover;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, solid};
use egui::{Align2, ColorImage, Context, Rect, Sense, TextureHandle, TextureOptions, Ui, vec2};
use crate::room::server::Extras;
use screenflow_room::attachments::{ChatFile, ChatReply, ChatSticker, ChatVoice};
use screenflow_room::blob::RoomBlobRef;
use screenflow_room::control::{ChatActivity, REACTION_EMOJIS};
use screenflow_room::direct::{self, DirectImage, DirectPayload};
use screenflow_room::packet::{ChatImage, MAX_TEXT_LENGTH, RoomChatMessage};
use screenflow_room::{log, spaces, text};
use std::collections::HashSet;
use uuid::Uuid;

/// O lado maior com que uma imagem é aberta para aparecer na conversa.
const PICTURE_SIDE: u32 = 720;
const IMAGES: &str = "*.jpg;*.jpeg;*.jfif;*.png;*.bmp;*.gif;*.webp;*.tif;*.tiff";
const VIDEOS: &str = "*.mp4;*.m4v;*.mov;*.avi;*.wmv;*.mkv;*.webm";
const SOUNDS: &str = "*.mp3;*.wav;*.ogg;*.opus;*.m4a;*.aac;*.flac";
/// O nome da imagem pronta para mandar entre as imagens da tela: num canal e numa conversa privada.
pub(crate) const PENDING_PICTURE: [&str; 2] = ["pronta:canal", "pronta:direta"];

/// O que está pronto para mandar numa conversa, além do que já foi escrito na caixa.
#[derive(Default)]
pub(super) struct Compose {
    /// O texto, só enquanto a conversa está fechada (aberta, ele fica na tela).
    pub text: String,
    pub reply: Option<ChatReply>,
    pub image: Option<Prepared>,
    pub files: Vec<PendingFile>,
    /// Uma gravação parada, para ouvir antes de mandar.
    pub voice: Option<super::voice_notes::Recorded>,
    /// A figurinha escolhida (o id dela na biblioteca).
    pub sticker: Option<String>,
}

/// As imagens sendo abertas.
#[derive(Default)]
pub(super) struct ChatPictures {
    /// Já olhadas: as que não chegaram esperam alguma coisa mudar.
    seen: HashSet<String>,
    opening: HashSet<String>,
}

pub(super) fn texture(ctx: &Context, name: &str, image: &image::RgbaImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    ctx.load_texture(name, ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR)
}

/// Uma imagem que uma conversa mostra: o arquivo, a chave (nas privadas) e quem a tem.
#[derive(Clone)]
pub(super) struct Shown {
    pub blob: RoomBlobRef,
    pub key: Option<Vec<u8>>,
}

impl App {
    pub(super) fn view(&mut self, direct: bool) -> &mut ChatView {
        if direct { &mut self.model.direct_chat } else { &mut self.model.chat }
    }

    pub(super) fn compose(&mut self, direct: bool) -> &mut Compose {
        &mut self.compose[usize::from(direct)]
    }

    pub(super) fn in_direct(&self) -> bool {
        self.model.center() == Center::Direct
    }

    /// Guarda o que está pronto na conversa aberta, para voltar a ela depois.
    pub(super) fn take_compose(&mut self, direct: bool) -> Compose {
        self.park_recording(direct);
        let text = std::mem::take(&mut self.view(direct).composer);
        let compose = std::mem::take(self.compose(direct));
        self.show_compose(direct);
        Compose { text, ..compose }
    }

    pub(super) fn put_compose(&mut self, direct: bool, mut compose: Compose) {
        self.view(direct).composer = std::mem::take(&mut compose.text);
        *self.compose(direct) = compose;
        self.show_compose(direct);
    }

    /// Passa para a tela o que está pronto para mandar.
    pub(super) fn show_compose(&mut self, direct: bool) {
        let compose = &self.compose[usize::from(direct)];
        let reply = compose.reply.as_ref().map(|reply| {
            let snippet = if reply.snippet.is_empty() { "Mensagem sem texto".to_owned() } else { reply.snippet.clone() };
            (format!("Respondendo a {}", reply.author_name), snippet)
        });
        let attachment = compose.image.as_ref().map(|image| {
            format!("{} · escreva uma legenda se quiser e aperte Enter", rows::image_info(image.width as i32, image.height as i32, image.data.len()))
        });
        let files = compose.files.iter().map(PendingFile::row).collect();
        let sticker = compose.sticker.clone().and_then(|id| self.sticker_draft(&id));
        let voice = self.voice_bar(direct);
        let view = self.view(direct);
        (view.reply, view.attachment, view.files, view.voice, view.sticker) = (reply, attachment, files, voice, sticker);
    }

    // ───────────────────────── Mandar ─────────────────────────

    /// O texto e a imagem colada vão primeiro; depois, um arquivo por mensagem (o texto vai junto com o primeiro). O que
    /// não foi continua na caixa.
    pub(super) fn send_chat(&mut self, direct: bool, text: &str) {
        let blank = text::is_null_or_white_space(Some(text));
        let compose = &self.compose[usize::from(direct)];
        let ready = compose.files.iter().filter(|file| file.is_ready()).count();
        if blank && compose.image.is_none() && ready == 0 && compose.sticker.is_none() {
            if let Some(file) = compose.files.iter().find(|file| file.error.is_some()).or(compose.files.first()) {
                let problem = file.error.clone().unwrap_or_else(|| "Espere os arquivos ficarem prontos.".into());
                self.toasts.push(ToastKind::Info, problem);
            }
            return;
        }
        if compose.files.iter().any(PendingFile::is_preparing) {
            return self.toasts.push(ToastKind::Info, "Espere os arquivos ficarem prontos (o ScreenFlow confere cada um antes de mandar).");
        }
        if let Err(problem) = self.send_all(direct, text.to_owned(), ready) {
            self.toasts.push(ToastKind::Warning, problem);
        }
        self.show_compose(direct);
        self.activity(direct, ChatActivity::None);
    }

    fn send_all(&mut self, direct: bool, mut text: String, ready: usize) -> Result<(), String> {
        let image = self.compose(direct).image.clone();
        let sticker = self.compose(direct).sticker.clone();
        if image.is_some() || (ready == 0 && !(sticker.is_some() && text::is_null_or_white_space(Some(&text)))) {
            self.send_one(direct, std::mem::take(&mut text), image.as_ref(), None)?;
            self.view(direct).composer.clear();
            self.compose(direct).image = None;
        }
        while let Some(at) = self.compose(direct).files.iter().position(PendingFile::is_ready) {
            let peer = self.direct.current().filter(|_| direct);
            let networks = self.platform.networks();
            let me = (self.rooms.self_id(), self.store.current.device_name.clone());
            let pending = &self.compose[usize::from(direct)].files[at];
            let file = self.files.share(pending, peer, (me.0, &me.1), &networks)?;
            let preview = pending.preview.clone();
            self.send_one(direct, std::mem::take(&mut text), preview.as_ref(), Some(file))?;
            self.view(direct).composer.clear();
            let sent = self.compose(direct).files.remove(at);
            self.shell.forget_picture(&sent.picture());
        }
        // A figurinha vai por último, sozinha na mensagem dela.
        if let Some(id) = sticker {
            self.send_sticker(direct, &id)?;
            self.compose(direct).sticker = None;
        }
        Ok(())
    }

    /// Manda uma mensagem na conversa aberta. A resposta vai na primeira.
    fn send_one(&mut self, direct: bool, text: String, image: Option<&Prepared>, file: Option<ChatFile>) -> Result<(), String> {
        if direct {
            let mut payload = DirectPayload { file, reply: self.compose[1].reply.clone(), ..DirectPayload::text(text) };
            if let Some(image) = image {
                // Vai cifrada com uma chave só dela, que viaja dentro da mensagem: quem baixa da sala não vê nada.
                let (blob_id, size, key) = self.seal(&image.data).ok_or("A imagem é grande demais para mandar.")?;
                payload.image = Some(DirectImage { blob_id, size, width: image.width as i32, height: image.height as i32, key });
            }
            self.direct.send(&payload)?;
            self.compose[1].reply = None;
            return Ok(());
        }
        let image = match image {
            Some(image) => {
                let id = self.rooms.blobs().and_then(|blobs| blobs.put(image.data.clone())).ok_or("Não deu para guardar a imagem neste PC.")?;
                Some(ChatImage { id, size: image.data.len() as i32, width: image.width as i32, height: image.height as i32 })
            }
            None => None,
        };
        let reply = self.compose[0].reply.clone();
        self.rooms.active_mut().send_with(&text, Extras { image, file, ..Default::default() }, reply)?;
        self.compose[0].reply = None;
        Ok(())
    }

    /// Manda uma mensagem de voz ou uma figurinha, sozinha na mensagem.
    pub(super) fn send_attachment(&mut self, direct: bool, voice: Option<ChatVoice>, sticker: Option<ChatSticker>) -> Result<(), String> {
        if direct {
            let reply = self.compose[1].reply.clone();
            self.direct.send(&DirectPayload { voice, sticker, reply, ..DirectPayload::text("") })?;
            self.compose[1].reply = None;
            self.show_compose(true);
            return Ok(());
        }
        let reply = self.compose[0].reply.clone();
        self.rooms.active_mut().send_with("", Extras { voice, sticker, ..Default::default() }, reply)?;
        self.compose[0].reply = None;
        self.show_compose(false);
        Ok(())
    }

    /// Cifra um arquivo de uma conversa privada e guarda neste PC: o id, o tamanho e a chave.
    pub(super) fn seal(&self, data: &[u8]) -> Option<(String, i32, Vec<u8>)> {
        let (sealed, key) = direct::seal_blob(data);
        let size = sealed.len() as i32;
        let id = self.rooms.blobs()?.put(sealed)?;
        Some((id, size, key.to_vec()))
    }

    /// O "+" da caixa de escrever.
    fn attach_menu(&mut self, ctx: &Context) {
        let mut menu = MenuRows::default();
        menu.item("Enviar uma imagem…", "\u{E91B}", |app, _| app.pick_files("Escolha as imagens para mandar", Some(("Imagens", IMAGES)), None));
        menu.item("Enviar um arquivo…", "\u{E8A5}", |app, _| app.pick_files("Escolha os arquivos para mandar", None, Some(("Vídeos", VIDEOS))));
        menu.item("Enviar um áudio…", "\u{E8D6}", |app, _| app.pick_files("Escolha os áudios para mandar", Some(("Áudio", SOUNDS)), None));
        menu.separator().item("Criar enquete…", "\u{E9D2}", |app, _| app.start_new_poll());
        self.open_menu(ctx, menu);
    }

    /// Avisa o canal que você está escrevendo (ou parou).
    pub(super) fn activity(&mut self, direct: bool, activity: ChatActivity) {
        let server = self.rooms.active();
        if let Some(room) = server.room().filter(|_| !direct) {
            let channel = &server.current().channel;
            room.set_activity(activity, (!channel.is_default()).then_some(channel.name.as_str()));
        }
    }

    // ───────────────────────── Imagens ─────────────────────────

    /// Prepara uma imagem colada ou escolhida para mandar.
    pub(super) fn attach_picture(&mut self, direct: bool, open: impl FnOnce() -> Result<image::DynamicImage, String> + Send + 'static) {
        let place = self.place(direct);
        self.jobs.run(
            "imagem para o chat",
            move || {
                let prepared = open().and_then(|image| pictures::make_chat_image(&image))?;
                let preview = pictures::decode(&prepared.data, 192).ok_or("Não deu para abrir essa imagem.")?;
                Ok::<_, String>((prepared, preview))
            },
            move |app, ctx, ready| match ready {
                // Se a pessoa já está em outra conversa, a imagem não vai para lá.
                Ok(_) if app.place(direct) != place => {}
                Ok((prepared, preview)) => {
                    let name = PENDING_PICTURE[usize::from(direct)];
                    app.shell.set_picture(name, Some(texture(ctx, name, &preview)));
                    app.compose(direct).image = Some(prepared);
                    app.show_compose(direct);
                    app.view(direct).focus = true;
                }
                Err(problem) => app.toasts.push(ToastKind::Warning, problem),
            },
        );
    }

    /// Qual conversa está aberta (a pessoa, ou o servidor).
    pub(super) fn place(&self, direct: bool) -> Option<Uuid> {
        if direct { self.direct.current() } else { self.rooms.active().id() }
    }

    fn paste(&mut self, direct: bool) {
        match self.platform.paste() {
            Some(Pasted::Image(image)) => self.attach_picture(direct, move || Ok(image.into())),
            Some(Pasted::Files(paths)) => self.attach_files(direct, paths),
            None => {}
        }
    }

    /// Uma mensagem da conversa aberta, num canal ou privada, e o que falta para abrir a imagem dela.
    fn shown_image(&self, id: &str) -> Option<Shown> {
        if self.in_direct() {
            let image = self.direct.messages().iter().filter_map(|m| m.image.as_ref()).find(|image| image.blob_id == id)?;
            return Some(Shown { blob: RoomBlobRef { id: image.blob_id.clone(), size: image.size }, key: Some(image.key.clone()) });
        }
        let messages = self.rooms.active().current().talk.messages();
        let image = messages.iter().filter_map(|m| m.image.as_ref()).find(|image| image.id == id)?;
        Some(Shown { blob: RoomBlobRef { id: image.id.clone(), size: image.size }, key: None })
    }

    /// Pede um arquivo a quem está na sala, começando por quem mandou.
    pub(super) fn fetch(&self, blob: &RoomBlobRef, author: Uuid) {
        if self.in_direct() {
            if let Some(peer) = self.direct.current() {
                self.direct.routes().fetch(peer, blob);
            }
            return;
        }
        let server = self.rooms.active();
        if let Some(room) = server.room() {
            let sources: Vec<Uuid> = std::iter::once(author).chain(server.people().iter().map(|p| p.id).filter(|id| *id != author)).collect();
            room.fetch_blob(blob, &sources);
        }
    }

    fn author_of_image(&self, id: &str) -> Uuid {
        let messages = self.rooms.active().current().talk.messages();
        messages.iter().find(|m| m.image.as_ref().is_some_and(|image| image.id == id)).map_or(Uuid::nil(), |m| m.author_id)
    }

    /// Abre, fora da thread da tela, as imagens que ela quis mostrar.
    pub(super) fn sync_pictures(&mut self, changed: bool) {
        for id in self.rooms.take_failed() {
            self.voices.failed(&id);
            self.chat_stickers.failed(&id);
            self.shell.set_picture(&id, None);
        }
        if changed {
            self.pictures.seen.clear();
        }
        let Some(blobs) = self.rooms.blobs() else { return };
        for id in self.shell.take_wanted() {
            if self.pictures.opening.contains(&id) || !self.pictures.seen.insert(id.clone()) {
                continue;
            }
            let shown = self.shown_image(&id);
            if !blobs.has(&id) {
                if let Some(shown) = shown {
                    self.fetch(&shown.blob, self.author_of_image(&id));
                }
                continue;
            }
            self.pictures.opening.insert(id.clone());
            let (blobs, key, file) = (blobs.clone(), shown.and_then(|shown| shown.key), id.clone());
            self.jobs.run(
                "imagem do chat",
                move || {
                    let data = blobs.get(&file)?;
                    match key {
                        Some(key) => pictures::decode(&direct::open_blob(&data, &key)?, PICTURE_SIDE),
                        None => pictures::decode(&data, PICTURE_SIDE),
                    }
                },
                move |app, ctx, image| {
                    app.pictures.opening.remove(&id);
                    app.pictures.seen.remove(&id);
                    app.shell.set_picture(&id, image.map(|image| texture(ctx, &id, &image)));
                    ctx.request_repaint();
                },
            );
        }
    }

    fn retry_image(&mut self, id: &str) {
        self.shell.forget_picture(id);
        self.pictures.seen.remove(id);
    }

    /// Os bytes de uma imagem, já abertos.
    pub(super) fn image_bytes(&self, shown: &Shown) -> Option<Vec<u8>> {
        let data = self.rooms.blob(&shown.blob.id)?;
        match &shown.key {
            Some(key) => direct::open_blob(&data, key),
            None => Some(data.to_vec()),
        }
    }

    pub(super) fn save_image(&mut self, data: Vec<u8>) {
        let png = data.starts_with(&[0x89, b'P', b'N', b'G']);
        let (extension, name) = if data.starts_with(b"GIF8") {
            ("gif", "GIF animado")
        } else if png {
            ("png", "Imagem PNG")
        } else { ("jpg", "Imagem JPEG") };
        let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
        let filters = vec![Filter { name: name.into(), patterns: format!("*.{extension}") }];
        self.pick(FileDialog::Save { title: "Salvar a imagem".into(), name: format!("ScreenFlow {stamp}.{extension}"), filters, start: None }, move |app, _, paths| {
            let Some(path) = paths.into_iter().next() else { return };
            match std::fs::write(&path, &data) {
                Ok(()) => app.toasts.push(ToastKind::Success, "Imagem salva."),
                Err(error) => app.toasts.push(ToastKind::Error, format!("Não deu para salvar: {error}")),
            }
        });
    }

    pub(super) fn copy_image(&mut self, data: &[u8]) {
        let copied = pictures::decode(data, 0).is_some_and(|image| self.platform.copy_image(&image));
        if copied {
            self.toasts.push(ToastKind::Success, "Imagem copiada.");
        } else {
            self.toasts.push(ToastKind::Error, "Não deu para copiar: outro programa está usando a área de transferência.");
        }
    }

    /// A imagem de uma mensagem da conversa aberta.
    pub(super) fn image_of(&self, message: &str) -> Option<Shown> {
        let (author, id) = parse_message_id(message)?;
        if self.in_direct() {
            let image = self.direct.message(author, id)?.image.as_ref()?;
            return self.shown_image(&image.blob_id);
        }
        let image = self.rooms.active().find_message(author, id)?.image.as_ref()?;
        Some(Shown { blob: RoomBlobRef { id: image.id.clone(), size: image.size }, key: None })
    }

    /// Os bytes do GIF de uma mensagem, se ela tem um e ele já chegou.
    fn gif_of(&self, message: &str) -> Option<Vec<u8>> {
        let view = if self.in_direct() { &self.model.direct_chat } else { &self.model.chat };
        let file = view.messages.iter().find(|row| row.id == message)?.file.as_ref().filter(|file| file.gif)?;
        self.gif_bytes(&file.file.share)
    }

    fn image_menu(&mut self, ctx: &Context, message: &str) {
        let mut menu = MenuRows::default();
        let id = message.to_owned();
        Self::quote_items(&mut menu, message);
        menu.separator().item("Abrir no visualizador", "", move |app, _| app.open_viewer(&id));
        for (label, save) in [("Salvar como…", true), ("Copiar a imagem", false)] {
            let id = message.to_owned();
            menu.item(label, "", move |app, _| match app.gif_of(&id).filter(|_| save).or_else(|| app.image_of(&id).and_then(|shown| app.image_bytes(&shown))) {
                Some(data) if save => app.save_image(data),
                Some(data) => app.copy_image(&data),
                None => app.toasts.push(ToastKind::Warning, "A imagem ainda não chegou."),
            });
        }
        self.open_menu(ctx, menu);
    }

    /// As imagens da conversa aberta, na ordem, e qual delas é a da mensagem.
    fn open_viewer(&mut self, message: &str) {
        let direct = self.in_direct();
        let clock = Clock::local();
        let mut images = Vec::new();
        let view = if direct { &self.model.direct_chat } else { &self.model.chat };
        // Os vídeos tocam no player deles.
        for row in view.messages.iter().filter(|row| row.image.is_some() && !row.file.as_ref().is_some_and(|file| file.video)) {
            let Some(shown) = self.image_of(&row.id) else { continue };
            let time = parse_message_id(&row.id).and_then(|(author, id)| {
                if direct { self.direct.message(author, id).map(|m| m.time.to_unix_ms()) } else { self.rooms.active().find_message(author, id).map(|m| m.time_ms) }
            });
            let t = clock.at(time.unwrap_or(clock.now_ms));
            let author = format!("{} · {:02}/{:02}/{} {:02}:{:02}", row.author, t.day, t.month, t.year, t.hour, t.minute);
            let gif = row.file.as_ref().filter(|file| file.gif).map(|file| file.file.share.clone());
            images.push(super::viewer::Item { id: row.id.clone(), source: Source::Chat(shown), gif, author, caption: row.body.clone() });
        }
        if let Some(index) = images.iter().position(|item| item.id == message) {
            self.open_window(super::viewer::Viewer::new(images, index));
        }
    }

    // ───────────────────────── Mensagens ─────────────────────────

    /// O que dá para fazer com uma mensagem dos canais, ou nada nas outras telas.
    fn channel_message_at(&self, id: &str) -> Option<&RoomChatMessage> {
        let (author, number) = parse_message_id(id).filter(|_| !self.in_direct())?;
        self.rooms.active().find_message(author, number)
    }

    /// Uma mensagem da conversa aberta, num canal ou privada (a privada sai como as dos canais).
    pub(super) fn message_at(&self, id: &str) -> Option<RoomChatMessage> {
        if !self.in_direct() {
            return self.channel_message_at(id).cloned();
        }
        let (author, number) = parse_message_id(id)?;
        let record = self.direct.message(author, number)?;
        let name = if author == self.rooms.self_id() { self.store.current.device_name.clone() } else { self.direct.current().map(|peer| self.direct.name_of(peer))? };
        Some(crate::room::direct::as_room_message(record, &name))
    }

    fn start_reply(&mut self, id: &str) {
        let direct = self.in_direct();
        let Some(reply) = self.message_at(id).map(|message| message.reply_quote()) else { return };
        self.compose(direct).reply = Some(reply);
        self.show_compose(direct);
        self.view(direct).focus = true;
    }

    /// "Responder" e "Encaminhar…", nos menus das mensagens e dos cartões delas.
    fn quote_items(menu: &mut MenuRows, id: &str) {
        let reply = id.to_owned();
        menu.item("Responder", "\u{E97A}", move |app, _| app.start_reply(&reply));
        let forward = id.to_owned();
        menu.item("Encaminhar…", "\u{E72D}", move |app, _| app.start_forward(&forward));
    }

    /// Junta ao menu de um cartão (áudio, figurinha, arquivo) o que vale para a mensagem em que ele está.
    pub(super) fn card_quote_items(&mut self, menu: &mut MenuRows) {
        if let Some(id) = self.card_message.take() {
            Self::quote_items(menu, &id);
            menu.separator();
        }
    }

    /// (2.1.2) Busca na conversa privada: vai à mensagem mais nova que bate; Enter de novo, à anterior.
    fn search_direct(&mut self) {
        let enter = std::mem::take(&mut self.model.direct_chat.search_enter);
        let chat = &mut self.model.direct_chat;
        let query = chat.search.trim().to_lowercase();
        if query.chars().count() < 2 {
            chat.search_at.clear();
            return;
        }
        let found: Vec<String> = chat.messages.iter().rev().filter(|m| m.body.to_lowercase().contains(&query)).map(|m| m.id.clone()).collect();
        let next = found.iter().position(|id| *id == chat.search_at).map_or(0, |at| (at + 1) % found.len());
        match found.get(next) {
            Some(id) => {
                chat.search_at.clone_from(id);
                self.go_to(&id.clone());
            }
            None if enter => self.toasts.push(ToastKind::Info, "Nada encontrado nesta conversa."),
            None => {}
        }
    }

    fn toggle_reaction(&mut self, id: &str, emoji: i32) {
        let Some((author, number)) = parse_message_id(id) else { return };
        let problem = if self.in_direct() {
            self.direct.react(author, number, emoji).err().map(str::to_owned)
        } else {
            match self.rooms.active().room() {
                Some(room) => room.toggle_reaction(author, number, emoji),
                None => Some("O servidor ainda não abriu.".into()),
            }
        };
        if let Some(problem) = problem {
            self.toasts.push(ToastKind::Warning, problem);
        }
    }

    fn message_menu(&mut self, ctx: &Context, id: &str) {
        let direct = self.in_direct();
        let Some(row) = self.view(direct).messages.iter().find(|row| row.id == id).cloned() else { return };
        let Some((author, number)) = parse_message_id(id) else { return };
        let mut menu = MenuRows::default();
        let key = || id.to_owned();
        if !direct {
            let server = self.rooms.active();
            let mine = self.rooms.pins().contains(author, number);
            let react = key();
            Self::quote_items(&mut menu, id);
            menu.item("Reagir…", "\u{E76E}", move |app, ctx| app.open_window(ReactionPicker::new(ctx, react)));
            menu.item(if mine { "Soltar a mensagem" } else { "Fixar a mensagem (só para você)" }, "\u{E718}", move |app, _| {
                let pinned = app.rooms.toggle_pin(author, number);
                app.toasts.push(ToastKind::Info, if pinned { "Mensagem fixada. Ela aparece no botão do alfinete, só neste PC." } else { "Mensagem solta." });
            });
            let pinned = server.rules().is_none_or(|rules| rules.is_message_pinned(author, number, Clock::local().now_ms));
            if !pinned && self.can_start_poll() {
                menu.item("Fixar para todos (enquete)…", "\u{E718}", move |app, _| app.start_pin_poll(author, number));
            }
            if social::has_replies(server, author, number) {
                menu.item("Ver as respostas", "\u{E8F2}", move |app, _| app.model.chat.info = social::replies(app.rooms.active(), &Clock::local(), author, number));
            }
        }
        if direct {
            Self::quote_items(&mut menu, id);
        }
        if !row.body.is_empty() {
            let body = row.body.clone();
            menu.item("Copiar o texto", "\u{E8C8}", move |app, ctx| app.copy_text(ctx, body, "Texto copiado."));
        }
        let caption = if direct { self.direct.message(author, number).map(|m| m.text.clone()) } else { self.channel_message_at(id).map(|m| m.caption().to_owned()) };
        if let Some((code, _)) = spaces::find_invite(caption.as_deref()) {
            menu.item("Copiar o convite", "\u{E8C8}", move |app, ctx| app.copy_text(ctx, code, "Convite copiado."));
        }
        let own = if direct { row.mine } else { author == self.rooms.self_id() };
        if own && !row.body.is_empty() {
            let (old, key) = (row.body.clone(), id.to_owned());
            menu.item("Editar a mensagem", "\u{E70F}", move |app, _| app.edit_message(key, old, direct));
        }
        if direct {
            let react = key();
            menu.item("Reagir…", "\u{E76E}", move |app, ctx| app.open_window(ReactionPicker::new(ctx, react)));
        }
        if direct && row.mine {
            menu.separator().danger("Excluir para os dois", "\u{E74D}", move |app, _| app.delete_direct(number));
        }
        if !direct && let Some(room) = self.rooms.active().room() {
            let mine = author == self.rooms.self_id();
            let file = self.channel_message_at(id).is_some_and(|m| m.file.is_some());
            let cancel = mine && (room.is_delivering(author, number) || file);
            if cancel || room.can_delete(self.rooms.self_id(), author) {
                let (label, glyph) = if cancel { ("Cancelar o envio", "\u{E711}") } else { ("Excluir a mensagem", "\u{E74D}") };
                let name = row.author.clone();
                menu.separator().danger(label, glyph, move |app, _| app.delete_message((author, number), cancel, file, (!mine).then_some(name)));
            }
        }
        self.open_menu(ctx, menu);
    }

    fn edit_direct(&mut self, id: u64, text: &str) -> Option<String> {
        self.direct.edit(id, text).err().map(str::to_owned)
    }

    /// (2.1.2) Apagar para os dois, numa conversa privada.
    fn delete_direct(&mut self, id: u64) {
        let dialog = Dialog::confirm("Excluir a mensagem?", "A mensagem some para você e para a outra pessoa. Quem já leu continua sabendo o que dizia.", "Excluir", true);
        self.confirm(dialog, move |app, _| {
            if let Err(problem) = app.direct.delete(id) {
                app.toasts.push(ToastKind::Warning, problem);
            }
        });
    }

    /// (2.1.2) Pergunta o texto novo de uma mensagem sua.
    fn edit_message(&mut self, id: String, old: String, direct: bool) {
        let dialog = Dialog {
            tile: Tile::Violet,
            glyph: "\u{E70F}",
            title: "Editar a mensagem".into(),
            message: "O texto novo aparece para todo mundo, marcado como editado.".into(),
            field: Some(Field { text: old, max: MAX_TEXT_LENGTH, ..Default::default() }),
            confirm: "Salvar".into(),
            cancel: "Cancelar".into(),
            danger: false,
        };
        let place = self.rooms.active().id();
        self.ask(dialog, move |app, _, text| {
            let Some((author, number)) = parse_message_id(&id) else { return };
            let problem = if direct {
                app.edit_direct(number, &text)
            } else {
                match app.rooms.server(place).and_then(|server| server.room()) {
                    Some(room) if author == app.rooms.self_id() => room.edit_message(number, &text),
                    _ => Some("O servidor ainda não abriu.".into()),
                }
            };
            if let Some(problem) = problem {
                app.toasts.push(ToastKind::Warning, problem);
            }
        });
    }

    /// `other`: o nome de quem escreveu, se não foi você.
    fn delete_message(&mut self, (author, id): (Uuid, u64), cancel: bool, file: bool, other: Option<String>) {
        let share = self.rooms.active().find_message(author, id).and_then(|m| m.file.as_ref()).map(|file| file.share.clone()).filter(|_| cancel);
        let dialog = if cancel {
            let text = if file {
                "O arquivo deixa de ser compartilhado e a mensagem some para todo mundo. Quem já baixou fica com a cópia."
            } else {
                "A mensagem some para todo mundo, inclusive para quem ainda não recebeu."
            };
            Dialog::confirm("Cancelar o envio?", text, "Cancelar o envio", true)
        } else {
            let text = match other {
                Some(name) => format!("A mensagem de {name} some para todo mundo do servidor."),
                None => "A mensagem some para todo mundo. Quem já leu continua sabendo o que dizia.".into(),
            };
            Dialog::confirm("Excluir a mensagem?", text, "Excluir", true)
        };
        let place = self.rooms.active().id();
        self.confirm(dialog, move |app, _| {
            if let Some(share) = &share {
                app.files.stop_sharing(share);
            }
            let problem = match app.rooms.server(place).and_then(|server| server.room()) {
                Some(room) => room.delete_message(author, id),
                None => Some("O servidor ainda não abriu.".into()),
            };
            if let Some(problem) = problem {
                app.toasts.push(ToastKind::Warning, problem);
            }
        });
    }

    fn join_invite(&mut self, id: &str) {
        let Some((author, number)) = parse_message_id(id) else { return };
        let caption = if self.in_direct() {
            self.direct.message(author, number).map(|m| m.text.clone())
        } else {
            self.rooms.active().find_message(author, number).map(|m| m.caption().to_owned())
        };
        let Some((code, invite)) = spaces::find_invite(caption.as_deref()) else { return };
        if let Some((server, title)) = self.rooms.server_by_secret(&invite.secret).map(|server| (server.id(), server.title().to_owned())) {
            self.show_server(server);
            return self.toasts.push(ToastKind::Info, format!("Você já está em {title}. Abri o servidor."));
        }
        let name = if invite.name.is_empty() { "um servidor".to_owned() } else { invite.name.clone() };
        let text = format!("Você vai entrar em \"{name}\". Quem tem o convite lê e escreve nele; as conversas ficam cifradas com a chave do servidor.");
        self.confirm(Dialog::confirm("Entrar no servidor?", text, "Entrar no servidor", false), move |app, _| {
            match app.rooms.join_invite_server(&mut app.store, &code, Link::default()) {
                Ok(id) => {
                    app.show_server(Some(id));
                    app.toasts.push(ToastKind::Success, format!("Você entrou em {name}. Quem estiver nele aparece em alguns segundos."));
                }
                Err(problem) => app.toasts.push(ToastKind::Warning, if problem.is_empty() { "Não deu para entrar no servidor.".into() } else { problem }),
            }
        });
    }

    fn go_to(&mut self, id: &str) {
        const GONE: &str = "Essa mensagem não está mais aqui.";
        if self.in_direct() {
            if !self.model.direct_chat.messages.iter().any(|message| message.id == id) {
                return self.toasts.push(ToastKind::Warning, GONE);
            }
            self.model.direct_chat.follow.jump = false;
            self.model.direct_chat.go_to = Some(id.to_owned());
            return;
        }
        let Some(message) = self.channel_message_at(id) else { return self.toasts.push(ToastKind::Warning, GONE) };
        let server = self.rooms.active();
        let channel = server.text_of(message).filter(|row| !server.is_current(row)).map(|row| row.channel.name.clone());
        if let Some(channel) = channel {
            self.rooms.active_mut().select_text(&mut self.store, Some(&channel), true);
            crate::room::view::fill(&self.rooms, &self.store.current, &Clock::local(), &mut self.model);
            self.hide_general();
            self.fill_files();
            self.fill_voices();
        }
        self.model.chat.follow.jump = false;
        self.model.chat.go_to = Some(id.to_owned());
    }

    /// O que a conversa pediu sobre o conteúdo dela.
    pub(super) fn content_action(&mut self, ctx: &Context, action: ChatAction) {
        let direct = self.in_direct();
        match action {
            ChatAction::Send(text) => self.send_chat(direct, &text),
            ChatAction::Typed => {
                let writing = !text::is_null_or_white_space(Some(&self.view(direct).composer));
                self.activity(direct, if writing { ChatActivity::Typing } else { ChatActivity::None });
            }
            ChatAction::Paste => self.paste(direct),
            ChatAction::React(id) => self.open_window(ReactionPicker::new(ctx, id)),
            ChatAction::ToggleReaction(id, emoji) => self.toggle_reaction(&id, emoji),
            ChatAction::Reply(id) => self.start_reply(&id),
            ChatAction::CancelReply => {
                self.compose(direct).reply = None;
                self.show_compose(direct);
            }
            ChatAction::RemoveAttachment => {
                self.compose(direct).image = None;
                self.show_compose(direct);
            }
            ChatAction::OpenImage(id) => self.open_viewer(&id),
            ChatAction::ImageMenu(id) => self.image_menu(ctx, &id),
            ChatAction::CardOf(id) => self.card_message = Some(id),
            ChatAction::RetryImage(id) => self.retry_image(&id),
            ChatAction::OpenLink(url) => {
                if let Err(problem) = self.platform.open(&url) {
                    log::warn(&format!("O link não abriu: {problem}"));
                }
            }
            ChatAction::Attach => self.attach_menu(ctx),
            ChatAction::Archive => self.open_archive(),
            ChatAction::Drop(paths) => self.attach_files(direct, paths),
            ChatAction::RemoveFile(id) => self.remove_file(direct, id),
            ChatAction::File(share, act) => self.file_action(ctx, &share, act),
            ChatAction::RecordVoice => self.record_voice(direct),
            ChatAction::PauseVoice => self.pause_recording(direct),
            ChatAction::StopVoice => self.stop_recording(),
            ChatAction::DiscardVoice => self.discard_voice(direct),
            ChatAction::SendVoice => self.send_voice(direct),
            ChatAction::StopLive => self.stop_broadcast(ctx),
            ChatAction::Voice(id, act) => self.voice_action(ctx, &id, act),
            ChatAction::Sticker(id, act) => self.chat_sticker_action(ctx, &id, act),
            ChatAction::RemoveSticker => {
                self.compose(direct).sticker = None;
                self.show_compose(direct);
            }
            ChatAction::JoinInvite(id) => self.join_invite(&id),
            ChatAction::WatchEmbed(id) => self.watch_embed(&id),
            ChatAction::CloseEmbed => self.close_embed(),
            ChatAction::PopOutEmbed => self.pop_out_embed(ctx),
            ChatAction::PlaceEmbed(rect) => self.embed_spot(rect),
            ChatAction::Vote(id, kick, yes) => self.vote(id, kick, yes),
            ChatAction::MessageMenu(id) => self.message_menu(ctx, &id),
            ChatAction::Pins => self.model.chat.info = Some(social::pinned(self.rooms.active(), self.rooms.pins(), &Clock::local())),
            ChatAction::Threads => self.model.chat.info = Some(social::threads(self.rooms.active(), &Clock::local())),
            ChatAction::Search if direct => self.search_direct(),
            ChatAction::Search => {
                let found = social::search(self.rooms.active(), &Clock::local(), &self.model.chat.search);
                if found.is_some() || self.model.chat.info.as_ref().is_some_and(|info| info.search) {
                    self.model.chat.info = found;
                }
            }
            ChatAction::GoTo(id) => self.go_to(&id),
            _ => log::info("Isso ainda não foi passado para esta versão."),
        }
    }
}

// ───────────────────────── Reagir ─────────────────────────

/// Os emojis para reagir a uma mensagem: os de sempre e os do servidor.
struct ReactionPicker {
    message: String,
    popover: Popover,
}

const CELL: f32 = 40.0;

impl ReactionPicker {
    fn new(ctx: &Context, message: String) -> Self {
        Self { message, popover: Popover::at_pointer(ctx, 8.0 * CELL + 16.0, 8.0) }
    }
}

impl Window for ReactionPicker {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _: &Context) -> bool {
        let server: Vec<(i32, crate::model::EmojiChoice)> = app
            .rooms
            .active()
            .rules()
            .filter(|_| !app.in_direct())
            .map(|rules| rules.emojis.values().map(|e| (e.reaction_index(), crate::model::EmojiChoice { code: e.code(), blob: e.icon.id.clone() })).collect())
            .unwrap_or_default();
        let mut chosen = None;
        let popover = &mut self.popover;
        let closed = app.shell.overlay(ui, |ui, theme, gradients| {
            popover.show(ui, theme, gradients, |ui, gradients| {
                let gap = if server.is_empty() { 0.0 } else { 9.0 };
                let height = CELL + gap + server.len().div_ceil(8) as f32 * CELL;
                let (area, _) = ui.allocate_exact_size(vec2(8.0 * CELL, height), Sense::hover());
                for (index, emoji) in REACTION_EMOJIS.iter().enumerate() {
                    let cell = Rect::from_min_size(area.min + vec2(index as f32 * CELL, 0.0), vec2(CELL, CELL));
                    let response = widgets::hit(ui, cell);
                    if response.hovered() {
                        ui.painter().rect_filled(cell, 10.0, solid(theme, "SurfaceHover"));
                    }
                    ui.painter().label(cell.center(), Align2::CENTER_CENTER, *emoji, font(20.0, Weight::Regular), solid(theme, "Text"));
                    if response.clicked() {
                        chosen = Some(index as i32);
                    }
                }
                if gap > 0.0 {
                    widgets::divider(ui, theme, Rect::from_min_size(area.min + vec2(0.0, CELL + 4.0), vec2(area.width(), 1.0)));
                }
                for (index, (reaction, emoji)) in server.iter().enumerate() {
                    let at = area.min + vec2((index % 8) as f32 * CELL, CELL + gap + (index / 8) as f32 * CELL);
                    if emoji_button(ui, theme, gradients, Rect::from_min_size(at, vec2(CELL, CELL)), emoji) {
                        chosen = Some(*reaction);
                    }
                }
            })
        });
        if let Some(emoji) = chosen {
            app.toggle_reaction(&self.message, emoji);
        }
        !closed && chosen.is_none()
    }
}
