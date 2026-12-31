//! A conversa de um canal (`ConversationCard` de `ChatPage.xaml`) e a coluna dos membros (`PeopleCard`): o topo com o
//! canal e a busca, as mensagens agrupadas por autor com a linha do dia, a caixa de escrever e, à direita, a atividade e
//! as pessoas agrupadas pelo cargo.

pub(crate) use popups::emoji_button;

mod file;
mod info;
mod popups;
mod row;
pub(crate) use row::gif_frame;
mod sticker;
mod strips;
mod voice;

use crate::i18n::tr;
use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::model::{Activity, Blocked, Card, ChatView, Delivery, DirectPerson, Follow, MemberRow};
use crate::theme::{Theme, tokens};
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, Lines, Wrap, glyph, solid};
use egui::{Align, Align2, Color32, FontId, Galley, Key, KeyboardShortcut, Modifiers, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use screenflow_room::text;
use std::sync::Arc;

/// O máximo de letras de uma mensagem, e a partir de quantas o contador aparece.
const MAX_LENGTH: usize = 500;
const COUNTER_FROM: usize = 400;
/// A altura do campo de escrever: uma linha, e o máximo antes de rolar.
const FIELD_MIN: f32 = 34.0;
const FIELD_MAX: f32 = 132.0;
/// O recuo do texto dos lados do campo.
const FIELD_PADDING: f32 = 10.0;
/// A folga do fim em que a conversa ainda conta como parada na última mensagem.
const END_MARGIN: f32 = 24.0;

/// O que dá para fazer com um arquivo do chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAct {
    Download,
    Pause,
    Resume,
    Cancel,
    Open,
    /// Assistir o vídeo pela prévia.
    Play,
    Show,
    Stop,
    Import,
    Menu,
}

/// O que dá para fazer com uma mensagem de voz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceAct {
    /// Tocar, pausar, continuar ou pedir o arquivo de novo.
    Toggle,
    /// Pular para um ponto, em milésimos.
    Seek(u16),
    Back,
    Forward,
    Speed,
    Menu,
}

/// O que dá para fazer com uma figurinha de uma mensagem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickerAct {
    Sound,
    Repeat,
    Retry,
    Menu,
}

/// O que foi pedido na conversa.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatAction {
    /// O Parar do aviso de transmissão.
    StopLive,
    /// Mandar este texto. Ele só sai da caixa de escrever depois que a mensagem foi aceita.
    Send(String),
    Attach,
    /// Abrir a pasta do chat guardado.
    Archive,
    Stickers,
    Gifs,
    RecordVoice,
    PauseVoice,
    /// Parar e ouvir antes de mandar.
    StopVoice,
    DiscardVoice,
    SendVoice,
    /// Um botão do player de uma mensagem de voz.
    Voice(String, VoiceAct),
    Sticker(String, StickerAct),
    RemoveSticker,
    Pins,
    Threads,
    Notifications,
    TogglePeople,
    React(String),
    /// Pôr ou tirar esta reação.
    ToggleReaction(String, i32),
    Reply(String),
    CancelReply,
    RemoveAttachment,
    OpenImage(String),
    ImageMenu(String),
    /// O menu de um cartão vem a seguir: ele está nesta mensagem.
    CardOf(String),
    /// Pedir de novo uma imagem que não chegou (o arquivo dela).
    RetryImage(String),
    /// Abrir um endereço no navegador.
    OpenLink(String),
    /// Arquivos soltos na conversa.
    Drop(Vec<std::path::PathBuf>),
    RemoveFile(u64),
    /// Um botão do cartão de um arquivo.
    File(String, FileAct),
    JoinInvite(String),
    MessageMenu(String),
    /// O texto da caixa de escrever mudou.
    Typed,
    /// Ctrl+V sem texto: uma imagem ou arquivos copiados.
    Paste,
    /// Procurar o que está escrito na busca.
    Search,
    /// Ir até uma mensagem da lista.
    GoTo(String),
    OpenProfile(String),
    PersonMenu(String),
    MessageMember(String),
    WatchActivity(String),
    /// "Apagar a conversa deste PC" no cartão da pessoa.
    RemoveConversation,
    /// Os botões do cartão de um servidor que não está funcionando.
    ConnectServer,
    EditServer,
    RemoveServer,
    /// Os botões de um link que toca aqui dentro, e onde o player fica neste quadro.
    WatchEmbed(String),
    CloseEmbed,
    PopOutEmbed,
    PlaceEmbed(Rect),
    /// O voto numa enquete (a de expulsão, ou a de administração) e se é "sim".
    Vote(uuid::Uuid, bool, bool),
    AcceptKey,
    KeepKey,
    Dial,
    PrivateRoom,
}

/// Ícones da conversa.
mod g {
    pub const PIN: &str = "\u{E718}";
    pub const THREADS: &str = "\u{E8F2}";
    pub const EMOJI: &str = "\u{E76E}";
    pub const REPLY: &str = "\u{E97A}";
    pub const SEND: &str = "\u{E724}";
    pub const MESSAGE: &str = "\u{E8BD}";
    pub const LOCK: &str = "\u{E72E}";
    pub const PENDING: &str = "\u{E823}";
    pub const SENT: &str = "\u{E73E}";
    pub const DELIVERED: &str = "\u{E930}";
    pub const DOWN: &str = "\u{E74B}";
    pub const WARNING: &str = "\u{E7BA}";
}

/// Desenha a conversa e, se aberta, a coluna dos membros na caixa toda.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, chat: &mut ChatView) -> Vec<ChatAction> {
    let mut actions = Vec::new();
    let full = ui.max_rect();
    if let Some(card) = &chat.blocked {
        blocked(ui, theme, gradients, full, card, &mut actions);
        return actions;
    }
    let people = (chat.people_width > 0.0).then(|| Rect::from_min_max(pos2(full.max.x - chat.people_width, full.min.y), full.max));
    let card = Rect::from_min_max(full.min, pos2(people.map_or(full.max.x, |p| p.min.x), full.max.y));
    ui.painter().rect_filled(card, 0.0, solid(theme, "ChatGlass"));

    let header = Rect::from_min_size(card.min, vec2(card.width(), 48.0));
    self::header(ui, theme, gradients, header, chat, &mut actions);
    widgets::divider(ui, theme, Rect::from_min_size(pos2(header.min.x, header.max.y - 1.0), vec2(header.width(), 1.0)));

    popups::keys(ui, chat);
    let block = Block::measure(ui, theme, card.width(), chat);
    let composer = Rect::from_min_max(pos2(card.min.x, card.max.y - block.height()), card.max);
    let list = Rect::from_min_max(pos2(card.min.x, header.max.y), pos2(card.max.x, composer.min.y));
    messages(ui, theme, gradients, list, chat, &mut actions);
    self::composer(ui, theme, gradients, composer, &block, chat, &mut actions);
    popups::show(ui, theme, gradients, chat);
    info::show(ui, theme, card, chat, &mut actions);

    if let Some(people) = people {
        match &chat.direct {
            Some(person) => profile(ui, theme, gradients, people, person, &mut actions),
            None => self::people(ui, theme, gradients, people, chat, &mut actions),
        }
    }
    actions
}

