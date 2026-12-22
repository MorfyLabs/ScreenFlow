//! O menu aberto na janela: um de cada vez, e cada linha sabe o que fazer.

use super::App;
use crate::ui::menu::{Entry, Menu};
use crate::ui::toast::ToastKind;
use egui::Context;

type Do = Box<dyn FnOnce(&mut App, &Context) + Send>;

/// As linhas de um menu sendo montado.
#[derive(Default)]
pub(super) struct MenuRows {
    entries: Vec<Entry>,
    acts: Vec<Option<Do>>,
}

impl MenuRows {
    fn push(&mut self, entry: Entry, act: Option<Do>) -> &mut Self {
        self.entries.push(entry);
        self.acts.push(act);
        self
    }

    pub fn item(&mut self, text: impl Into<String>, glyph: &'static str, act: impl FnOnce(&mut App, &Context) + Send + 'static) -> &mut Self {
        self.push(Entry::Item { text: text.into(), glyph, danger: false, enabled: true, checked: false }, Some(Box::new(act)))
    }

    /// Uma linha que só funciona se `enabled`.
    pub fn item_if(&mut self, enabled: bool, text: impl Into<String>, glyph: &'static str, act: impl FnOnce(&mut App, &Context) + Send + 'static) -> &mut Self {
        self.push(Entry::Item { text: text.into(), glyph, danger: false, enabled, checked: false }, Some(Box::new(act)))
    }

    pub fn danger(&mut self, text: impl Into<String>, glyph: &'static str, act: impl FnOnce(&mut App, &Context) + Send + 'static) -> &mut Self {
        self.push(Entry::Item { text: text.into(), glyph, danger: true, enabled: true, checked: false }, Some(Box::new(act)))
    }

    /// Uma escolha, com o visto se é a de agora.
    pub fn choice(&mut self, checked: bool, text: impl Into<String>, glyph: &'static str, act: impl FnOnce(&mut App, &Context) + Send + 'static) -> &mut Self {
        self.push(Entry::Item { text: text.into(), glyph, danger: false, enabled: true, checked }, Some(Box::new(act)))
    }

    /// Um texto apagado, só para explicar.
    pub fn note(&mut self, text: impl Into<String>) -> &mut Self {
        self.push(Entry::Item { text: text.into(), glyph: "", danger: false, enabled: false, checked: false }, None)
    }

    pub fn title(&mut self, text: impl Into<String>) -> &mut Self {
        self.push(Entry::Title(text.into()), None)
    }

    pub fn separator(&mut self) -> &mut Self {
        self.push(Entry::Separator, None)
    }
}

pub(super) struct OpenMenu {
    menu: Menu,
    acts: Vec<Option<Do>>,
}

impl App {
    /// Abre o menu no ponteiro.
    pub(super) fn open_menu(&mut self, ctx: &Context, rows: MenuRows) {
        if rows.entries.is_empty() {
            return;
        }
        self.menu = Some(OpenMenu { menu: Menu::at_pointer(ctx, rows.entries), acts: rows.acts });
        ctx.request_repaint();
    }

    pub(super) fn show_menu(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(open) = &self.menu else { return };
        let Some(answer) = self.shell.overlay(ui, |ui, theme, _| open.menu.show(ui, theme)) else { return };
        let Some(mut open) = self.menu.take() else { return };
        if let Some(act) = answer.and_then(|index| open.acts[index].take()) {
            act(self, ctx);
        }
        ctx.request_repaint();
    }

    pub(super) fn copy_text(&mut self, ctx: &Context, text: String, done: &str) {
        ctx.copy_text(text);
        self.toasts.push(ToastKind::Success, done);
    }
}
