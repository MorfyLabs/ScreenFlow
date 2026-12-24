//! Uma mensagem da conversa: quem mandou, a resposta, o texto com os links, a imagem, o convite e as reações.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::file::FileBox;
use super::{ChatAction, FileAct, StickerAct, VoiceAct, delivery_text, g, layout_raw, sticker, strips, voice};
use crate::model::{EmbedCard, Message, Reaction, TextPart};
use crate::sticker_art::ArtLook;
use crate::theme::{Theme, tokens};
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::{Gradients, Look};
use crate::ui::widgets::{self, solid};
use egui::text::{LayoutJob, TextFormat};
use egui::text_selection::LabelSelectionState;
use egui::{Align2, Color32, CursorIcon, Galley, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use std::ops::Range;
use std::sync::Arc;

/// Onde o texto de uma mensagem começa, e a folga da direita.
const LEFT: f32 = 66.0;
const RIGHT: f32 = 22.0;
/// O cartão de um convite.
const CARD: f32 = 42.0 + 24.0;
const CHIP: f32 = 26.0;
/// A barra em cima do player de um link.
const EMBED_BAR: f32 = 28.0 + 6.0;
/// O lado de um emoji do servidor no meio do texto.
const EMOJI: f32 = 24.0;

/// O texto pronto para desenhar e onde estão, em letras, os links e os emojis.
struct Body {
    galley: Arc<Galley>,
    links: Vec<(Range<usize>, String)>,
    emojis: Vec<(Range<usize>, egui::TextureId, egui::Vec2)>,
}

impl Body {
    fn new(ui: &Ui, theme: &Theme, gradients: &mut Gradients, message: &Message, width: f32) -> Option<Self> {
        if message.body.is_empty() {
            return None;
        }
        let f = font(tokens::FONT_SIZE_BODY, Weight::Regular);
        let ink = solid(theme, "Text");
        if message.parts.is_empty() {
            return Some(Body { galley: layout_raw(ui, &message.body, f, ink, width), links: Vec::new(), emojis: Vec::new() });
        }
        let mut job = LayoutJob::default();
        job.wrap.max_width = width.max(1.0);
        let (mut links, mut emojis, mut at) = (Vec::new(), Vec::new(), 0);
        for part in &message.parts {
            let mut push = |text: &str, format: TextFormat| {
                let from = at;
                at += text.chars().count();
                job.append(text, 0.0, format);
                from..at
            };
            match part {
                TextPart::Text(text) => {
                    push(text, TextFormat::simple(f.clone(), ink));
                }
                TextPart::Link(text, url) => links.push((push(text, TextFormat::simple(f.clone(), solid(theme, "AccentText"))), url.clone())),
                TextPart::Emoji(emoji) => match gradients.picture(&emoji.blob) {
                    // Uma letra invisível guarda o lugar da imagem.
                    Look::Ready(texture, size) => emojis.push((push("M", TextFormat::simple(font(EMOJI, Weight::Regular), Color32::TRANSPARENT)), texture, size)),
                    _ => {
                        push(&emoji.code, TextFormat::simple(f.clone(), ink));
                    }
                },
            }
        }
        Some(Body { galley: ui.fonts_mut(|fonts| fonts.layout_job(job)), links, emojis })
    }

    fn show(self, ui: &mut Ui, theme: &Theme, at: Pos2, actions: &mut Vec<ChatAction>) -> Response {
        let rect = Rect::from_min_size(at, self.galley.size());
        let id = ui.scope_id().with(("texto", at.x as i32, (at.y * 2.0) as i32));
        let mut response = ui.interact(rect, id, Sense::click_and_drag());
        for (range, texture, size) in &self.emojis {
            for spot in spans(&self.galley, range) {
                let spot = spot.translate(at.to_vec2());
                Gradients::contain(ui.painter(), *texture, *size, Rect::from_center_size(spot.center(), vec2(EMOJI, EMOJI)));
            }
        }
        let over = response.hover_pos().and_then(|pointer| {
            let inside = |range: &Range<usize>| spans(&self.galley, range).iter().any(|span| span.translate(at.to_vec2()).contains(pointer));
            self.links.iter().find(|(range, _)| inside(range)).map(|(_, url)| url.clone())
        });
        LabelSelectionState::label_text_selection(ui, &response, at, self.galley, solid(theme, "Text"), Stroke::NONE);
        if let Some(url) = over {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if response.clicked() {
                actions.push(ChatAction::OpenLink(url.clone()));
            }
            response = response.hint(link_tip(&url));
        }
        response
    }
}

/// O domínio de verdade e o endereço inteiro: o texto do link pode enganar.
fn link_tip(url: &str) -> String {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest).split(['/', '?', '#']).next().unwrap_or_default();
    format!("Domínio real: {host}\n{url}")
}