/// O cartão no lugar da conversa quando a sala não está funcionando (`ErrorPanel`).
fn blocked(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, full: Rect, blocked: &Blocked, actions: &mut Vec<ChatAction>) {
    let card = &blocked.card;
    let slot = full.shrink(16.0);
    let left = slot.min.x + 29.0;
    let text_left = left + 44.0 + 18.0;
    let width = slot.max.x - 29.0 - text_left;
    let title = layout(ui, &card.title, font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"), width);
    let text = Lines::new(ui, &card.text, Wrap::left(width, font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "TextMuted"), 21.0));
    let has_buttons = blocked.connect || blocked.edit.is_some() || blocked.remove;
    let text_bottom = title.size().y + 6.0 + text.height();
    let content = (text_bottom + if has_buttons { 18.0 + tokens::CONTROL_HEIGHT } else { 0.0 }).max(44.0);
    let rect = Rect::from_min_size(slot.min, vec2(slot.width(), content + 58.0));
    let top = rect.min.y + 29.0;
    ui.painter().rect(rect, tokens::RADIUS_XL, solid(theme, "CardGlass"), Stroke::new(1.0, solid(theme, "AmberSoft")), egui::StrokeKind::Inside);
    form::tile(ui, theme, Rect::from_min_size(pos2(left, top), vec2(44.0, 44.0)), Tile::Amber, g::WARNING, 19.0, 12.0);
    let title_height = title.size().y;
    ui.painter().galley(pos2(text_left, top), title, Color32::PLACEHOLDER);
    text.paint(ui.painter(), pos2(text_left, top + title_height + 6.0));
    let (mut x, y) = (text_left, top + text_bottom + 18.0);
    let mut slot = |ui: &Ui, label: &str, min: f32| {
        let w = widgets::button_width(ui, label, 14.0, 18.0).max(min);
        let rect = Rect::from_min_size(pos2(x, y), vec2(w, tokens::CONTROL_HEIGHT));
        x += w + 10.0;
        rect
    };
    if blocked.connect {
        let rect = slot(ui, "Conectar", 120.0);
        if widgets::primary_button(ui, theme, gradients, rect, "Conectar", 14.0).clicked() {
            actions.push(ChatAction::ConnectServer);
        }
    }
    if let Some(label) = blocked.edit {
        let rect = slot(ui, label, 0.0);
        if widgets::button(ui, theme, rect, label, 14.0).clicked() {
            actions.push(ChatAction::EditServer);
        }
    }
    if blocked.remove {
        let rect = slot(ui, "Remover da lista", 0.0);
        if widgets::ghost_button(ui, theme, rect, "Remover da lista", 14.0).clicked() {
            actions.push(ChatAction::RemoveServer);
        }
    }
}

// ───────────────────────── Topo ─────────────────────────

/// O botão que abre e fecha a coluna da direita, aceso enquanto ela está aberta.
fn people_toggle(ui: &mut Ui, theme: &Theme, toggle: Rect, chat: &ChatView, tooltip: &str, actions: &mut Vec<ChatAction>) {
    let open = chat.people_width > 0.0;
    if open {
        ui.painter().rect_filled(toggle, 10.0, solid(theme, "AccentSoft"));
        ui.painter().rect_stroke(toggle, 10.0, Stroke::new(1.0, solid(theme, "AccentBorder")), egui::StrokeKind::Inside);
    }
    let toggle_ink = open.then(|| solid(theme, "AccentText"));
    if widgets::icon_button_ink(ui, theme, toggle, glyph::PEOPLE, 14.0, tooltip, toggle_ink).clicked() {
        actions.push(ChatAction::TogglePeople);
    }
}

/// O topo de uma mensagem direta: a foto pequena com a bolinha, o nome e "cifrada · onde está". Sem fixadas, conversas,
/// avisos nem busca: só o botão do cartão da pessoa.
fn direct_header(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, inner: Rect, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let cy = inner.center().y;
    let toggle = Rect::from_min_size(pos2(inner.max.x - 32.0, cy - 16.0), vec2(32.0, 32.0));
    people_toggle(ui, theme, toggle, chat, "Mostrar ou esconder quem é a pessoa da conversa", actions);
    let search = Rect::from_min_size(pos2(toggle.min.x - 8.0 - 150.0, cy - 15.0), vec2(150.0, 30.0));
    let typed = widgets::text_box(ui, theme, search, &mut chat.search, "🔍 Buscar na conversa", 12.5, vec2(10.0, 4.0))
        .hint("Enter vai à mensagem anterior que bate; Esc limpa");
    if typed.changed() || (typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
        if typed.changed() {
            chat.search_at.clear();
        } else {
            chat.search_enter = true;
            typed.request_focus();
        }
        actions.push(ChatAction::Search);
    }
    if typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        chat.search.clear();
    }
    let mut limit = search.min.x - 8.0;
    let Some(person) = &chat.direct else { return };
    if let Some(call) = chat.call.filter(|_| person.has_key) {
        let (room, room_tip) = if call.hosting {
            ("👥 Convidar para a sala", format!("Convida {} para a sala privada que você criou", person.name))
        } else {
            ("👥 Criar sala privada", format!("Cria uma sala privada de voz e convida {}", person.name))
        };
        let dial_tip = if call.busy { "Você já está numa chamada".to_owned() } else { format!("Ligar para {} (chamada de voz cifrada)", person.name) };
        let list = [(room, room_tip, call.hosting || !call.busy, ChatAction::PrivateRoom), ("📞 Ligar", dial_tip, !call.busy, ChatAction::Dial)];
        for (label, tip, enabled, action) in list {
            let width = widgets::button_width(ui, label, 12.5, 12.0);
            let rect = Rect::from_min_size(pos2(limit - width, cy - 15.0), vec2(width, 30.0));
            let response = ui.add_enabled_ui(enabled, |ui| widgets::button(ui, theme, rect, label, 12.5)).inner;
            if response.hint(&tip).on_disabled_hover_text(&tip).clicked() {
                actions.push(action);
            }
            limit = rect.min.x - 8.0;
        }
    }
    let face = Rect::from_min_size(pos2(inner.min.x, cy - 11.0), vec2(22.0, 22.0));
    let photo = gradients.photo(&person.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: person.palette, photo, font_size: 9.0 });
    let status = if person.online { avatar::Status::Online } else { avatar::Status::Invisible };
    avatar::status_dot(ui.painter(), theme, face, status, "ChatGlass", 8.0, 2.0);
    let title_x = face.max.x + 9.0;
    let title = widgets::raw_trimmed(ui, pos2(title_x, cy - 9.5), &person.name, font(14.5, Weight::DisplayBold), solid(theme, "Text"), 220.0f32.min(limit - title_x));
    let topic = if person.has_key { format!("cifrada · {}", person.status_text) } else { person.status_text.clone() };
    let mut x = topic_divider(ui, theme, title.max.x, cy);
    let subtle = solid(theme, "TextSubtle");
    if person.has_key {
        let lock = widgets::text(ui, pos2(x, cy), Align2::LEFT_CENTER, g::LOCK, icon(11.0), subtle);
        x = lock.max.x + 5.0;
    }
    if limit - x > 20.0 {
        let r = widgets::raw_trimmed(ui, pos2(x, cy - 8.0), &topic, font(12.0, Weight::Regular), subtle, limit - x);
        widgets::hit(ui, r).on_hover_text(topic.as_str());
    }
}

