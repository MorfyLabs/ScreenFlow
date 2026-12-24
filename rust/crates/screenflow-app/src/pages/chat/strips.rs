//! O que aparece entre as mensagens e a caixa de escrever: avisos, enquetes e o que está pronto para mandar.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::ChatAction;
use crate::model::{ChatView, KeyBanner, PendingRow, PollCard};
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::app::PENDING_PICTURE;
use crate::ui::form::{self, Tile};
use crate::ui::paint::{Gradients, Look};
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Pos2, Rect, Stroke, Ui, pos2, vec2};

/// O espaço embaixo de cada faixa.
const GAP: f32 = 10.0;

/// A altura de tudo, com o espaço embaixo de cada faixa.
pub(super) fn height(ui: &Ui, theme: &Theme, width: f32, chat: &ChatView) -> f32 {
    let restriction = chat.restriction.as_ref().map_or(0.0, |r| notice(ui, theme, width, &r.text).height().max(18.0) + 20.0 + 8.0);
    let polls = polls_height(ui, theme, width, &chat.polls);
    let reply = if chat.reply.is_some() { REPLY + GAP } else { 0.0 };
    let banner = chat.banner.as_ref().map_or(0.0, |banner| KeyStrip::new(ui, theme, width, banner).height() + GAP);
    let picture = if chat.attachment.is_some() { PICTURE + GAP } else { 0.0 };
    let files = chat.files.len().div_ceil(per_line(width)) as f32 * (PENDING.y + 8.0);
    let sticker = if chat.sticker.is_some() { PICTURE + GAP } else { 0.0 };
    let typing = if chat.typing.is_some() { TYPING } else { 0.0 };
    restriction + polls + reply + banner + picture + files + sticker + typing
}

pub(super) fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: Pos2, width: f32, chat: &mut ChatView, actions: &mut Vec<ChatAction>) {
    let mut y = at.y;
    let mut slot = |height: f32, gap: f32| {
        let rect = Rect::from_min_size(pos2(at.x, y), vec2(width, height));
        y += height + gap;
        rect
    };
    if let Some(restriction) = &chat.restriction {
        let text = notice(ui, theme, width, &restriction.text);
        let rect = slot(text.height().max(18.0) + 20.0, 8.0);
        card(ui, theme, rect, "AmberSoft");
        ui.painter().label(rect.min + vec2(12.0, 11.0), Align2::LEFT_TOP, "\u{E72E}", icon(16.0), solid(theme, "Amber"));
        text.paint(ui.painter(), rect.min + vec2(40.0, 10.0));
    }
    for (index, poll) in chat.polls.iter().enumerate() {
        let strip = PollStrip::new(ui, theme, width, poll);
        let last = chat.polls.get(index + 1).is_none_or(|next| next.kick != poll.kick);
        let rect = slot(strip.height(), if last { 10.0 } else { 8.0 });
        strip.show(ui, theme, gradients, rect, poll, actions);
    }
    if let Some((title, text)) = &chat.reply {
        let rect = slot(REPLY, GAP);
        card(ui, theme, rect, "Border");
        ui.painter().label(pos2(rect.min.x + 14.0, rect.center().y), Align2::LEFT_CENTER, "\u{E97A}", icon(16.0), solid(theme, "AccentText"));
        if close(ui, theme, rect, "Cancelar a resposta (Esc)") {
            actions.push(ChatAction::CancelReply);
        }
        two_lines(ui, theme, rect, 42.0, title, text);
    }
    if let Some(banner) = &chat.banner {
        let strip = KeyStrip::new(ui, theme, width, banner);
        let rect = slot(strip.height(), GAP);
        strip.show(ui, theme, gradients, rect, actions);
    }
    if let Some(info) = &chat.attachment {
        let rect = slot(PICTURE, GAP);
        card(ui, theme, rect, "Border");
        let face = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(64.0, 64.0));
        if let Look::Ready(texture, size) = gradients.picture(PENDING_PICTURE[usize::from(chat.direct.is_some())]) {
            Gradients::cover(ui.painter(), texture, size, face, 10.0);
        }
        ui.painter().rect_stroke(face, 10.0, Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
        if close(ui, theme, rect, "Tirar a imagem") {
            actions.push(ChatAction::RemoveAttachment);
        }
        two_lines(ui, theme, rect, 88.0, "Imagem pronta para mandar", info);
    }
    if !chat.files.is_empty() {
        let columns = per_line(width);
        let area = slot(chat.files.len().div_ceil(columns) as f32 * (PENDING.y + 8.0), 0.0);
        for (index, file) in chat.files.iter().enumerate() {
            let at = area.min + vec2((index % columns) as f32 * (PENDING.x + 8.0), (index / columns) as f32 * (PENDING.y + 8.0));
            if pending(ui, theme, gradients, Rect::from_min_size(at, PENDING), file) {
                actions.push(ChatAction::RemoveFile(file.id));
            }
        }
    }
    if let Some(draft) = &chat.sticker {
        let rect = slot(PICTURE, GAP);
        card(ui, theme, rect, "Border");
        super::sticker::draw(ui, gradients, &draft.key, Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(64.0, 64.0)), Some(ui.input(|i| i.time * 1000.0) as i64));
        if close(ui, theme, rect, "Tirar a figurinha (Esc)") {
            actions.push(ChatAction::RemoveSticker);
        }
        two_lines(ui, theme, rect, 88.0, &draft.title, &draft.text);
    }
    if let Some((text, recording)) = &chat.typing {
        typing(ui, theme, slot(TYPING, 0.0), text, *recording);
    }
}

