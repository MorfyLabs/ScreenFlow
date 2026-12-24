//! A janela da chamada (`CallWindow.cs`): no canto da tela quando alguém liga, enquanto você liga e durante a chamada.

use crate::i18n::ResponseTr as _;
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::dialog::danger_button;
use crate::ui::fonts::{Weight, font};
use crate::ui::paint::{self, Gradients};
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};

pub const WIDTH: f32 = 360.0;
/// A sombra em volta do cartão.
const MARGIN: f32 = 10.0;
const PADDING: f32 = 18.0;
const ROW: f32 = 40.0;
const BUTTON: f32 = 38.0;

#[derive(Clone, Debug)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub state: String,
    pub speaking: bool,
    pub muted: bool,
    pub can_remove: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Incoming { silenced: bool },
    Outgoing,
    Live { muted: bool, room: bool, host: bool },
    Ended,
}

#[derive(Clone, Debug)]
pub struct CallWindow {
    pub title: String,
    pub state: String,
    /// De quem é a letra da foto.
    pub initial: String,
    pub person: String,
    pub palette: usize,
    pub people: Vec<Person>,
    pub mode: Mode,
}

#[derive(Clone, Debug)]
pub enum CallWindowAction {
    Accept,
    Decline,
    Silence,
    HangUp,
    ToggleMute,
    Invite,
    Open,
    Remove(String),
}

enum Look {
    Primary,
    Plain,
    Danger,
}

fn buttons(mode: Mode) -> Vec<(&'static str, Look, CallWindowAction)> {
    use CallWindowAction as A;
    match mode {
        Mode::Ended => Vec::new(),
        Mode::Outgoing => vec![("Cancelar", Look::Danger, A::HangUp)],
        Mode::Incoming { silenced } => {
            let mut list = vec![("Atender", Look::Primary, A::Accept), ("Recusar", Look::Danger, A::Decline)];
            if !silenced {
                list.push(("Silenciar toque", Look::Plain, A::Silence));
            }
            list
        }
        Mode::Live { muted, room, host } => {
            let mut list = vec![(if muted { "Ligar microfone" } else { "Silenciar microfone" }, Look::Plain, A::ToggleMute)];
            if room && host {
                list.push(("Convidar", Look::Plain, A::Invite));
            }
            list.push(("Abrir chamada", Look::Plain, A::Open));
            let end = match (room, host) {
                (true, true) => "Encerrar para todos",
                (true, false) => "Sair da sala",
                _ => "Desligar",
            };
            list.push((end, Look::Danger, A::HangUp));
            list
        }
    }
}

/// Desenha a janela inteira. Devolve a altura de que ela precisa.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, call: &CallWindow, actions: &mut Vec<CallWindowAction>) -> f32 {
    let full = ui.ctx().content_rect();
    let card = full.shrink(MARGIN);
    paint::shadow(ui.painter(), card, 14.0, 24.0, 5.0, 0.45);
    ui.painter().rect(card, 14.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "BorderStrong")), StrokeKind::Inside);
    let left = card.min.x + 1.0 + PADDING;
    let right = card.max.x - 1.0 - PADDING;
    let top = card.min.y + 1.0 + PADDING;

    let face = Rect::from_min_size(pos2(left, top), vec2(52.0, 52.0));
    let photo = gradients.photo(&call.person);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &call.initial, palette: call.palette, photo, font_size: 21.0 });
    let x = face.max.x + 14.0;
    widgets::text_trimmed(ui, pos2(x, top + 2.0), &call.title, font(15.0, Weight::Bold), solid(theme, "Text"), right - x);
    let state = Lines::new(ui, &call.state, Wrap::left(right - x, font(12.5, Weight::Regular), solid(theme, "TextMuted"), 17.0));
    let text_end = top + 2.0 + 20.0 + 2.0 + state.height();
    state.paint(ui.painter(), pos2(x, top + 24.0));
    let mut y = text_end.max(face.max.y);

    if !call.people.is_empty() {
        y += 12.0;
        for person in &call.people {
            person_row(ui, theme, gradients, Rect::from_min_max(pos2(left, y), pos2(right, y + ROW)), person, actions);
            y += ROW;
        }
    }

    let list = buttons(call.mode);
    if !list.is_empty() {
        y += 14.0;
        let mut at = left;
        for (label, look, action) in list {
            let width = widgets::button_width(ui, label, 14.0, 12.0).max(90.0);
            if at > left && at + width > right {
                at = left;
                y += BUTTON + 8.0;
            }
            let rect = Rect::from_min_size(pos2(at, y), vec2(width, BUTTON));
            let clicked = match look {
                Look::Primary => widgets::primary_button(ui, theme, gradients, rect, label, 14.0).clicked(),
                Look::Plain => widgets::button(ui, theme, rect, label, 14.0).clicked(),
                Look::Danger => danger_button(ui, theme, rect, label),
            };
            if clicked {
                actions.push(action);
            }
            at += width + 8.0;
        }
        y += BUTTON + 8.0;
    }
    if call.mode != Mode::Ended {
        y += 6.0;
        let note = Lines::new(
            ui,
            "🔒 Sinais e áudio cifrados. Só quem foi convidado ouve.",
            Wrap::left(right - left, font(11.0, Weight::Regular), solid(theme, "TextSubtle"), 15.0),
        );
        let height = note.height();
        note.paint(ui.painter(), pos2(left, y));
        y += height;
    }
    y + PADDING + 1.0 + MARGIN - full.min.y
}

fn person_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, row: Rect, person: &Person, actions: &mut Vec<CallWindowAction>) {
    let face = Rect::from_min_size(pos2(row.min.x + 3.0, row.center().y - 14.0), vec2(28.0, 28.0));
    let photo = gradients.photo(&person.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: person.palette, photo, font_size: 12.0 });
    if person.speaking {
        ui.painter().circle_stroke(face.center(), 16.0, Stroke::new(2.0, solid(theme, "Success")));
    }
    let mut right = row.max.x;
    if person.can_remove {
        let width = widgets::button_width(ui, "Remover", 11.5, 8.0);
        let rect = Rect::from_min_size(pos2(right - width, row.center().y - 13.0), vec2(width, 26.0));
        let tip = format!("Tirar {} da sala (o segredo da sala muda)", person.name);
        if widgets::button(ui, theme, rect, "Remover", 11.5).hint(tip).clicked() {
            actions.push(CallWindowAction::Remove(person.id.clone()));
        }
        right = rect.min.x - 8.0;
    }
    let x = face.max.x + 13.0;
    let name = if person.muted { format!("{} 🔇", person.name) } else { person.name.clone() };
    widgets::text_trimmed(ui, pos2(x, row.min.y + 3.0), &name, font(14.0, Weight::SemiBold), solid(theme, "Text"), right - x);
    widgets::text(ui, pos2(x, row.max.y - 3.0), Align2::LEFT_BOTTOM, &person.state, font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
}