/// A linha fina entre o nome e o assunto. Devolve onde o assunto começa.
fn topic_divider(ui: &Ui, theme: &Theme, title_end: f32, cy: f32) -> f32 {
    let line = Rect::from_min_size(pos2(title_end + 12.0, cy - 9.0), vec2(1.0, 18.0));
    widgets::divider(ui, theme, line);
    line.max.x + 10.0
}

fn header(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let inner = Rect::from_min_max(pos2(rect.min.x + 16.0, rect.min.y), pos2(rect.max.x - 12.0, rect.max.y));
    if chat.direct.is_some() {
        direct_header(ui, theme, gradients, inner, chat, actions);
        return;
    }
    let cy = inner.center().y;
    // A direita: fixadas, conversas, avisos, membros e a busca.
    let search = Rect::from_min_size(pos2(inner.max.x - 170.0, cy - 15.0), vec2(170.0, 30.0));
    let typed = widgets::text_box(ui, theme, search, &mut chat.search, "🔍 Buscar no servidor", 12.5, vec2(10.0, 4.0))
        .hint("Procura no texto e no nome de quem escreveu, em todos os canais (Enter abre a lista; Esc fecha)");
    if typed.changed() || (typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
        actions.push(ChatAction::Search);
    }
    if typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        chat.search.clear();
        chat.info = None;
    }
    let mut right = search.min.x - 8.0;
    let mut button = |w: f32| {
        right -= w;
        Rect::from_min_size(pos2(right, cy - 16.0), vec2(w, 32.0))
    };
    let toggle = button(32.0);
    let notify = button(32.0);
    let threads = button(32.0);
    let pins = button(32.0);
    let tip = if chat.space { "Mostrar ou esconder quem está no servidor" } else { "Mostrar ou esconder quem está na rede" };
    people_toggle(ui, theme, toggle, chat, tip, actions);
    if widgets::icon_button(ui, theme, notify, if chat.silent { "\u{E7ED}" } else { glyph::BELL }, 14.0, &chat.notify_tip).clicked() {
        actions.push(ChatAction::Notifications);
    }
    if widgets::icon_button(ui, theme, threads, g::THREADS, 14.0, "Tópicos: mensagens com respostas").clicked() {
        actions.push(ChatAction::Threads);
    }
    if widgets::icon_button(ui, theme, pins, g::PIN, 14.0, "Mensagens fixadas").clicked() {
        actions.push(ChatAction::Pins);
    }
    let mut limit = pins.min.x - 8.0;
    if let Some(connected) = chat.vps {
        let text = if connected { "Na VPS" } else { "Reconectando…" };
        let f = font(12.0, Weight::SemiBold);
        let width = widgets::text_width(ui, text, f.clone()) + 36.0;
        let pill = Rect::from_min_size(pos2(limit - width, cy - 13.0), vec2(width, 26.0));
        if pill.min.x > inner.min.x + 200.0 {
            widgets::pill(ui, pill, solid(theme, "SurfaceRaised"), solid(theme, "Border"));
            // As três barrinhas; reconectando, elas piscam.
            let ink = solid(theme, if connected { "Accent" } else { "Amber" });
            let ink = if connected {
                ink
            } else {
                ui.ctx().request_repaint_after_secs(0.05);
                ink.gamma_multiply(0.6 + 0.4 * (ui.input(|i| i.time) * 8.0).sin() as f32)
            };
            for (i, h) in [4.0, 7.0, 11.0].into_iter().enumerate() {
                let x = pill.min.x + 11.0 + 5.0 * i as f32;
                ui.painter().rect_filled(Rect::from_min_max(pos2(x, cy + 5.5 - h), pos2(x + 3.0, cy + 5.5)), 1.0, ink);
            }
            widgets::text(ui, pos2(pill.min.x + 29.0, cy), Align2::LEFT_CENTER, text, f, solid(theme, "TextMuted"));
            let tip = if connected { "Conectado ao servidor do ScreenFlow (a VPS)." } else { "Sem resposta do servidor do ScreenFlow (a VPS). Tentando de novo." };
            widgets::hit(ui, pill).hint(tip);
            limit = pill.min.x - 8.0;
        }
    }
    if let Some(archive) = &chat.archive {
        let f = font(12.0, Weight::SemiBold);
        let width = widgets::text_width(ui, archive.text, f.clone()) + 24.0 + 19.0 + 2.0;
        let pill = Rect::from_min_size(pos2(limit - width, cy - 13.0), vec2(width, 26.0));
        // Numa janela estreita o nome do canal vale mais.
        if pill.min.x > inner.min.x + 200.0 {
            let (ink, fill, border) = if archive.problem { ("Amber", "AmberSoft", "AmberSoft") } else { ("AccentText", "AccentSoft", "AccentBorder") };
            widgets::pill(ui, pill, solid(theme, fill), solid(theme, border));
            ui.painter().label(pos2(pill.min.x + 19.0, cy), Align2::CENTER_CENTER, "\u{E753}", icon(12.0), solid(theme, ink));
            widgets::text(ui, pos2(pill.min.x + 32.0, cy), Align2::LEFT_CENTER, archive.text, f, solid(theme, ink));
            if widgets::hit(ui, pill).hint(&archive.tip).clicked() {
                actions.push(ChatAction::Archive);
            }
            limit = pill.min.x - 8.0;
        }
    }
    // A esquerda: # nome | assunto.
    let hash = widgets::text(ui, pos2(inner.min.x, cy - 1.0), Align2::LEFT_CENTER, "#", font(20.0, Weight::Regular), solid(theme, "TextSubtle"));
    let title_x = hash.max.x + 7.0;
    let title = widgets::raw_trimmed(ui, pos2(title_x, cy - 9.5), &chat.title, font(14.5, Weight::DisplayBold), solid(theme, "Text"), 220.0f32.min(limit - title_x));
    let topic_x = topic_divider(ui, theme, title.max.x, cy);
    if !chat.topic.is_empty() && limit - topic_x > 20.0 {
        let r = widgets::raw_trimmed(ui, pos2(topic_x, cy - 8.0), &chat.topic, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), limit - topic_x);
        widgets::hit(ui, r).on_hover_text(chat.topic.as_str());
    }
}

