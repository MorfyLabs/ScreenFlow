//! A conversa de um canal (`ConversationCard` de `ChatPage.xaml`) e a coluna dos membros (`PeopleCard`): o topo com o
//! canal e a busca, as mensagens agrupadas por autor com a linha do dia, a caixa de escrever e, à direita, a atividade e
//! as pessoas agrupadas pelo cargo.

use crate::model::{Activity, ChatView, Delivery, DirectPerson, MemberRow, Message};
use crate::theme::{Theme, tokens};
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, glyph, solid};
use egui::{Align2, Color32, FontId, Galley, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use std::sync::Arc;

/// O que foi pedido na conversa.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatAction {
    Send(String),
    Attach,
    Stickers,
    Gifs,
    RecordVoice,
    Pins,
    Threads,
    Notifications,
    TogglePeople,
    React(String),
    Reply(String),
    OpenImage(String),
    MessageMenu(String),
    OpenProfile(String),
    MessageMember(String),
    WatchActivity,
    /// "Apagar a conversa deste PC" no cartão da pessoa.
    RemoveConversation,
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
}

/// Desenha a conversa e, se aberta, a coluna dos membros na caixa toda.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, chat: &mut ChatView) -> Vec<ChatAction> {
    let mut actions = Vec::new();
    let full = ui.max_rect();
    let people = (chat.people_width > 0.0).then(|| Rect::from_min_max(pos2(full.max.x - chat.people_width, full.min.y), full.max));
    let card = Rect::from_min_max(full.min, pos2(people.map_or(full.max.x, |p| p.min.x), full.max.y));
    ui.painter().rect_filled(card, 0.0, solid(theme, "ChatGlass"));

    let header = Rect::from_min_size(card.min, vec2(card.width(), 48.0));
    self::header(ui, theme, gradients, header, chat, &mut actions);
    widgets::divider(ui, theme, Rect::from_min_size(pos2(header.min.x, header.max.y - 1.0), vec2(header.width(), 1.0)));

    let composer_height = 1.0 + 12.0 + 42.0 + 10.0;
    let composer = Rect::from_min_max(pos2(card.min.x, card.max.y - composer_height), card.max);
    let list = Rect::from_min_max(pos2(card.min.x, header.max.y), pos2(card.max.x, composer.min.y));
    messages(ui, theme, gradients, list, chat, &mut actions);
    self::composer(ui, theme, gradients, composer, chat, &mut actions);

    if let Some(people) = people {
        match &chat.direct {
            Some(person) => profile(ui, theme, gradients, people, person, &mut actions),
            None => self::people(ui, theme, gradients, people, chat, &mut actions),
        }
    }
    actions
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
    let limit = toggle.min.x - 8.0;
    let Some(person) = &chat.direct else { return };
    let face = Rect::from_min_size(pos2(inner.min.x, cy - 11.0), vec2(22.0, 22.0));
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: person.palette, photo: None, font_size: 9.0 });
    let status = if person.online { avatar::Status::Online } else { avatar::Status::Invisible };
    avatar::status_dot(ui.painter(), theme, face, status, "ChatGlass", 8.0, 2.0);
    let title_x = face.max.x + 9.0;
    let title = widgets::text_trimmed(ui, pos2(title_x, cy - 9.5), &person.name, font(14.5, Weight::DisplayBold), solid(theme, "Text"), 220.0f32.min(limit - title_x));
    let topic = if person.has_key { format!("cifrada · {}", person.status_text) } else { person.status_text.clone() };
    let mut x = title.max.x + 12.0;
    let subtle = solid(theme, "TextSubtle");
    if person.has_key {
        let lock = widgets::text(ui, pos2(x, cy), Align2::LEFT_CENTER, g::LOCK, icon(11.0), subtle);
        x = lock.max.x + 5.0;
    }
    if limit - x > 20.0 {
        let r = widgets::text_trimmed(ui, pos2(x, cy - 8.0), &topic, font(12.0, Weight::Regular), subtle, limit - x);
        widgets::hit(ui, r).on_hover_text(&topic);
    }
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
    widgets::text_box(ui, theme, search, &mut chat.search, "🔍 Buscar no servidor", 12.5, vec2(12.0, 4.0));
    let mut right = search.min.x - 8.0;
    let mut button = |w: f32| {
        right -= w;
        Rect::from_min_size(pos2(right, cy - 16.0), vec2(w, 32.0))
    };
    let toggle = button(32.0);
    let notify = button(32.0);
    let threads = button(32.0);
    let pins = button(32.0);
    people_toggle(ui, theme, toggle, chat, "Lista de membros", actions);
    if widgets::icon_button(ui, theme, notify, glyph::BELL, 14.0, "Avisos deste canal").clicked() {
        actions.push(ChatAction::Notifications);
    }
    if widgets::icon_button(ui, theme, threads, g::THREADS, 14.0, "Conversas").clicked() {
        actions.push(ChatAction::Threads);
    }
    if widgets::icon_button(ui, theme, pins, g::PIN, 14.0, "Mensagens fixadas").clicked() {
        actions.push(ChatAction::Pins);
    }
    let limit = pins.min.x - 8.0;
    // A esquerda: # nome | assunto.
    let hash = widgets::text(ui, pos2(inner.min.x, cy - 1.0), Align2::LEFT_CENTER, "#", font(20.0, Weight::Regular), solid(theme, "TextSubtle"));
    let title_x = hash.max.x + 7.0;
    let title = widgets::text_trimmed(ui, pos2(title_x, cy - 9.5), &chat.title, font(14.5, Weight::DisplayBold), solid(theme, "Text"), 220.0f32.min(limit - title_x));
    if !chat.topic.is_empty() {
        let line_x = title.max.x + 12.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(line_x, cy - 9.0), vec2(1.0, 18.0)), 0.0, solid(theme, "Divider"));
        let topic_x = line_x + 1.0 + 10.0;
        if limit - topic_x > 20.0 {
            let r = widgets::text_trimmed(ui, pos2(topic_x, cy - 8.0), &chat.topic, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), limit - topic_x);
            widgets::hit(ui, r).on_hover_text(&chat.topic);
        }
    }
}