/// As caixas de um pedaço do texto, uma por linha.
fn spans(galley: &Galley, range: &Range<usize>) -> Vec<Rect> {
    let mut index = 0;
    let mut spans = Vec::new();
    for placed in &galley.rows {
        let mut span = Rect::NOTHING;
        for glyph in &placed.row.glyphs {
            if range.contains(&index) {
                span |= Rect::from_min_size(placed.pos + vec2(glyph.pos.x, 0.0), vec2(glyph.advance_width, placed.row.size.y));
            }
            index += 1;
        }
        index += usize::from(placed.ends_with_newline);
        if span.is_positive() {
            spans.push(span);
        }
    }
    spans
}

/// Uma reação medida: a caixa dela (a partir do canto da linha das reações) e a largura do texto.
struct Chip<'a> {
    rect: Rect,
    reaction: &'a Reaction,
    image: Option<(egui::TextureId, egui::Vec2)>,
    face: f32,
}

fn chips<'a>(ui: &Ui, gradients: &mut Gradients, reactions: &'a [Reaction], width: f32) -> Vec<Chip<'a>> {
    let (mut x, mut y) = (0.0, 2.0);
    reactions
        .iter()
        .map(|reaction| {
            let image = reaction.blob.as_ref().and_then(|blob| match gradients.picture(blob) {
                Look::Ready(texture, size) => Some((texture, size)),
                _ => None,
            });
            let face = if image.is_some() { 18.0 } else { widgets::raw_width(ui, &reaction.text, font(13.0, Weight::Regular)) };
            let w = 10.0 + face + 6.0 + widgets::text_width(ui, &reaction.count.to_string(), font(12.5, Weight::Medium)) + 10.0;
            if x > 0.0 && x + w > width {
                (x, y) = (0.0, y + CHIP + 4.0);
            }
            let rect = Rect::from_min_size(pos2(x, y), vec2(w, CHIP));
            x += w + 6.0;
            Chip { rect, reaction, image, face }
        })
        .collect()
}

fn chips_height(chips: &[Chip]) -> f32 {
    chips.last().map_or(0.0, |chip| chip.rect.max.y + 4.0 + 2.0)
}