// ───────────────────────── Mensagens ─────────────────────────

fn layout(ui: &Ui, value: &str, font: FontId, fill: Color32, width: f32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout(tr(value).into_owned(), font, fill, width.max(1.0)))
}

/// O texto escrito por alguém: nunca é traduzido.
fn layout_raw(ui: &Ui, value: &str, font: FontId, fill: Color32, width: f32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout(value.to_owned(), font, fill, width.max(1.0)))
}

fn messages(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let hidden = chat.restriction.as_ref().is_some_and(|r| r.hidden);
    let area = ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect);
        widgets::scroll(ui, "mensagens").stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            if let Some(person) = &chat.direct {
                if person.has_key {
                    lock_line(ui, theme, rect);
                }
                if chat.messages.is_empty() {
                    direct_empty(ui, theme, rect, &person.name);
                }
            }
            ui.add_space(8.0);
            for message in chat.messages.iter().filter(|_| !hidden) {
                if !message.day_text.is_empty() {
                    day_line(ui, theme, rect, &message.day_text);
                }
                if message.show_header {
                    ui.add_space(14.0);
                }
                let slot = row::show(ui, theme, gradients, rect, message, actions);
                if chat.go_to.as_ref() == Some(&message.id) {
                    ui.scroll_to_rect(slot, Some(Align::Center));
                }
            }
            ui.add_space(10.0);
            if chat.follow.jump {
                ui.scroll_to_cursor_animation(Some(Align::BOTTOM), egui::style::ScrollAnimation::none());
            }
        })
    });
    let area = area.inner;
    if chat.go_to.take().is_some() {
        chat.follow.jump = false;
    }
    if chat.follow.jump {
        // O lugar certo só vale no próximo desenho: este, ainda no lugar antigo, nem chega a aparecer.
        chat.follow = Follow { at_end: true, jump: false, fresh: false };
        ui.ctx().request_discard("a conversa foi para a última mensagem");
        return;
    }
    chat.follow.at_end = area.state.clamped_offset().y >= area.content_size.y - area.inner_rect.height() - END_MARGIN;
    chat.follow.fresh &= !chat.follow.at_end;
    if chat.messages.is_empty()
        && chat.direct.is_none()
        && !hidden
        && let Some(card) = &chat.empty
    {
        empty(ui, theme, rect, card);
    }
    if chat.follow.fresh && jump_button(ui, theme, rect) {
        chat.follow.jump = true;
    }
}

/// Um canal ainda sem mensagens (`NoMessages`): o # num quadrado, o título e o texto no meio.
fn empty(ui: &Ui, theme: &Theme, rect: Rect, card: &Card) {
    let width = rect.width() - 48.0;
    let line = |value: &str, width: f32, size: f32, weight: Weight, key: &str, line_height: Option<f32>| {
        Lines::new(ui, value, Wrap { width, font: font(size, weight), fill: solid(theme, key), center: true, line_height })
    };
    let title = line(&card.title, width, 16.0, Weight::SemiBold, "Text", None);
    let text_width = width.min(380.0);
    let text = line(&card.text, text_width, tokens::FONT_SIZE_BODY, Weight::Regular, "TextMuted", Some(21.0));
    let height = 56.0 + 16.0 + title.height() + 4.0 + text.height();
    let center = rect.center();
    let top = center.y - height / 2.0;
    let tile = Rect::from_min_size(pos2(center.x - 28.0, top), vec2(56.0, 56.0));
    ui.painter().rect(tile, 16.0, solid(theme, "CyanSoft"), Stroke::new(1.0, solid(theme, "CyanSoft")), egui::StrokeKind::Inside);
    widgets::text(ui, tile.center() - vec2(0.0, 1.5), Align2::CENTER_CENTER, "#", font(26.0, Weight::SemiBold), solid(theme, "Cyan"));
    let title_top = tile.max.y + 16.0;
    let text_top = title_top + title.height() + 4.0;
    title.paint(ui.painter(), pos2(center.x - width / 2.0, title_top));
    text.paint(ui.painter(), pos2(center.x - text_width / 2.0, text_top));
}

