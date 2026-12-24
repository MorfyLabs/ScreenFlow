//! Encaminhar uma mensagem para outras conversas. O conteúdo é mandado de novo pelo caminho normal de cada destino (nas
//! privadas, cifrado com uma chave nova), sem a citação e sem dizer de quem nem de onde era.

use crate::i18n::PainterTr as _;
use super::App;
use super::files::PendingFile;
use super::windows::Window;
use crate::pictures::Prepared;
use crate::room::rows;
use crate::room::server::Extras;
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::dialog::{self, Head};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Context, CursorIcon, Key, Rect, Sense, Ui, pos2, vec2};
use screenflow_room::attachments::{ChatFile, ChatSticker, ChatVoice};
use screenflow_room::direct::{self, DirectImage, DirectPayload};
use screenflow_room::packet::{ChatImage, RoomChatMessage};
use std::path::PathBuf;
use uuid::Uuid;

/// Para quantas conversas dá para encaminhar de uma vez.
pub(super) const MAX_DESTINATIONS: usize = 10;

/// Para onde a mensagem pode ir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Person(Uuid),
    /// Um canal de texto: o servidor (nada: a sala da rede) e a chave do canal.
    Channel(Option<Uuid>, String),
}

#[derive(Clone)]
pub(super) struct Destination {
    pub target: Target,
    pub name: String,
    pub detail: String,
}

/// O que vai junto do texto, já aberto (sem a cifra de onde veio).
#[derive(Clone)]
enum Media {
    Text,
    Image { data: Vec<u8>, width: i32, height: i32 },
    Voice { data: Vec<u8>, meta: ChatVoice },
    Sticker { data: Vec<u8>, meta: ChatSticker },
    /// Um arquivo que está neste PC: é compartilhado de novo daqui.
    File { path: PathBuf, file: ChatFile },
}

#[derive(Clone)]
pub(super) struct Content {
    text: String,
    media: Media,
}

struct ForwardPicker {
    content: Content,
    destinations: Vec<Destination>,
    chosen: Vec<Target>,
}

impl App {
    /// Abre a escolha das conversas para onde a mensagem vai. O conteúdo é guardado agora: a mensagem pode ser apagada
    /// ou a conversa trocada antes de confirmar.
    pub(super) fn start_forward(&mut self, id: &str) {
        let Some(message) = self.message_at(id) else { return };
        match self.forward_content(id, &message) {
            Ok(content) => {
                let destinations = self.forward_destinations();
                self.open_window(ForwardPicker { content, destinations, chosen: Vec::new() });
            }
            Err(problem) => self.toasts.push(ToastKind::Info, problem),
        }
    }

    pub(super) fn forward_content(&mut self, id: &str, message: &RoomChatMessage) -> Result<Content, String> {
        const MISSING: &str = "Isso ainda não chegou neste PC. Espere baixar e encaminhe de novo.";
        let text = message.caption().to_owned();
        let open = |app: &App, blob: &str, key: Option<&[u8]>| {
            let data = app.rooms.blob(blob)?;
            match key {
                Some(key) => direct::open_blob(&data, key),
                None => Some(data.to_vec()),
            }
        };
        // Um arquivo vem antes da imagem: a imagem dele é só a prévia.
        let media = if let Some(file) = &message.file {
            // Um GIF recebido toca sem ser baixado: vale a cópia dele na pasta dos GIFs.
            let path = self.files.local(&file.share).or_else(|| self.files.gif(&file.share)?.1).ok_or("Baixe o arquivo antes de encaminhar.")?;
            Media::File { path, file: file.clone() }
        } else if let Some(voice) = &message.voice {
            let data = open(self, &voice.id, voice.key.as_deref()).ok_or(MISSING)?;
            Media::Voice { data, meta: voice.clone() }
        } else if let Some(sticker) = &message.sticker {
            let data = open(self, &sticker.id, sticker.key.as_deref()).ok_or(MISSING)?;
            Media::Sticker { data, meta: sticker.clone() }
        } else if let Some(image) = &message.image {
            let (width, height) = (image.width, image.height);
            let data = self.image_of(id).and_then(|shown| self.image_bytes(&shown)).ok_or(MISSING)?;
            Media::Image { data, width, height }
        } else if text.is_empty() {
            return Err("Não há o que encaminhar nessa mensagem.".into());
        } else {
            Media::Text
        };
        Ok(Content { text, media })
    }