fn show_chip(ui: &mut Ui, theme: &Theme, at: Pos2, chip: &Chip) -> bool {
    let rect = chip.rect.translate(at.to_vec2());
    let mine = chip.reaction.mine;
    let response = widgets::hit(ui, rect).hint(if mine { "Você reagiu. Clique para tirar." } else { "Clique para reagir também." });
    let (fill, border, ink) = match (mine, response.hovered()) {
        (true, _) => ("AccentSoft", "Accent", "AccentText"),
        (false, true) => ("SurfaceHover", "BorderStrong", "Text"),
        (false, false) => ("Surface", "Border", "TextMuted"),
    };
    ui.painter().rect(rect, CHIP / 2.0, solid(theme, fill), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
    let (x, cy) = (rect.min.x + 10.0, rect.center().y);
    match chip.image {
        Some((texture, size)) => Gradients::contain(ui.painter(), texture, size, Rect::from_center_size(pos2(x + 9.0, cy), vec2(18.0, 18.0))),
        None => {
            widgets::raw_text(ui, pos2(x, cy), Align2::LEFT_CENTER, &chip.reaction.text, font(13.0, Weight::Regular), solid(theme, ink));
        }
    }
    widgets::text(ui, pos2(x + chip.face + 6.0, cy), Align2::LEFT_CENTER, &chip.reaction.count.to_string(), font(12.5, Weight::Medium), solid(theme, ink));
    response.clicked()
}

/// A linha "Encaminhada".
const FORWARDED: f32 = 17.0;

/// Desenha a mensagem e devolve o lugar dela.
pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, message: &Message, actions: &mut Vec<ChatAction>) -> Rect {
    let left = rect.min.x + LEFT;
    let width = rect.max.x - RIGHT - left;
    // Mede o que vai na mensagem para reservar a altura certa.
    let mut height = 0.0;
    if message.show_header {
        height += 19.0 + 1.0;
    }
    if message.edited {
        height += FORWARDED;
    }
    if message.forwarded {
        height += FORWARDED;
    }
    let reply = message.reply.as_ref().map(|(author, snippet)| (author, snippet, 5.0 + 16.0 + 1.0 + 15.0 + 5.0 + 4.0));
    if let Some((_, _, h)) = reply {
        height += h;
    }
    // O texto começa 2 px depois do nome (a caixa de texto selecionável da 1.8.5 tem essa margem).
    let body = Body::new(ui, theme, gradients, message, width - 2.0);
    if let Some(body) = &body {
        height += body.galley.size().y + 2.0;
    }
    if let Some(card) = &message.embed {
        height += 2.0 + embed_size(card, width).y + 6.0;
    }
    if message.invite.is_some() {
        height += 2.0 + CARD + 6.0;
    }
    if let Some((_, h)) = message.image {
        height += 4.0 + h + 6.0;
    }
    // Um GIF que já toca não precisa do cartão do arquivo.
    let playing_gif = message.image.is_some() && message.file.as_ref().is_some_and(|file| file.gif && gradients.gifs.has_opened(&file.file.share));
    let file = message.file.as_ref().filter(|_| !playing_gif).map(|file| FileBox::new(ui, theme, file, width));
    if let Some(file) = &file {
        height += 2.0 + file.height() + 6.0;
    }
    let transcript = message.voice.as_ref().and_then(|card| voice::transcript(ui, theme, width, card));
    if message.voice.is_some() {
        height += 2.0 + voice::HEIGHT + 6.0;
    }
    if let Some(text) = &transcript {
        height += text.size().y + 4.0;
    }
    if let Some(card) = &message.sticker {
        height += 2.0 + sticker::size(card).y + 6.0;
    }
    if message.delivery.is_some() {
        height += 16.0 + 4.0;
    }
    let chips = chips(ui, gradients, &message.reactions, width);
    height += chips_height(&chips);
    let height = height.max(if message.show_header { 40.0 } else { 0.0 });
    let (slot, response) = ui.allocate_exact_size(vec2(rect.width(), height), Sense::click());
    // Fora da vista: a altura basta.
    if !ui.is_rect_visible(slot.expand(4.0)) {
        return slot;
    }
    let hovered = ui.rect_contains_pointer(slot);
    if message.mentions_me {
        ui.painter().rect_filled(slot, 0.0, solid(theme, "AccentSoft"));
    }
    if hovered {
        ui.painter().rect_filled(slot, 0.0, solid(theme, "SurfaceHover"));
    }
    let mut menu = response.secondary_clicked();
    let first_action = actions.len();
    let mut y = slot.min.y;
    if message.show_header {
        header(ui, theme, gradients, pos2(left, y), message, actions);
        y += 20.0;
    } else if hovered {
        // Nas seguintes de um grupo, a hora aparece ao lado ao passar o mouse.
        widgets::text(ui, pos2(left - 14.0, y + 3.0), Align2::RIGHT_TOP, &message.time_text, font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
    }
    if message.forwarded {
        let cy = y + FORWARDED / 2.0;
        let mark = widgets::text(ui, pos2(left, cy), Align2::LEFT_CENTER, "\u{E72D}", icon(11.0), solid(theme, "TextSubtle"));
        widgets::text(ui, pos2(mark.max.x + 5.0, cy), Align2::LEFT_CENTER, "Encaminhada", font(11.5, Weight::Medium), solid(theme, "TextSubtle"));
        y += FORWARDED;
    }
    if let Some((author, snippet, h)) = reply {
        if quote(ui, theme, Rect::from_min_size(pos2(left, y), vec2(width.min(460.0), h - 4.0)), author, snippet) {
            actions.push(ChatAction::GoTo(message.reply_to.clone()));
        }
        y += h;
    }
    if let Some(body) = body {
        let h = body.galley.size().y;
        menu |= body.show(ui, theme, pos2(left + 2.0, y), actions).secondary_clicked();
        y += h + 2.0;
    }
    if message.edited {
        let cy = y + FORWARDED / 2.0;
        widgets::text(ui, pos2(left, cy), Align2::LEFT_CENTER, "(editada)", font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
        y += FORWARDED;
    }
    if let Some(card) = &message.embed {
        let size = embed_size(card, width);
        let rect = Rect::from_min_size(pos2(left, y + 2.0), size);
        match &card.playing {
            Some(status) => playing(ui, theme, rect, card, status, actions),
            None => {
                if embed(ui, theme, gradients, rect, card) {
                    actions.push(ChatAction::WatchEmbed(message.id.clone()));
                }
            }
        }
        y += 2.0 + size.y + 6.0;
    }
    if let Some(title) = &message.invite {
        let card = Rect::from_min_size(pos2(left, y + 2.0), vec2(width.min(440.0), CARD));
        if invite(ui, theme, gradients, card, title) {
            actions.push(ChatAction::JoinInvite(message.id.clone()));
        }
        y += 2.0 + CARD + 6.0;
    }
    if let Some((w, h)) = message.image {
        picture(ui, theme, gradients, Rect::from_min_size(pos2(left, y + 4.0), vec2(w, h)), message, actions);
        y += 4.0 + h + 6.0;
    }
    if let Some(file) = file {
        let h = file.height();
        file.show(ui, theme, gradients, pos2(left, y + 2.0), actions);
        y += 2.0 + h + 6.0;
    }
    if let Some(card) = &message.voice {
        voice::show(ui, theme, gradients, pos2(left, y + 2.0), width, card, actions);
        y += 2.0 + voice::HEIGHT + 6.0;
    }
    if let Some(text) = transcript {
        let h = text.size().y;
        ui.painter().galley(pos2(left + 2.0, y - 2.0), text, solid(theme, "Text"));
        y += h + 4.0;
    }
    if let Some(card) = &message.sticker {
        let size = sticker::size(card);
        sticker::show(ui, theme, gradients, Rect::from_min_size(pos2(left, y + 2.0), size), card, actions);
        y += 2.0 + size.y + 6.0;
    }
    let card_menu = actions[first_action..].iter().position(|action| {
        matches!(action, ChatAction::File(_, FileAct::Menu) | ChatAction::Voice(_, VoiceAct::Menu) | ChatAction::Sticker(_, StickerAct::Menu))
    });
    if let Some(at) = card_menu {
        actions.insert(first_action + at, ChatAction::CardOf(message.id.clone()));
    }
    if let Some(delivery) = message.delivery {
        let (mark, label, hint) = delivery_text(delivery);
        let cy = y + 8.0;
        let m = widgets::text(ui, pos2(left, cy), Align2::LEFT_CENTER, mark, icon(11.0), solid(theme, "TextSubtle"));
        let t = widgets::text(ui, pos2(m.max.x + 6.0, cy), Align2::LEFT_CENTER, label, font(11.5, Weight::Regular), solid(theme, "TextSubtle"));
        widgets::hit(ui, m.union(t)).hint(hint);
        y += 20.0;
    }
    for chip in &chips {
        if show_chip(ui, theme, pos2(left, y), chip) {
            actions.push(ChatAction::ToggleReaction(message.id.clone(), chip.reaction.index));
        }
    }
    // As ferramentas ao passar o mouse: reagir (só nos canais) e responder.
    if hovered {
        let react = Rect::from_min_size(pos2(rect.max.x - 26.0 - 60.0, slot.min.y - 2.0), vec2(30.0, 30.0));
        let reply_button = react.translate(vec2(30.0, 0.0));
        if message.can_react && widgets::icon_button(ui, theme, react, g::EMOJI, 13.0, "Reagir com um emoji").clicked() {
            actions.push(ChatAction::React(message.id.clone()));
        }
        if widgets::icon_button(ui, theme, reply_button, g::REPLY, 13.0, "Responder").clicked() {
            actions.push(ChatAction::Reply(message.id.clone()));
        }
    }
    if menu {
        actions.push(ChatAction::MessageMenu(message.id.clone()));
    }
    slot
}

/// A foto, o nome com o cargo, a hora e o alfinete.
fn header(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: Pos2, message: &Message, actions: &mut Vec<ChatAction>) {
    let face = Rect::from_min_size(pos2(at.x - 14.0 - 38.0, at.y + 2.0), vec2(38.0, 38.0));
    let photo = gradients.photo(&message.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &message.author, palette: message.palette, photo, font_size: 15.0 });
    if widgets::hit(ui, face).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(ChatAction::OpenProfile(message.id.split(':').next().unwrap_or_default().to_owned()));
    }
    let name_ink = message.name_color.map_or_else(|| solid(theme, if message.mine { "AccentText" } else { "Text" }), |color| color.ink(theme));
    let name = widgets::raw_text(ui, at, Align2::LEFT_TOP, &message.author, font(14.0, Weight::SemiBold), name_ink);
    let mut x = name.max.x;
    if !message.role_tag.is_empty() {
        let f = font(9.0, Weight::Bold);
        let w = widgets::text_width(ui, &message.role_tag, f.clone()) + 10.0;
        let pill = Rect::from_min_size(pos2(x + 8.0, name.center().y - 7.0), vec2(w, 14.0));
        let ink = message.name_color.map_or_else(|| solid(theme, "AccentText"), |color| color.ink(theme));
        ui.painter().rect_filled(pill, 4.0, ink.gamma_multiply(0.16));
        ui.painter().label(pill.center(), Align2::CENTER_CENTER, &message.role_tag, f, ink);
        x = pill.max.x;
    }
    let time = widgets::text(ui, pos2(x + 9.0, name.center().y + 1.0), Align2::LEFT_CENTER, &message.time_text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
    widgets::hit(ui, time).hint(&message.full_time);
    if message.pinned {
        let pin = widgets::text(ui, pos2(time.max.x + 8.0, name.center().y + 1.0), Align2::LEFT_CENTER, g::PIN, icon(11.0), solid(theme, "AccentText"));
        widgets::hit(ui, pin).hint("Fixada");
    }
}

/// A mensagem respondida, com o traço do lado. `room` é o maior espaço que ela pode ocupar.
fn quote(ui: &mut Ui, theme: &Theme, room: Rect, author: &str, snippet: &str) -> bool {
    let (author_font, snippet_font) = (font(12.5, Weight::SemiBold), font(12.0, Weight::Regular));
    let w = (widgets::raw_width(ui, author, author_font.clone()).max(widgets::raw_width(ui, snippet, snippet_font.clone())) + 22.0).min(room.width());
    let quote = Rect::from_min_size(room.min, vec2(w, room.height()));
    ui.painter().rect_filled(quote, 6.0, solid(theme, "SurfaceSunken"));
    ui.painter().rect_filled(Rect::from_min_size(quote.min, vec2(3.0, quote.height())), egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, solid(theme, "AccentBorder"));
    widgets::raw_trimmed(ui, quote.min + vec2(10.0, 5.0), author, author_font, solid(theme, "AccentText"), w - 22.0);
    widgets::raw_trimmed(ui, quote.min + vec2(10.0, 22.0), snippet, snippet_font, solid(theme, "TextSubtle"), w - 22.0);
    widgets::hit(ui, quote).hint("Ir até a mensagem respondida").clicked()
}

/// O tamanho do cartão de um link, ou do player com a barra dele.
fn embed_size(card: &EmbedCard, width: f32) -> egui::Vec2 {
    if card.playing.is_none() {
        return vec2(width.min(440.0), CARD);
    }
    let (w, h) = match card.info.provider {
        "TikTok" => (325.0, 580.0),
        "Instagram" => (380.0, 520.0),
        "Google Drive" | "Google Docs" => (460.0, 320.0),
        _ => (460.0, 259.0),
    };
    vec2((w + 16.0f32).min(width), h + EMBED_BAR + 16.0)
}

fn embed(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, card: Rect, embed: &EmbedCard) -> bool {
    strips::card(ui, theme, card, "Border");
    let tile = Rect::from_min_size(card.min + vec2(12.0, 12.0), vec2(42.0, 42.0));
    form::tile(ui, theme, tile, Tile::Accent, "\u{E768}", 18.0, 11.0);
    let label = "Assistir aqui";
    let w = widgets::button_width(ui, label, 12.5, 14.0);
    let button = Rect::from_min_size(pos2(card.max.x - 12.0 - w, card.center().y - 17.0), vec2(w, 34.0));
    let x = tile.max.x + 12.0;
    let room = button.min.x - 12.0 - x;
    widgets::text_trimmed(ui, pos2(x, card.center().y - 19.0), embed.info.title, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
    let hint = format!("{} · toque para assistir aqui, sem sair do ScreenFlow", embed.info.provider);
    let line = widgets::text_trimmed(ui, pos2(x, card.center().y + 2.0), &hint, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), room);
    widgets::hit(ui, line).hint(&hint);
    widgets::primary_button(ui, theme, gradients, button, label, 12.5).clicked()
}

/// O player do link: a barra com "Abrir em janela" e "Fechar", e o lugar onde a página aparece.
fn playing(ui: &mut Ui, theme: &Theme, card: Rect, embed: &EmbedCard, status: &str, actions: &mut Vec<ChatAction>) {
    strips::card(ui, theme, card, "Border");
    let inner = card.shrink(8.0);
    let mut right = inner.max.x;
    for (label, action) in [("Fechar", ChatAction::CloseEmbed), ("Abrir em janela", ChatAction::PopOutEmbed)] {
        let w = widgets::button_width(ui, label, 12.0, 10.0);
        if widgets::ghost_button(ui, theme, Rect::from_min_size(pos2(right - w, inner.min.y), vec2(w, 28.0)), label, 12.0).clicked() {
            actions.push(action);
        }
        right -= w + 6.0;
    }
    widgets::text_trimmed(ui, pos2(inner.min.x + 2.0, inner.min.y + 5.0), embed.info.title, font(14.0, Weight::SemiBold), solid(theme, "Text"), right - inner.min.x - 8.0);
    let screen = Rect::from_min_max(inner.min + vec2(0.0, EMBED_BAR), inner.max);
    ui.painter().rect_filled(screen, 0.0, Color32::BLACK);
    if !status.is_empty() {
        let wrap = widgets::Wrap { width: screen.width() - 32.0, font: font(13.0, Weight::Regular), fill: Color32::WHITE, center: true, line_height: Some(18.0) };
        widgets::Lines::new(ui, status, wrap).paint_centered(ui.painter(), screen.center());
    }
    // A página do WebView2 não é cortada pela rolagem: só aparece inteira à vista.
    if ui.clip_rect().expand(0.5).contains_rect(screen) {
        actions.push(ChatAction::PlaceEmbed(screen));
    }
}

fn invite(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, card: Rect, title: &str) -> bool {
    strips::card(ui, theme, card, "Border");
    let tile = Rect::from_min_size(card.min + vec2(12.0, 12.0), vec2(42.0, 42.0));
    form::tile(ui, theme, tile, Tile::Accent, "\u{E716}", 18.0, 11.0);
    let label = "Entrar no servidor";
    let w = widgets::button_width(ui, label, 12.5, 14.0);
    let button = Rect::from_min_size(pos2(card.max.x - 12.0 - w, card.center().y - 17.0), vec2(w, 34.0));
    let x = tile.max.x + 12.0;
    let room = button.min.x - 12.0 - x;
    let name = widgets::text_trimmed(ui, pos2(x, card.center().y - 19.0), title, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
    widgets::hit(ui, name).hint(title);
    widgets::text_trimmed(ui, pos2(x, card.center().y + 2.0), "Convite de servidor do ScreenFlow", font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), room);
    widgets::primary_button(ui, theme, gradients, button, label, 12.5).clicked()
}

/// O quadro de agora de um GIF (nada: ainda não chegou). Pede ele, e pede o próximo quadro.
pub(crate) fn gif_frame(ui: &Ui, gradients: &mut Gradients, share: &str) -> Option<(egui::TextureId, egui::Vec2)> {
    let ArtLook::Ready(art) = gradients.gifs.get(share) else { return None };
    let texture = art.frame((ui.input(|i| i.time) * 1000.0) as i64);
    if art.animated() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(20));
    }
    Some((texture.id(), texture.resolution_vec2()))
}