/// "Mensagens novas": chegou algo embaixo enquanto a pessoa lia mais acima.
fn jump_button(ui: &Ui, theme: &Theme, rect: Rect) -> bool {
    let f = font(12.5, Weight::Medium);
    let label = "Mensagens novas";
    let width = 12.0 + 11.0 + 8.0 + widgets::text_width(ui, label, f.clone()) + 12.0;
    let chip = Rect::from_min_size(pos2(rect.center().x - width / 2.0, rect.max.y - 12.0 - 30.0), vec2(width, 30.0));
    let response = widgets::hit(ui, chip);
    let (border, ink) = if response.hovered() { ("Accent", "Text") } else { ("AccentBorder", "TextMuted") };
    ui.painter().rect(chip, 15.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
    widgets::text(ui, pos2(chip.min.x + 12.0, chip.center().y), Align2::LEFT_CENTER, g::DOWN, icon(11.0), solid(theme, ink));
    widgets::text(ui, pos2(chip.min.x + 31.0, chip.center().y), Align2::LEFT_CENTER, label, f, solid(theme, ink));
    response.clicked()
}

/// A linha de cima de uma conversa cifrada: o cadeado e "Esta conversa é cifrada…".
fn lock_line(ui: &mut Ui, theme: &Theme, rect: Rect) {
    let (slot, _) = ui.allocate_exact_size(vec2(rect.width(), 12.0 + 18.0), Sense::hover());
    let cy = slot.min.y + 12.0 + 9.0;
    let left = rect.min.x + 16.0 + 10.0;
    ui.painter().label(pos2(left + 20.0, cy), Align2::CENTER_CENTER, g::LOCK, icon(14.0), solid(theme, "TextMuted"));
    widgets::text(ui, pos2(left + 40.0 + 6.0, cy), Align2::LEFT_CENTER, "Esta conversa é cifrada com uma chave só de vocês dois.", font(14.0, Weight::Regular), solid(theme, "TextMuted"));
}

/// A conversa direta ainda sem mensagens.
fn direct_empty(ui: &mut Ui, theme: &Theme, rect: Rect, name: &str) {
    let width = rect.width() - 32.0;
    let title = layout(ui, &format!("Começo da conversa com {name}"), font(20.0, Weight::DisplayBold), solid(theme, "Text"), width);
    let text = format!("Só você e {name} leem esta conversa. Se a pessoa estiver offline, a mensagem fica guardada e vai sozinha quando ela aparecer.");
    let body = layout(ui, &text, font(13.5, Weight::Regular), solid(theme, "TextMuted"), width.min(560.0));
    let (slot, _) = ui.allocate_exact_size(vec2(rect.width(), 24.0 + title.size().y + 6.0 + body.size().y + 8.0), Sense::hover());
    let x = rect.min.x + 16.0;
    let title_h = title.size().y;
    ui.painter().galley(pos2(x, slot.min.y + 24.0), title, Color32::PLACEHOLDER);
    ui.painter().galley(pos2(x, slot.min.y + 24.0 + title_h + 6.0), body, Color32::PLACEHOLDER);
}

/// O texto e a dica da linha embaixo da minha mensagem direta.
pub fn delivery_text(delivery: Delivery) -> (&'static str, &'static str, &'static str) {
    match delivery {
        Delivery::Pending => (
            g::PENDING,
            "Esperando a pessoa aparecer",
            "A pessoa não está em nenhuma sala ou servidor agora: a mensagem fica guardada e vai sozinha quando ela aparecer.",
        ),
        Delivery::Sent => (g::SENT, "Enviada", "Saiu deste PC; falta a outra pessoa confirmar que recebeu."),
        Delivery::Delivered => (g::DELIVERED, "Entregue", "A outra pessoa recebeu."),
        Delivery::Read => (g::DELIVERED, "Lida", "A outra pessoa viu."),
    }
}

/// A linha do dia: um traço, a data e outro traço.
fn day_line(ui: &mut Ui, theme: &Theme, rect: Rect, day: &str) {
    ui.add_space(12.0);
    let (slot, _) = ui.allocate_exact_size(vec2(rect.width(), 14.0), Sense::hover());
    let label = widgets::text(ui, pos2(slot.center().x, slot.center().y), Align2::CENTER_CENTER, day, font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
    let y = slot.center().y;
    widgets::divider(ui, theme, Rect::from_min_max(pos2(slot.min.x + 16.0, y), pos2(label.min.x - 10.0, y + 1.0)));
    widgets::divider(ui, theme, Rect::from_min_max(pos2(label.max.x + 10.0, y), pos2(slot.max.x - 16.0, y + 1.0)));
    ui.add_space(2.0);
}

// ───────────────────────── Caixa de escrever ─────────────────────────

/// As medidas do que fica embaixo das mensagens. A caixa cresce com o texto (para cima), até rolar por dentro.
struct Block {
    /// O que vai em cima da caixa: avisos, anexos…
    strips: f32,
    /// A largura do campo de texto.
    field: f32,
    /// A altura de uma linha do campo.
    line: f32,
    /// A altura do campo (a caixa tem mais 4 em cima e 4 embaixo).
    height: f32,
    /// O aviso ou o contador aparecem embaixo da caixa.
    footer: bool,
}

/// A linha do aviso e do contador (`Caption`), com 6 em cima.
const FOOTER: f32 = 6.0 + 17.0;

impl Block {
    fn measure(ui: &Ui, theme: &Theme, width: f32, chat: &ChatView) -> Self {
        if let Some(voice) = &chat.voice {
            return Block { field: 0.0, line: 0.0, strips: strips::height(ui, theme, width - 32.0, chat), height: voice::bar_height(voice) - 8.0, footer: true };
        }
        // As margens da caixa, o anexar e, à direita, figurinhas, GIF, microfone e enviar.
        let field = width - 2.0 * (16.0 + 6.0) - (34.0 + 2.0) - 3.0 * (34.0 + 2.0) - (34.0 + 4.0) - if chat.emojis.is_empty() { 0.0 } else { 34.0 + 2.0 };
        let f = font(tokens::FONT_SIZE_BODY, Weight::Regular);
        let line = ui.fonts_mut(|fonts| fonts.row_height(&f));
        let text = layout(ui, &chat.composer, f, Color32::PLACEHOLDER, field - 2.0 * FIELD_PADDING).size().y;
        Block { field, line, strips: strips::height(ui, theme, width - 32.0, chat), height: (text + 14.0).clamp(FIELD_MIN, FIELD_MAX), footer: !chat.hint.is_empty() || !counter(chat).is_empty() }
    }

    fn height(&self) -> f32 {
        1.0 + 12.0 + self.strips + self.height + 8.0 + if self.footer { FOOTER } else { 0.0 } + 10.0
    }
}

/// "431/500" quando a mensagem está ficando grande.
fn counter(chat: &ChatView) -> String {
    let length = text::utf16_len(&chat.composer);
    if length >= COUNTER_FROM { format!("{length}/{MAX_LENGTH}") } else { String::new() }
}

/// Tira o Enter sem Shift do que foi digitado (ele não chega ao campo). Devolve se havia um.
fn take_enter(input: &mut egui::InputState) -> bool {
    let before = input.events.len();
    input.events.retain(|event| !matches!(event, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift));
    input.events.len() != before
}

/// Tira o Ctrl+V que não trouxe texto (uma imagem ou arquivos): quem lê a área de transferência é o app.
fn take_paste(input: &mut egui::InputState) -> bool {
    let before = input.events.len();
    input.events.retain(|event| !matches!(event, egui::Event::PasteImage(_)));
    if input.events.len() != before {
        return true;
    }
    // Arquivos copiados não viram evento nenhum: sobra soltar o V.
    let released = |event: &egui::Event| matches!(event, egui::Event::Key { key: Key::V, pressed: false, modifiers, .. } if modifiers.command);
    input.events.iter().any(released)
}

fn composer(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, block: &Block, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    widgets::divider(ui, theme, Rect::from_min_size(rect.min, vec2(rect.width(), 1.0)));
    strips::show(ui, theme, gradients, rect.min + vec2(16.0, 1.0 + 12.0), rect.width() - 32.0, chat, actions);
    let boxed = Rect::from_min_size(rect.min + vec2(16.0, 1.0 + 12.0 + block.strips), vec2(rect.width() - 32.0, block.height + 8.0));
    chat.composer_row = Some(boxed);
    if let Some(bar) = &chat.voice {
        voice::composer(ui, theme, gradients, boxed, bar, actions);
        let ink = solid(theme, if bar.hint_warning { "Amber" } else { "TextSubtle" });
        widgets::text_trimmed(ui, pos2(boxed.min.x + 2.0, boxed.max.y + 6.0), &bar.hint, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), ink, boxed.width() - 4.0);
        return;
    }
    ui.painter().rect_filled(boxed, 10.0, solid(theme, "SurfaceRaised"));
    let row = Rect::from_min_max(boxed.min + vec2(6.0, 4.0), boxed.max - vec2(6.0, 4.0));
    let open = chat.closed.is_none() && !chat.restriction.as_ref().is_some_and(|r| r.closed);
    // Os botões ficam embaixo quando a caixa cresce.
    let at = |x: f32| Rect::from_min_size(pos2(x, row.max.y - 34.0), vec2(34.0, 34.0));
    let send = at(row.max.x - 34.0);
    let mic = at(send.min.x - 4.0 - 34.0);
    let gif = at(mic.min.x - 2.0 - 34.0);
    let stickers = at(gif.min.x - 2.0 - 34.0);
    let attach = at(row.min.x);
    if !chat.emojis.is_empty() {
        let rect = at(stickers.min.x - 2.0 - 34.0);
        let response = widgets::hit(ui, rect).hint("Emojis deste servidor");
        if response.hovered() {
            ui.painter().rect_filled(rect, 10.0, solid(theme, "SurfaceHover"));
        }
        ui.painter().label(rect.center(), Align2::CENTER_CENTER, "😀", font(17.0, Weight::Regular), solid(theme, "TextMuted"));
        if response.clicked() && open {
            chat.emojis_open = !chat.emojis_open;
        }
    }
    ui.add_enabled_ui(open, |ui| {
        let button = |ui: &mut Ui, rect: Rect, glyph: &str, tooltip: &str| widgets::icon_button(ui, theme, rect, glyph, 14.0, tooltip).clicked();
        if button(ui, mic, glyph::MIC, "Gravar uma mensagem de voz (até 5 minutos)") {
            actions.push(ChatAction::RecordVoice);
        }
        let response = widgets::hit(ui, gif).hint("GIFs da web (KLIPY)");
        if response.hovered() {
            ui.painter().rect_filled(gif, 10.0, solid(theme, "SurfaceHover"));
        }
        let ink = if response.hovered() { solid(theme, "Text") } else { solid(theme, "TextMuted") };
        ui.painter().label(gif.center(), Align2::CENTER_CENTER, "GIF", font(12.0, Weight::Bold), ink);
        if response.clicked() {
            actions.push(ChatAction::Gifs);
        }
        if button(ui, stickers, g::EMOJI, "Emojis, GIFs e figurinhas") {
            actions.push(ChatAction::Stickers);
        }
        if button(ui, attach, glyph::ADD, "Mais: enviar imagem, arquivo ou áudio, ou criar uma enquete (também dá para arrastar arquivos para cá ou colar com Ctrl+V)") {
            actions.push(ChatAction::Attach);
        }
    });

    let field = Rect::from_min_size(pos2(attach.max.x + 2.0, row.min.y), vec2(block.field, block.height));
    let id = ui.scope_id().with("escrever");
    if !chat.insert.is_empty() {
        let text = std::mem::take(&mut chat.insert);
        popups::insert(ui, id, &mut chat.composer, &text, MAX_LENGTH);
        actions.push(ChatAction::Typed);
    }
    if std::mem::take(&mut chat.focus) && open {
        ui.memory_mut(|m| m.request_focus(id));
    }
    // Enter manda; Shift+Enter quebra a linha.
    let dropped: Vec<std::path::PathBuf> = if open { ui.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)).into_iter().filter_map(|file| (!file.path().as_os_str().is_empty()).then(|| file.path().to_path_buf())).collect() } else { Vec::new() };
    if !dropped.is_empty() {
        actions.push(ChatAction::Drop(dropped));
    }
    let focused = open && ui.memory(|m| m.has_focus(id));
    if focused && chat.sticker.is_some() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        actions.push(ChatAction::RemoveSticker);
    }
    if focused && chat.reply.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
        actions.push(ChatAction::CancelReply);
        // Esc tira a resposta, não o cursor da caixa.
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    }
    if focused && ui.input_mut(take_paste) {
        actions.push(ChatAction::Paste);
    }
    let enter = open && ui.memory(|m| m.has_focus(id)) && ui.input_mut(take_enter);
    let placeholder = match (&chat.closed, &chat.direct) {
        (Some(text), _) => text.clone(),
        (None, Some(person)) => format!("Mensagem para {}", person.name),
        (None, None) => format!("Conversar em #{}", chat.title),
    };
    let f = font(tokens::FONT_SIZE_BODY, Weight::Regular);
    // O recuo do texto (8, mais os 2 que o WPF dá por dentro). Com uma linha só, ele fica no meio da altura mínima.
    let pad = ((FIELD_MIN - block.line) / 2.0).max(7.0).floor();
    let edit = egui::TextEdit::multiline(&mut chat.composer)
        .id(id)
        .frame(egui::Frame::NONE.inner_margin(vec2(FIELD_PADDING, pad)))
        .font(f.clone())
        .text_color(solid(theme, "Text"))
        .char_limit(MAX_LENGTH)
        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
        .hint_text(egui::RichText::new(tr(&placeholder).into_owned()).color(solid(theme, "TextSubtle")).font(f))
        .desired_rows(1)
        .desired_width(field.width());
    let mut child = ui.new_child(UiBuilder::new().max_rect(field));
    child.set_clip_rect(field.intersect(ui.clip_rect()));
    if !open {
        child.disable();
    }
    let edited = widgets::scroll(&child, "escrever").show(&mut child, |ui| ui.add(edit)).inner;
    popups::follow(ui, id, chat, edited.changed(), edited.has_focus());
    if edited.changed() {
        actions.push(ChatAction::Typed);
    }

    let ready = open && (!text::is_null_or_white_space(Some(&chat.composer)) || chat.attachment.is_some() || chat.sticker.is_some() || !chat.files.is_empty());
    let sent = ui.scope_id().with("enviado");
    let now = ui.input(|i| i.time);
    let flight = ui.data(|d| d.get_temp::<f64>(sent)).map_or(1.0, |at| ((now - at) / 0.45).clamp(0.0, 1.0) as f32);
    // O aviãozinho sai pelo canto de cima e volta pelo de baixo.
    let away = if flight < 0.45 { flight / 0.45 } else if flight < 1.0 { -(1.0 - (flight - 0.45) / 0.55) } else { 0.0 };
    if flight < 1.0 {
        ui.ctx().request_repaint();
    }
    let clicked = ui
        .add_enabled_ui(ready, |ui| {
            let clicked = widgets::primary_button(ui, theme, gradients, send, "", 14.0).hint("Enviar (Enter)").clicked();
            ui.painter().with_clip_rect(send).label(send.center() + vec2(26.0, -26.0) * away, Align2::CENTER_CENTER, g::SEND, icon(14.0), solid(theme, "OnAccent"));
            clicked
        })
        .inner;
    if ready && (enter || clicked) {
        ui.data_mut(|d| d.insert_temp(sent, now));
        actions.push(ChatAction::Send(chat.composer.clone()));
        ui.memory_mut(|m| m.request_focus(id));
    }

    if block.footer {
        let cy = boxed.max.y + 6.0 + 7.5;
        let f = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
        let counter = counter(chat);
        let mut right = boxed.max.x - 2.0;
        if !counter.is_empty() {
            right = widgets::text(ui, pos2(right, cy), Align2::RIGHT_CENTER, &counter, f.clone(), solid(theme, "TextSubtle")).min.x - 8.0;
        }
        let left = boxed.min.x + 2.0;
        widgets::text_trimmed(ui, pos2(left, cy - 7.5), &chat.hint, f, solid(theme, "Amber"), right - left);
    }
}