// ───────────────────────── Mensagens ─────────────────────────

fn layout(ui: &Ui, value: &str, font: FontId, fill: Color32, width: f32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout(value.to_string(), font, fill, width.max(1.0)))
}

fn messages(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, chat: &ChatView, actions: &mut Vec<ChatAction>) {
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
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
            for message in &chat.messages {
                if !message.day_text.is_empty() {
                    day_line(ui, theme, rect, &message.day_text);
                }
                if message.show_header {
                    ui.add_space(14.0);
                }
                message_row(ui, theme, gradients, rect, message, actions);
            }
            ui.add_space(10.0);
        });
    });
}

/// A linha de cima de uma conversa cifrada: o cadeado e "Esta conversa é cifrada…".
fn lock_line(ui: &mut Ui, theme: &Theme, rect: Rect) {
    let (slot, _) = ui.allocate_exact_size(vec2(rect.width(), 12.0 + 18.0), Sense::hover());
    let cy = slot.min.y + 12.0 + 9.0;
    let left = rect.min.x + 16.0 + 10.0;
    ui.painter().text(pos2(left + 20.0, cy), Align2::CENTER_CENTER, g::LOCK, icon(14.0), solid(theme, "TextMuted"));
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

fn message_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, message: &Message, actions: &mut Vec<ChatAction>) {
    let left = rect.min.x + 66.0;
    let width = rect.max.x - 22.0 - left;
    let text = solid(theme, "Text");
    // Mede o que vai na mensagem para reservar a altura certa.
    let mut height = 0.0;
    if message.show_header {
        height += 19.0 + 1.0;
    }
    let reply = message.reply.as_ref().map(|(author, snippet)| (author, snippet, 5.0 + 16.0 + 1.0 + 15.0 + 5.0 + 4.0));
    if let Some((_, _, h)) = reply {
        height += h;
    }
    // O texto começa 2 px depois do nome (a caixa de texto selecionável da 1.8.5 tem essa margem).
    let body = (!message.body.is_empty()).then(|| layout(ui, &message.body, font(tokens::FONT_SIZE_BODY, Weight::Regular), text, width - 2.0));
    if let Some(galley) = &body {
        height += galley.size().y + 2.0;
    }
    if let Some((_, h)) = message.image {
        height += 4.0 + h + 6.0;
    }
    if message.delivery.is_some() {
        height += 16.0 + 4.0;
    }
    let height = height.max(if message.show_header { 40.0 } else { 0.0 });
    let (slot, response) = ui.allocate_exact_size(vec2(rect.width(), height), Sense::click());
    let hovered = response.hovered();
    if message.mentions_me {
        ui.painter().rect_filled(slot, 0.0, solid(theme, "AccentSoft"));
    }
    if hovered {
        ui.painter().rect_filled(slot, 0.0, solid(theme, "SurfaceHover"));
    }
    let mut y = slot.min.y;
    if message.show_header {
        let face = Rect::from_min_size(pos2(rect.min.x + 66.0 - 14.0 - 38.0, y + 2.0), vec2(38.0, 38.0));
        avatar::paint(ui.painter(), gradients, face, &Avatar { name: &message.author, palette: message.palette, photo: None, font_size: 15.0 });
        let name_key = message.name_color.unwrap_or(if message.mine { "AccentText" } else { "Text" });
        let name = widgets::text(ui, pos2(left, y), Align2::LEFT_TOP, &message.author, font(14.0, Weight::SemiBold), solid(theme, name_key));
        let mut x = name.max.x;
        if !message.role_tag.is_empty() {
            let f = font(9.0, Weight::Bold);
            let w = widgets::text_width(ui, &message.role_tag, f.clone()) + 10.0;
            let pill = Rect::from_min_size(pos2(x + 8.0, name.center().y - 7.0), vec2(w, 14.0));
            ui.painter().rect_filled(pill, 4.0, solid(theme, "AccentSoft"));
            ui.painter().text(pill.center(), Align2::CENTER_CENTER, &message.role_tag, f, solid(theme, "AccentText"));
            x = pill.max.x;
        }
        let time = widgets::text(ui, pos2(x + 9.0, name.center().y + 1.0), Align2::LEFT_CENTER, &message.time_text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
        if message.pinned {
            let pin = widgets::text(ui, pos2(time.max.x + 8.0, name.center().y + 1.0), Align2::LEFT_CENTER, g::PIN, icon(11.0), solid(theme, "AccentText"));
            widgets::hit(ui, pin).on_hover_text("Fixada por você");
        }
        y += 20.0;
    } else if hovered {
        // Nas seguintes de um grupo, a hora aparece ao lado ao passar o mouse.
        widgets::text(ui, pos2(rect.min.x + 66.0 - 14.0, y + 3.0), Align2::RIGHT_TOP, &message.time_text, font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
    }
    if let Some((author, snippet, h)) = reply {
        let quote_w = (width).min(460.0);
        let author_g = layout(ui, author, font(12.5, Weight::SemiBold), solid(theme, "AccentText"), quote_w - 22.0);
        let w = (author_g.size().x.max(widgets::text_width(ui, snippet, font(12.0, Weight::Regular))) + 22.0).min(quote_w);
        let quote = Rect::from_min_size(pos2(left, y), vec2(w, h - 4.0));
        ui.painter().rect_filled(quote, 6.0, solid(theme, "SurfaceSunken"));
        ui.painter().rect_filled(Rect::from_min_size(quote.min, vec2(3.0, quote.height())), egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, solid(theme, "AccentBorder"));
        widgets::text_trimmed(ui, pos2(quote.min.x + 10.0, quote.min.y + 5.0), author, font(12.5, Weight::SemiBold), solid(theme, "AccentText"), w - 22.0);
        widgets::text_trimmed(ui, pos2(quote.min.x + 10.0, quote.min.y + 5.0 + 17.0), snippet, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), w - 22.0);
        y += h;
    }
    if let Some(galley) = body {
        let h = galley.size().y;
        ui.painter().galley(pos2(left + 2.0, y), galley, text);
        y += h + 2.0;
    }
    if let Some((w, h)) = message.image {
        let picture = Rect::from_min_size(pos2(left, y + 4.0), vec2(w, h));
        let response = widgets::hit(ui, picture);
        ui.painter().rect(picture, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
        ui.painter().text(picture.center(), Align2::CENTER_CENTER, g::EMOJI, icon(22.0), solid(theme, "TextSubtle"));
        if response.clicked() {
            actions.push(ChatAction::OpenImage(message.id.clone()));
        }
        y += 4.0 + h + 6.0;
    }
    if let Some(delivery) = message.delivery {
        let (mark, label, hint) = delivery_text(delivery);
        let cy = y + 8.0;
        let m = widgets::text(ui, pos2(left, cy), Align2::LEFT_CENTER, mark, icon(11.0), solid(theme, "TextSubtle"));
        let t = widgets::text(ui, pos2(m.max.x + 6.0, cy), Align2::LEFT_CENTER, label, font(11.5, Weight::Regular), solid(theme, "TextSubtle"));
        widgets::hit(ui, m.union(t)).on_hover_text(hint);
    }
    // As ferramentas ao passar o mouse: reagir e responder.
    if hovered || ui.rect_contains_pointer(slot) {
        let react = Rect::from_min_size(pos2(rect.max.x - 26.0 - 60.0, slot.min.y - 2.0), vec2(30.0, 30.0));
        let reply_button = react.translate(vec2(30.0, 0.0));
        if widgets::icon_button(ui, theme, react, g::EMOJI, 13.0, "Reagir com um emoji").clicked() {
            actions.push(ChatAction::React(message.id.clone()));
        }
        if widgets::icon_button(ui, theme, reply_button, g::REPLY, 13.0, "Responder").clicked() {
            actions.push(ChatAction::Reply(message.id.clone()));
        }
    }
    if response.secondary_clicked() {
        actions.push(ChatAction::MessageMenu(message.id.clone()));
    }
}

// ───────────────────────── Caixa de escrever ─────────────────────────

fn composer(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    widgets::divider(ui, theme, Rect::from_min_size(rect.min, vec2(rect.width(), 1.0)));
    let boxed = Rect::from_min_max(pos2(rect.min.x + 16.0, rect.min.y + 1.0 + 12.0), pos2(rect.max.x - 16.0, rect.min.y + 1.0 + 12.0 + 42.0));
    ui.painter().rect_filled(boxed, 10.0, solid(theme, "SurfaceRaised"));
    chat.composer_row = Some(boxed);
    let row = Rect::from_min_max(boxed.min + vec2(6.0, 4.0), boxed.max - vec2(6.0, 4.0));
    let cy = row.center().y;
    let at = |x: f32| Rect::from_min_size(pos2(x, cy - 17.0), vec2(34.0, 34.0));
    let send = at(row.max.x - 34.0);
    let mic = at(send.min.x - 4.0 - 34.0);
    let gif = at(mic.min.x - 2.0 - 34.0);
    let stickers = at(gif.min.x - 2.0 - 34.0);
    let attach = at(row.min.x);
    if widgets::primary_button(ui, theme, gradients, send, "", 14.0).on_hover_text("Enviar (Enter)").clicked() {
        submit(chat, actions);
    }
    ui.painter().text(send.center(), Align2::CENTER_CENTER, g::SEND, icon(14.0), solid(theme, "OnAccent"));
    if widgets::icon_button(ui, theme, mic, glyph::MIC, 14.0, "Gravar uma mensagem de voz (até 5 minutos)").clicked() {
        actions.push(ChatAction::RecordVoice);
    }
    let gif_response = widgets::hit(ui, gif).on_hover_text("GIFs da web (KLIPY)");
    if gif_response.hovered() {
        ui.painter().rect_filled(gif, 10.0, solid(theme, "SurfaceHover"));
    }
    let gif_ink = if gif_response.hovered() { solid(theme, "Text") } else { solid(theme, "TextMuted") };
    ui.painter().text(gif.center(), Align2::CENTER_CENTER, "GIF", font(12.0, Weight::Bold), gif_ink);
    if gif_response.clicked() {
        actions.push(ChatAction::Gifs);
    }
    if widgets::icon_button(ui, theme, stickers, g::EMOJI, 14.0, "Emojis, GIFs e figurinhas").clicked() {
        actions.push(ChatAction::Stickers);
    }
    if widgets::icon_button(ui, theme, attach, glyph::ADD, 14.0, "Mais: enviar imagem, arquivo ou áudio, ou criar uma enquete (também dá para arrastar arquivos para cá ou colar com Ctrl+V)").clicked() {
        actions.push(ChatAction::Attach);
    }
    let field = Rect::from_min_max(pos2(attach.max.x + 2.0, row.min.y), pos2(stickers.min.x - 2.0, row.max.y));
    let id = ui.scope_id().with("escrever");
    let placeholder = match &chat.direct {
        Some(person) => format!("Mensagem para {}", person.name),
        None => format!("Conversar em #{}", chat.title),
    };
    let edit = egui::TextEdit::singleline(&mut chat.composer)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(font(14.0, Weight::Regular))
        .text_color(solid(theme, "Text"))
        .char_limit(500)
        .align(Align2::LEFT_CENTER)
        .margin(vec2(8.0, 7.0))
        .hint_text(egui::RichText::new(placeholder).color(solid(theme, "TextSubtle")).font(font(14.0, Weight::Regular)))
        .desired_width(field.width());
    let mut child = ui.new_child(UiBuilder::new().max_rect(field));
    let response = child.add_sized(field.size(), edit);
    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        submit(chat, actions);
        response.request_focus();
    }
}

fn submit(chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let text = chat.composer.trim().to_string();
    if !text.is_empty() {
        actions.push(ChatAction::Send(text));
        chat.composer.clear();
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
            ui.add_space(4.0);
            if let Some(activity) = &chat.activity {
                group_title(ui, theme, left, "ATIVIDADE", 6.0);
                activity_card(ui, theme, gradients, (left, width), activity, actions);
            }
            for group in &chat.groups {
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
    let response = widgets::hit(ui, card).on_hover_text("Assistir ou ouvir");
    ui.painter().rect(card, 10.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "Divider")), egui::StrokeKind::Inside);
    let row = Rect::from_min_size(card.min + vec2(11.0, 11.0), vec2(width - 22.0, LINES));
    let face = Rect::from_min_size(pos2(row.min.x, row.center().y - 12.0), vec2(24.0, 24.0));
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &activity.name, palette: activity.palette, photo: None, font_size: 9.5 });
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
    widgets::text_trimmed(ui, pos2(x, row.center().y - 17.0), &activity.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), right - x);
    widgets::text_trimmed(ui, pos2(x, row.center().y + 1.0), &activity.text, font(11.5, Weight::Regular), solid(theme, "TextSubtle"), right - x);
    if watch || response.clicked() {
        actions.push(ChatAction::WatchActivity);
    }
}