/// A altura da resposta, da imagem pronta e de quem está digitando.
const REPLY: f32 = 16.0 + 38.0;
const PICTURE: f32 = 64.0 + 20.0;
const TYPING: f32 = 17.0 + 6.0;

/// Um arquivo anexado: 252 de largura, 40 do ícone e as margens.
const PENDING: egui::Vec2 = vec2(252.0, 40.0 + 16.0);

fn per_line(width: f32) -> usize {
    (((width + 8.0) / (PENDING.x + 8.0)) as usize).max(1)
}

/// Devolve se pediram para tirar o arquivo.
fn pending(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, file: &PendingRow) -> bool {
    card(ui, theme, rect, "Border");
    let tile = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(40.0, 40.0));
    match file.picture.as_ref().map(|id| gradients.picture(id)) {
        Some(Look::Ready(texture, size)) => Gradients::cover(ui.painter(), texture, size, tile, 10.0),
        _ => form::tile(ui, theme, tile, if file.warning { Tile::Amber } else { Tile::Accent }, file.glyph, 16.0, 10.0),
    }
    let x = tile.max.x + 10.0;
    let room = rect.max.x - 8.0 - 28.0 - 6.0 - x;
    let name = widgets::raw_trimmed(ui, pos2(x, rect.min.y + 11.0), &file.name, font(12.5, Weight::SemiBold), solid(theme, "Text"), room);
    widgets::hit(ui, name).on_hover_text(file.name.as_str());
    let ink = solid(theme, if file.warning { "Amber" } else { "TextSubtle" });
    let status = widgets::text_trimmed(ui, pos2(x, rect.min.y + 29.0), &file.status, font(11.5, Weight::Regular), ink, room);
    widgets::hit(ui, status).hint(&file.status);
    if let Some(progress) = file.progress {
        let bar = Rect::from_min_size(pos2(x, rect.max.y - 7.0), vec2(room, 3.0));
        form::progress_bar(ui, theme, gradients, bar, progress, solid(theme, "SurfaceSunken"));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    let close = Rect::from_center_size(pos2(rect.max.x - 8.0 - 14.0, rect.center().y), vec2(28.0, 28.0));
    widgets::icon_button(ui, theme, close, widgets::glyph::CLOSE, 11.0, "Tirar").clicked()
}

fn notice(ui: &Ui, theme: &Theme, width: f32, text: &str) -> Lines {
    Lines::new(ui, text, Wrap::left(width - 52.0, font(14.0, Weight::Regular), solid(theme, "Text"), 19.0))
}