// ───────────────────────── Membros ─────────────────────────

fn people(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, chat: &ChatView, actions: &mut Vec<ChatAction>) {
    ui.painter().rect_filled(rect, 0.0, solid(theme, "PanelGlass"));
    widgets::divider(ui, theme, Rect::from_min_size(rect.min, vec2(1.0, rect.height())));
    let inner = Rect::from_min_max(pos2(rect.min.x + 1.0, rect.min.y), rect.max);
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        widgets::scroll(ui, "membros").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = inner.min.x + 8.0;
            let width = inner.width() - 16.0;
            // O topo alinhado com a barra da conversa.
            let total: usize = chat.groups.iter().map(|group| group.members.len()).sum();
            let (head, _) = ui.allocate_exact_size(vec2(inner.width(), 46.0), Sense::hover());
            widgets::text(ui, pos2(left + 10.0, head.center().y), Align2::LEFT_CENTER, &format!("Membros — {total}"), font(13.5, Weight::Bold), solid(theme, "Text"));
            widgets::divider(ui, theme, Rect::from_min_size(pos2(head.min.x, head.max.y - 1.0), vec2(head.width(), 1.0)));
            if chat.live {
                ui.add_space(12.0);
                let (slot, _) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
                let area = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, 40.0));
                if crate::ui::live_banner::show(ui, theme, gradients, area) {
                    actions.push(ChatAction::StopLive);
                }
            }
            if !chat.activity.is_empty() {
                group_title(ui, theme, left, "ATIVIDADE", 6.0);
                for (index, activity) in chat.activity.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(8.0);
                    }
                    ui.push_id(&activity.id, |ui| activity_card(ui, theme, gradients, (left, width), activity, actions));
                }
            }
            for (index, group) in chat.groups.iter().enumerate() {
                if index > 0 {
                    ui.add_space(14.0);
                    let (line, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
                    widgets::divider(ui, theme, Rect::from_min_size(pos2(left + 8.0, line.min.y), vec2(width - 16.0, 1.0)));
                }
                group_title(ui, theme, left, &group.title, 4.0);
                for member in &group.members {
                    member_row(ui, theme, gradients, left, width, member, actions);
                }
            }
            ui.add_space(10.0);
        });
    });
}