fn group_title(ui: &mut Ui, theme: &Theme, left: f32, title: &str, bottom: f32) {
    ui.add_space(16.0);
    let (slot, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
    widgets::text(ui, pos2(left + 8.0, slot.min.y), Align2::LEFT_TOP, title, font(11.0, Weight::SemiBold), solid(theme, "TextSubtle"));
    ui.add_space(bottom);
}

fn member_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, left: f32, width: f32, member: &MemberRow, actions: &mut Vec<ChatAction>) {
    let (slot, _) = ui.allocate_exact_size(vec2(width + 16.0, 42.0 + 1.0), Sense::hover());
    let row = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, 42.0));
    let response = widgets::hit(ui, row);
    let response = if member.offline { response.on_hover_text("Offline") } else { response.on_hover_text("Ver perfil") };
    let hovered = response.hovered();
    let opacity = if member.offline { 0.45 } else { 1.0 };
    if hovered && !member.offline {
        ui.painter().rect_filled(row, 6.0, solid(theme, "SurfaceRaised"));
    }
    let painter = ui.painter().clone();
    let face = Rect::from_min_size(pos2(row.min.x + 8.0, row.center().y - 16.0), vec2(32.0, 32.0));
    let mut message_button = None;
    if hovered && member.can_message {
        message_button = Some(Rect::from_min_size(pos2(row.max.x - 8.0 - 28.0, row.center().y - 14.0), vec2(28.0, 28.0)));
    }
    let right = message_button.map_or(row.max.x - 8.0, |b| b.min.x - 4.0);
    let x = face.max.x + 10.0;
    let max_w = right - x;
    let fade = |c: Color32| c.gamma_multiply(opacity);
    avatar::paint(&painter, gradients, face, &Avatar { name: &member.name, palette: member.palette, photo: None, font_size: 12.5 });
    if !member.offline {
        avatar::status_dot(&painter, theme, face, member.status, "Background", 11.0, 2.5);
    }
    if member.offline {
        // Apagado: o fundo da coluna aparece por cima do avatar (a linha toda fica com 45%).
        painter.circle_filled(face.center(), 16.0, solid(theme, "Background").gamma_multiply(1.0 - opacity));
    }
    let name_key = member.name_color.unwrap_or("Text");
    let has_subtitle = !member.subtitle.is_empty();
    let name_y = if has_subtitle { row.center().y - 17.0 } else { row.center().y - 9.0 };
    widgets::text_trimmed(ui, pos2(x, name_y), &member.name, font(14.0, Weight::SemiBold), fade(solid(theme, name_key)), max_w);
    if has_subtitle {
        let key = if member.subtitle_accent { "AccentText" } else { "TextSubtle" };
        widgets::text_trimmed(ui, pos2(x, name_y + 18.0), &member.subtitle, font(11.5, Weight::Regular), fade(solid(theme, key)), max_w);
    }
    if let Some(button) = message_button
        && widgets::icon_button(ui, theme, button, g::MESSAGE, 12.0, "Mandar mensagem direta").clicked()
    {
        actions.push(ChatAction::MessageMember(member.id.clone()));
    } else if response.clicked() && !member.offline {
        actions.push(ChatAction::OpenProfile(member.id.clone()));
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
            avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: person.palette, photo: None, font_size: 26.0 });
            let status = if person.online { avatar::Status::Online } else { avatar::Status::Invisible };
            avatar::status_dot(ui.painter(), theme, face, status, "Surface", 20.0, 3.5);
            ui.add_space(12.0);
            let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), 24.0), Sense::hover());
            let name_w = widgets::text_width(ui, &person.name, font(17.0, Weight::SemiBold)).min(width);
            widgets::text_trimmed(ui, pos2(cx - name_w / 2.0, slot.min.y), &person.name, font(17.0, Weight::SemiBold), solid(theme, "Text"), width);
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
        text.to_owned(),
        egui::TextFormat::simple(font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle")),
    );
    job.wrap.max_width = width;
    job.halign = egui::Align::Center;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let (slot, _) = ui.allocate_exact_size(vec2(inner.width(), galley.size().y), Sense::hover());
    ui.painter().galley(pos2(inner.center().x, slot.min.y), galley, Color32::PLACEHOLDER);
}