/// O X de uma faixa.
fn close(ui: &mut Ui, theme: &Theme, rect: Rect, tooltip: &str) -> bool {
    let button = Rect::from_center_size(pos2(rect.max.x - 10.0 - 18.0, rect.center().y), vec2(36.0, 36.0));
    widgets::icon_button(ui, theme, button, widgets::glyph::CLOSE, 12.0, tooltip).clicked()
}

/// O título e a linha de baixo de uma faixa, a partir de `left`.
fn two_lines(ui: &mut Ui, theme: &Theme, rect: Rect, left: f32, title: &str, text: &str) {
    let x = rect.min.x + left;
    let room = rect.max.x - 10.0 - 36.0 - 8.0 - x;
    widgets::text_trimmed(ui, pos2(x, rect.center().y - 19.0), title, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
    widgets::text_trimmed(ui, pos2(x, rect.center().y + 2.0), text, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), room);
}

/// "Ana está digitando…", com os três pontos pulsando (ou o microfone, se alguém grava um áudio).
fn typing(ui: &Ui, theme: &Theme, rect: Rect, text: &str, recording: bool) {
    let time = ui.input(|i| i.time);
    // Vai e volta em 420 ms cada lado, um ponto depois do outro.
    let pulse = |delay: f64| {
        let phase = ((time - delay) / 0.42).rem_euclid(2.0);
        0.25 + 0.75 * (if phase > 1.0 { 2.0 - phase } else { phase }) as f32
    };
    let cy = rect.min.y + 8.5;
    let mut x = rect.min.x + 4.0;
    if recording {
        ui.painter().label(pos2(x, cy), Align2::LEFT_CENTER, "\u{E720}", icon(12.0), solid(theme, "Live").gamma_multiply(pulse(0.0)));
        x += 12.0 + 8.0;
    } else {
        for dot in 0..3 {
            ui.painter().circle_filled(pos2(x + 3.0, cy + 1.0), 3.0, solid(theme, "AccentText").gamma_multiply(pulse(f64::from(dot) * 0.16)));
            x += 9.0;
        }
        x += 5.0;
    }
    widgets::text_trimmed(ui, pos2(x, cy - 8.0), text, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), rect.max.x - x);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
}