/// Quem está ao vivo: o nome, o que transmite e o Assistir; numa festa de música, a onda do som no lugar do botão.
fn activity_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, (left, width): (f32, f32), activity: &Activity, actions: &mut Vec<ChatAction>) {
    const LINES: f32 = 34.0;
    const WAVE: f32 = 30.0;
    let wave = if activity.party { 8.0 + WAVE } else { 0.0 };
    let (slot, _) = ui.allocate_exact_size(vec2(width + 16.0, 2.0 + 10.0 + LINES + wave + 10.0), Sense::hover());
    let card = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, slot.height()));
    let response = widgets::hit(ui, card).hint("Assistir ou ouvir");
    ui.painter().rect(card, 10.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "Divider")), egui::StrokeKind::Inside);
    let row = Rect::from_min_size(card.min + vec2(11.0, 11.0), vec2(width - 22.0, LINES));
    let face = Rect::from_min_size(pos2(row.min.x, row.center().y - 12.0), vec2(24.0, 24.0));
    let photo = gradients.photo(&activity.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &activity.name, palette: activity.palette, photo, font_size: 9.5 });
    avatar::status_dot(ui.painter(), theme, face, activity.status, "Surface", 8.0, 2.0);
    let mut right = row.max.x;
    let mut watch = false;
    if activity.party {
        for i in 0..22 {
            let height = 6.0 + (i as f32 * 1.7 + 4.5).sin().abs() * 22.0;
            let bar = Rect::from_center_size(pos2(row.min.x + i as f32 * 5.0 + 1.5, row.max.y + 8.0 + WAVE / 2.0), vec2(3.0, height));
            ui.painter().rect_filled(bar, 1.5, solid(theme, "Accent").gamma_multiply(0.85));
        }
    } else {
        let w = widgets::button_width(ui, &activity.button, 12.0, 10.0);
        let button = Rect::from_min_size(pos2(row.max.x - w, row.center().y - 13.0), vec2(w, 26.0));
        watch = widgets::primary_button(ui, theme, gradients, button, &activity.button, 12.0).clicked();
        right = button.min.x - 6.0;
    }
    let x = face.max.x + 9.0;
    widgets::raw_trimmed(ui, pos2(x, row.center().y - 17.0), &activity.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), right - x);
    widgets::text_trimmed(ui, pos2(x, row.center().y + 1.0), &activity.text, font(11.5, Weight::Regular), solid(theme, "TextSubtle"), right - x);
    if watch || response.clicked() {
        actions.push(ChatAction::WatchActivity(activity.id.clone()));
    }
}