    /// As conversas privadas e os canais de texto em que dá para escrever agora.
    pub(super) fn forward_destinations(&self) -> Vec<Destination> {
        let mut all: Vec<Destination> = self
            .direct
            .forward_contacts()
            .into_iter()
            .map(|(id, name)| Destination { target: Target::Person(id), name, detail: "Mensagem direta".into() })
            .collect();
        all.sort_by(|a, b| rows::by_name(&a.name, &b.name));
        let has_spaces = !self.rooms.spaces().is_empty();
        for server in self.rooms.servers() {
            // A sala da rede escondida (ou com servidores na lista) não tem conversa na tela: nada vai para lá.
            if server.error().is_some() || (server.id().is_none() && (self.hide_network_room || has_spaces)) {
                continue;
            }
            // Os servidores não têm o "geral".
            for row in server.text_channels().filter(|row| !(server.is_space() && row.channel.is_default())) {
                all.push(Destination {
                    target: Target::Channel(server.id(), row.channel.key()),
                    name: format!("#{}", server.display_name(&row.channel)),
                    detail: server.title().to_owned(),
                });
            }
        }
        all
    }

    /// Manda para cada destino. O que não foi é dito com o nome dele.
    pub(super) fn forward_to(&mut self, content: Content, targets: Vec<Destination>) {
        let Media::File { path, file } = &content.media else {
            return self.deliver(&content, &targets, None);
        };
        // O arquivo é conferido fora da tela (pode ser grande) antes de ser compartilhado.
        let (path, original) = (path.clone(), file.clone());
        let video = self.platform.video_preview();
        self.toasts.push(ToastKind::Info, format!("Conferindo \"{}\" antes de encaminhar…", original.name));
        self.jobs.run(
            "encaminhar arquivo",
            move || PendingFile::ready_from(&path, &original.name, video),
            move |app, _, ready| match ready {
                Ok(pending) => app.deliver(&content, &targets, Some(&pending)),
                Err(problem) => app.toasts.push(ToastKind::Warning, problem),
            },
        );
    }

    fn deliver(&mut self, content: &Content, targets: &[Destination], file: Option<&PendingFile>) {
        let mut sent: Vec<&str> = Vec::new();
        for destination in targets {
            match self.deliver_one(content, &destination.target, file) {
                Ok(()) => sent.push(&destination.name),
                Err(problem) => self.toasts.push(ToastKind::Warning, format!("Não foi para {}: {problem}", destination.name)),
            }
        }
        match sent.as_slice() {
            [] => {}
            [one] => self.toasts.push(ToastKind::Success, format!("Encaminhada para {one}.")),
            many => self.toasts.push(ToastKind::Success, format!("Encaminhada para {} conversas.", many.len())),
        }
    }

    fn deliver_one(&mut self, content: &Content, target: &Target, pending: Option<&PendingFile>) -> Result<(), String> {
        const NOT_STORED: &str = "não deu para guardar neste PC.";
        let text = content.text.as_str();
        let file = match (&content.media, pending) {
            (Media::File { file, .. }, Some(pending)) => {
                let peer = match target {
                    Target::Person(peer) => Some(*peer),
                    Target::Channel(..) => None,
                };
                let networks = self.platform.networks();
                let me = (self.rooms.self_id(), self.store.current.device_name.clone());
                let shared = self.files.share(pending, peer, (me.0, &me.1), &networks)?;
                if shared.hash != file.hash {
                    self.files.stop_sharing(&shared.share);
                    return Err("o arquivo neste PC mudou desde que chegou.".into());
                }
                Some(shared)
            }
            _ => None,
        };
        let preview: Option<&Prepared> = pending.and_then(|pending| pending.preview.as_ref());
        match target {
            Target::Person(peer) => {
                let mut payload = DirectPayload { file, forwarded: true, ..DirectPayload::text(text) };
                let image = match &content.media {
                    Media::Image { data, width, height } => Some((data.as_slice(), *width, *height)),
                    _ => preview.map(|p| (p.data.as_slice(), p.width as i32, p.height as i32)),
                };
                if let Some((data, width, height)) = image {
                    let (blob_id, size, key) = self.seal(data).ok_or(NOT_STORED)?;
                    payload.image = Some(DirectImage { blob_id, size, width, height, key });
                }
                if let Media::Voice { data, meta } = &content.media {
                    let (id, size, key) = self.seal(data).ok_or(NOT_STORED)?;
                    payload.voice = Some(ChatVoice { id, size, key: Some(key), ..meta.clone() });
                }
                if let Media::Sticker { data, meta } = &content.media {
                    let (id, size, key) = self.seal(data).ok_or(NOT_STORED)?;
                    payload.sticker = Some(ChatSticker { id, size, key: Some(key), ..meta.clone() });
                }
                self.direct.send_to(*peer, &payload)
            }
            Target::Channel(server, channel) => {
                let put = |app: &App, data: &[u8]| app.rooms.blobs().and_then(|blobs| blobs.put(data.to_vec())).ok_or(NOT_STORED);
                let mut extras = Extras { file, ..Default::default() };
                let image = match &content.media {
                    Media::Image { data, width, height } => Some((data.as_slice(), *width, *height)),
                    _ => preview.map(|p| (p.data.as_slice(), p.width as i32, p.height as i32)),
                };
                if let Some((data, width, height)) = image {
                    extras.image = Some(ChatImage { id: put(self, data)?, size: data.len() as i32, width, height });
                }
                if let Media::Voice { data, meta } = &content.media {
                    extras.voice = Some(ChatVoice { id: put(self, data)?, size: data.len() as i32, key: None, ..meta.clone() });
                }
                if let Media::Sticker { data, meta } = &content.media {
                    extras.sticker = Some(ChatSticker { id: put(self, data)?, size: data.len() as i32, key: None, ..meta.clone() });
                }
                self.rooms.server(*server).ok_or("o servidor saiu da lista.")?.forward(channel, text, extras)
            }
        }
    }
}