/// O cartão de uma faixa (`InsetCard`).
pub(super) fn card(ui: &Ui, theme: &Theme, rect: Rect, border: &str) {
    ui.painter().rect(rect, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
}

fn polls_height(ui: &Ui, theme: &Theme, width: f32, polls: &[PollCard]) -> f32 {
    let lists = usize::from(polls.iter().any(|poll| poll.kick)) + usize::from(polls.iter().any(|poll| !poll.kick));
    polls.iter().map(|poll| PollStrip::new(ui, theme, width, poll).height() + 8.0).sum::<f32>() + lists as f32 * 2.0
}

/// Uma enquete: a pergunta, quem abriu, o placar e, para quem ainda pode votar, os botões.
struct PollStrip {
    lines: Vec<Lines>,
    /// "Sim" e "Não": o texto e a largura.
    buttons: Option<[(&'static str, f32); 2]>,
}

impl PollStrip {
    fn new(ui: &Ui, theme: &Theme, width: f32, poll: &PollCard) -> Self {
        let buttons = poll.can_vote.then(|| {
            let (yes, pads) = if poll.kick { ("Sim, expulsar", (12.0, 12.0)) } else { ("Sim", (16.0, 14.0)) };
            [(yes, widgets::button_width(ui, yes, 12.5, pads.0)), ("Não", widgets::button_width(ui, "Não", 12.5, pads.1))]
        });
        let room = width - 24.0 - 28.0 - buttons.map_or(0.0, |[yes, no]| 12.0 + yes.1 + 8.0 + no.1);
        let mut lines = vec![Lines::new(ui, &poll.title, Wrap::left(room, font(14.0, Weight::SemiBold), solid(theme, "Text"), 19.0))];
        for (text, ink) in [(&poll.subtitle, "TextSubtle"), (&poll.summary, "TextSubtle"), (&poll.status, "Amber")] {
            if !text.is_empty() {
                lines.push(Lines::new(ui, text, Wrap::left(room, font(12.0, Weight::Regular), solid(theme, ink), 17.0)));
            }
        }
        Self { lines, buttons }
    }

    fn height(&self) -> f32 {
        let text = self.lines.iter().map(|line| line.height() + 2.0).sum::<f32>() - 2.0;
        text.max(if self.buttons.is_some() { 32.0 } else { 0.0 }) + 20.0
    }

    fn show(self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, poll: &PollCard, actions: &mut Vec<ChatAction>) {
        card(ui, theme, rect, "AmberSoft");
        ui.painter().label(rect.min + vec2(12.0, 11.0), Align2::LEFT_TOP, "\u{E7BA}", icon(16.0), solid(theme, "Amber"));
        if let Some([yes, no]) = self.buttons {
            let y = rect.center().y - 16.0;
            let refuse = Rect::from_min_size(pos2(rect.max.x - 12.0 - no.1, y), vec2(no.1, 32.0));
            let accept = Rect::from_min_size(pos2(refuse.min.x - 8.0 - yes.1, y), vec2(yes.1, 32.0));
            if widgets::primary_button(ui, theme, gradients, accept, yes.0, 12.5).clicked() {
                actions.push(ChatAction::Vote(poll.id, poll.kick, true));
            }
            if widgets::button(ui, theme, refuse, no.0, 12.5).clicked() {
                actions.push(ChatAction::Vote(poll.id, poll.kick, false));
            }
        }
        let text = self.lines.iter().map(|line| line.height() + 2.0).sum::<f32>() - 2.0;
        let mut y = rect.center().y - text / 2.0;
        for line in self.lines {
            let height = line.height();
            line.paint(ui.painter(), pos2(rect.min.x + 40.0, y));
            y += height + 2.0;
        }
    }
}

struct KeyStrip {
    title: Lines,
    text: Lines,
}

impl KeyStrip {
    fn new(ui: &Ui, theme: &Theme, width: f32, banner: &KeyBanner) -> Self {
        let inner = width - 28.0 - 28.0;
        Self {
            title: Lines::new(ui, &banner.title, Wrap::left(inner, font(14.0, Weight::SemiBold), solid(theme, "Text"), 19.0)),
            text: Lines::new(ui, &banner.text, Wrap::left(inner, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0)),
        }
    }

    fn height(&self) -> f32 {
        12.0 + self.title.height() + 3.0 + self.text.height() + 10.0 + 32.0 + 12.0
    }

    fn show(self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, actions: &mut Vec<ChatAction>) {
        card(ui, theme, rect, "AmberSoft");
        let top = rect.min + vec2(14.0, 12.0);
        ui.painter().label(top + vec2(0.0, 1.0), Align2::LEFT_TOP, "\u{E7BA}", icon(16.0), solid(theme, "Amber"));
        let x = top.x + 28.0;
        let (title, text) = (self.title.height(), self.text.height());
        self.title.paint(ui.painter(), pos2(x, top.y));
        self.text.paint(ui.painter(), pos2(x, top.y + title + 3.0));
        let y = top.y + title + 3.0 + text + 10.0;
        let accept = Rect::from_min_size(pos2(x, y), vec2(widgets::button_width(ui, "Aceitar a chave nova", 12.5, 12.0), 32.0));
        let keep = Rect::from_min_size(pos2(accept.max.x + 8.0, y), vec2(widgets::button_width(ui, "Manter a antiga", 12.5, 12.0), 32.0));
        if widgets::primary_button(ui, theme, gradients, accept, "Aceitar a chave nova", 12.5).clicked() {
            actions.push(ChatAction::AcceptKey);
        }
        if widgets::button(ui, theme, keep, "Manter a antiga", 12.5).clicked() {
            actions.push(ChatAction::KeepKey);
        }
    }
}