fn group_title(ui: &mut Ui, theme: &Theme, left: f32, title: &str, bottom: f32) {
    ui.add_space(14.0);
    let (slot, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
    widgets::text(ui, pos2(left + 8.0, slot.min.y), Align2::LEFT_TOP, title, font(11.0, Weight::SemiBold), solid(theme, "TextSubtle"));
    ui.add_space(bottom);
}

fn member_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, left: f32, width: f32, member: &MemberRow, actions: &mut Vec<ChatAction>) {
    let (slot, _) = ui.allocate_exact_size(vec2(width + 16.0, 52.0 + 2.0), Sense::hover());
    let row = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, 52.0));
    let response = widgets::hit(ui, row);
    let response = response.hint(match (member.offline, member.role.is_empty()) {
        (true, _) => "Offline",
        (false, true) => "Ver perfil",
        (false, false) => &member.role,
    });
    let hovered = response.hovered();
    let opacity = if member.offline { 0.45 } else { 1.0 };
    if hovered && !member.offline {
        ui.painter().rect_filled(row, 6.0, solid(theme, "SurfaceRaised"));
    }
    let painter = ui.painter().clone();
    let face = Rect::from_min_size(pos2(row.min.x + 8.0, row.center().y - 20.0), vec2(40.0, 40.0));
    let mut message_button = None;
    if hovered && member.can_message {
        message_button = Some(Rect::from_min_size(pos2(row.max.x - 8.0 - 28.0, row.center().y - 14.0), vec2(28.0, 28.0)));
    }
    let right = message_button.map_or(row.max.x - 8.0, |b| b.min.x - 4.0);
    let x = face.max.x + 12.0;
    // "Ao vivo" vira uma etiqueta à direita.
    let on_air = !member.offline && member.subtitle.starts_with("Ao vivo");
    let max_w = right - x - if on_air && message_button.is_none() { 62.0 } else { 0.0 };
    let fade = |c: Color32| c.gamma_multiply(opacity);
    let photo = gradients.photo(&member.id);
    avatar::paint(&painter, gradients, face, &Avatar { name: &member.name, palette: member.palette, photo, font_size: 15.0 });
    if !member.offline {
        avatar::status_dot(&painter, theme, face, member.status, "Background", 11.0, 2.5);
    }
    if member.offline {
        // Apagado: o fundo da coluna aparece por cima do avatar (a linha toda fica com 45%).
        painter.circle_filled(face.center(), 20.0, solid(theme, "Background").gamma_multiply(1.0 - opacity));
    }
    let name_ink = member.name_color.map_or_else(|| solid(theme, "Text"), |color| color.ink(theme));
    let has_subtitle = !member.subtitle.is_empty();
    let name_y = if has_subtitle { row.center().y - 19.0 } else { row.center().y - 10.0 };
    let crown = if member.crown { 20.0 } else { 0.0 };
    let name = widgets::raw_trimmed(ui, pos2(x, name_y), &member.name, font(15.5, Weight::SemiBold), fade(name_ink), max_w - crown);
    if member.crown {
        widgets::text(ui, pos2(name.max.x + 5.0, name.center().y), Align2::LEFT_CENTER, "👑", font(12.0, Weight::Regular), fade(solid(theme, "Amber")));
    }
    if has_subtitle {
        let key = if member.subtitle_accent { "AccentText" } else { "TextSubtle" };
        let subtitle = member.subtitle.strip_prefix("Ao vivo · ").unwrap_or(&member.subtitle);
        widgets::text_trimmed(ui, pos2(x, name_y + 21.0), subtitle, font(12.5, Weight::Regular), fade(solid(theme, key)), max_w);
    }
    if on_air && message_button.is_none() {
        let tag = Rect::from_min_size(pos2(row.max.x - 60.0, row.center().y - 9.0), vec2(54.0, 18.0));
        ui.painter().rect_filled(tag, 5.0, solid(theme, "Danger"));
        ui.painter().text(tag.center(), Align2::CENTER_CENTER, "AO VIVO", font(10.0, Weight::Bold), Color32::WHITE);
    }
    if let Some(button) = message_button
        && widgets::icon_button(ui, theme, button, g::MESSAGE, 12.0, "Mandar mensagem direta").clicked()
    {
        actions.push(ChatAction::MessageMember(member.id.clone()));
    } else if response.clicked() && !member.offline {
        actions.push(ChatAction::OpenProfile(member.id.clone()));
    } else if response.secondary_clicked() && !member.offline {
        actions.push(ChatAction::PersonMenu(member.id.clone()));
    }
}

// ───────────────────────── Cartão da pessoa (mensagem direta) ─────────────────────────

/// A coluna da direita numa mensagem direta (`DirectProfileCard`): a foto, o nome, onde está e o código de segurança.
fn profile(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, person: &DirectPerson, actions: &mut Vec<ChatAction>) {
    ui.painter().rect_filled(rect, 0.0, solid(theme, "PanelGlass"));
    widgets::divider(ui, theme, Rect::from_min_size(rect.min, vec2(1.0, rect.height())));
    let inner = Rect::from_min_max(pos2(rect.min.x + 1.0, rect.min.y), rect.max);
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        widgets::scroll(ui, "pessoa").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = inner.min.x + 20.0;
            let width = inner.width() - 40.0;
            let cx = inner.center().x;
            ui.add_space(24.0);
            let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), 72.0), Sense::hover());
            let face = Rect::from_center_size(pos2(cx, slot.center().y), vec2(72.0, 72.0));
            let photo = gradients.photo(&person.id);
            avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: person.palette, photo, font_size: 26.0 });
            let status = if person.online { avatar::Status::Online } else { avatar::Status::Invisible };
            avatar::status_dot(ui.painter(), theme, face, status, "Surface", 20.0, 3.5);
            ui.add_space(12.0);
            let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), 24.0), Sense::hover());
            let name_w = widgets::raw_width(ui, &person.name, font(17.0, Weight::SemiBold)).min(width);
            widgets::raw_trimmed(ui, pos2(cx - name_w / 2.0, slot.min.y), &person.name, font(17.0, Weight::SemiBold), solid(theme, "Text"), width);
            ui.add_space(3.0);
            centered(ui, theme, inner, &person.status_text, width);
            ui.add_space(20.0);
            {
                let value = if person.safety_code.is_empty() { "Aparece quando a pessoa entrar com o ScreenFlow 1.5.0." } else { &person.safety_code };
                let code = layout(ui, value, egui::FontId::monospace(15.0), solid(theme, "Text"), width - 28.0);
                let note = layout(
                    ui,
                    "Confira com a pessoa por voz ou pessoalmente: se o código for igual nos dois PCs, ninguém está no meio da conversa.",
                    font(tokens::FONT_SIZE_CAPTION, Weight::Regular),
                    solid(theme, "TextSubtle"),
                    width - 28.0,
                );
                let h = 12.0 + 18.0 + 9.0 + code.size().y + 7.0 + note.size().y + 12.0;
                let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), h), Sense::hover());
                let card = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, h));
                ui.painter().rect(card, 10.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Divider")), egui::StrokeKind::Inside);
                let x = card.min.x + 14.0;
                let mut y = card.min.y + 12.0;
                let shield = widgets::text(ui, pos2(x, y + 9.0), Align2::LEFT_CENTER, g::LOCK, icon(13.0), solid(theme, "Success"));
                widgets::text(ui, pos2(shield.max.x + 8.0, y + 9.0), Align2::LEFT_CENTER, "Código de segurança", font(14.0, Weight::SemiBold), solid(theme, "Text"));
                y += 18.0 + 9.0;
                let code_h = code.size().y;
                ui.painter().galley(pos2(x, y), code, Color32::PLACEHOLDER);
                y += code_h + 7.0;
                ui.painter().galley(pos2(x, y), note, Color32::PLACEHOLDER);
                ui.add_space(14.0);
            }
            let text = "As mensagens vão cifradas só para a pessoa, por qualquer servidor em que vocês dois estejam, e ficam guardadas cifradas neste PC.";
            let note = layout(ui, text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), width - 4.0);
            let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), note.size().y), Sense::hover());
            ui.painter().galley(pos2(left + 2.0, slot.min.y), note, Color32::PLACEHOLDER);
            ui.add_space(16.0);
            let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), 32.0), Sense::hover());
            let button = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, 32.0));
            if widgets::ghost_button(ui, theme, button, "Apagar a conversa deste PC", 12.5).clicked() {
                actions.push(ChatAction::RemoveConversation);
            }
            ui.add_space(20.0);
        });
    });
}

/// Um texto pequeno centralizado, quebrando linha.
fn centered(ui: &mut Ui, theme: &Theme, inner: Rect, text: &str, width: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        tr(text).into_owned(),
        egui::TextFormat::simple(font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle")),
    );
    job.wrap.max_width = width;
    job.halign = egui::Align::Center;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), galley.size().y), Sense::hover());
    ui.painter().galley(pos2(inner.center().x, slot.min.y), galley, Color32::PLACEHOLDER);
}