impl Window for ForwardPicker {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _: &Context) -> bool {
        let message = if self.destinations.is_empty() {
            "Ainda não há outra conversa: entre num servidor ou comece uma mensagem direta.".to_owned()
        } else {
            format!("Escolha até {MAX_DESTINATIONS} conversas. Vai como \"Encaminhada\", sem dizer de quem era.")
        };
        let confirm = match self.chosen.len() {
            0 | 1 => "Encaminhar".to_owned(),
            n => format!("Encaminhar ({n})"),
        };
        let head = Head { tile: Tile::Cyan, glyph: "\u{E72D}", title: "Encaminhar mensagem", message: &message, confirm: &confirm, cancel: "Cancelar", width: 460.0 };
        let (destinations, chosen) = (&self.destinations, &mut self.chosen);
        let mut answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, !chosen.is_empty(), |ui, gradients| {
                for destination in destinations {
                    let picked = chosen.iter().position(|target| *target == destination.target);
                    if destination_row(ui, theme, gradients, destination, picked.is_some()) {
                        match picked {
                            Some(at) => {
                                chosen.remove(at);
                            }
                            None if chosen.len() < MAX_DESTINATIONS => chosen.push(destination.target.clone()),
                            None => {}
                        }
                    }
                }
            })
        });
        if answer.is_none() && !self.chosen.is_empty() && ui.input(|i| i.key_pressed(Key::Enter)) {
            answer = Some(true);
        }
        if answer == Some(true) {
            let targets = self.destinations.iter().filter(|d| self.chosen.contains(&d.target)).cloned().collect();
            app.forward_to(self.content.clone(), targets);
        }
        answer.is_none()
    }
}

/// Uma conversa na lista, marcada ou não. Verdadeiro: clicaram nela.
fn destination_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, destination: &Destination, picked: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if picked || response.hovered() {
        ui.painter().rect_filled(rect, 10.0, solid(theme, if picked { "AccentSoft" } else { "SurfaceHover" }));
    }
    let face = Rect::from_min_size(pos2(rect.min.x + 8.0, rect.center().y - 16.0), vec2(32.0, 32.0));
    match &destination.target {
        Target::Person(id) => avatar::paint(ui.painter(), gradients, face, &Avatar { name: &destination.name, palette: rows::palette(*id), photo: None, font_size: 13.0 }),
        Target::Channel(..) => form::tile(ui, theme, face, Tile::Accent, "\u{E8BD}", 14.0, 9.0),
    }
    let x = face.max.x + 10.0;
    let room = rect.max.x - 40.0 - x;
    widgets::text_trimmed(ui, pos2(x, rect.center().y - 17.0), &destination.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
    widgets::text_trimmed(ui, pos2(x, rect.center().y + 2.0), &destination.detail, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), room);
    if picked {
        ui.painter().label(pos2(rect.max.x - 20.0, rect.center().y), Align2::CENTER_CENTER, "\u{E73E}", icon(14.0), solid(theme, "AccentText"));
    }
    response.clicked()
}