fn picture(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, message: &Message, actions: &mut Vec<ChatAction>) {
    let response = widgets::hit(ui, rect).hint(&message.image_info).on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect(rect, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
    let subtle = solid(theme, "TextSubtle");
    let caption = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
    if let Some((texture, size)) = message.file.as_ref().filter(|file| file.gif).and_then(|file| gif_frame(ui, gradients, &file.file.share)) {
        Gradients::cover(ui.painter(), texture, size, rect, 12.0);
        if response.clicked() {
            actions.push(ChatAction::OpenImage(message.id.clone()));
        }
        if response.secondary_clicked() {
            actions.push(ChatAction::ImageMenu(message.id.clone()));
        }
        return;
    }
    match gradients.picture(&message.image_id) {
        Look::Ready(texture, size) => {
            Gradients::cover(ui.painter(), texture, size, rect, 12.0);
            if let Some(video) = message.file.as_ref().filter(|file| file.video) {
                ui.painter().circle_filled(rect.center(), 27.0, Color32::from_black_alpha(0xA6));
                ui.painter().label(rect.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, "\u{E768}", icon(20.0), Color32::WHITE);
                if !video.duration.is_empty() {
                    let f = font(11.5, Weight::SemiBold);
                    let w = widgets::text_width(ui, &video.duration, f.clone()) + 14.0;
                    let tag = Rect::from_min_size(rect.max - vec2(8.0 + w, 8.0 + 20.0), vec2(w, 20.0));
                    ui.painter().rect_filled(tag, 6.0, Color32::from_black_alpha(0xA6));
                    ui.painter().label(tag.center(), Align2::CENTER_CENTER, &video.duration, f, Color32::WHITE);
                }
                if response.clicked() {
                    actions.push(ChatAction::File(video.file.share.clone(), FileAct::Play));
                }
            } else if response.clicked() {
                actions.push(ChatAction::OpenImage(message.id.clone()));
            }
        }
        Look::Loading => {
            let small = rect.width() < 130.0 || rect.height() < 70.0;
            ui.painter().label(rect.center() - vec2(0.0, if small { 0.0 } else { 12.0 }), Align2::CENTER_CENTER, "\u{EB9F}", icon(22.0), subtle);
            if !small {
                ui.painter().label(rect.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, "Baixando a imagem…", caption, subtle);
            }
        }
        Look::Failed => {
            let label = "Tentar de novo";
            ui.painter().label(rect.center() - vec2(0.0, 18.0), Align2::CENTER_CENTER, "A imagem não chegou.", caption, subtle);
            let w = widgets::button_width(ui, label, 12.5, 12.0);
            if widgets::button(ui, theme, Rect::from_center_size(rect.center() + vec2(0.0, 12.0), vec2(w, 30.0)), label, 12.5).clicked() {
                actions.push(ChatAction::RetryImage(message.image_id.clone()));
            }
        }
    }
    if response.secondary_clicked() {
        actions.push(ChatAction::ImageMenu(message.id.clone()));
    }
}
