//! As perguntas por cima da tela: uma de cada vez, e a resposta volta para quem perguntou.

use super::App;
use crate::ui::dialog::Dialog;
use egui::Context;

type Then = Box<dyn FnOnce(&mut App, &Context, Option<String>) + Send>;

pub(super) struct Ask {
    dialog: Dialog,
    /// O player que perguntou: se ele fecha, a pergunta some.
    owner: Option<u64>,
    then: Then,
}

impl App {
    /// Uma pergunta de um player; `then` recebe nada se a pessoa cancelou, ou o que foi escrito (vazio sem campo).
    pub(super) fn ask_for(&mut self, owner: u64, dialog: Dialog, then: impl FnOnce(&mut App, &Context, Option<String>) + Send + 'static) {
        self.asks.push(Ask { dialog, owner: Some(owner), then: Box::new(then) });
    }

    /// Uma pergunta do app; `then` só roda se a pessoa confirmou.
    pub(super) fn confirm(&mut self, dialog: Dialog, then: impl FnOnce(&mut App, &Context) + Send + 'static) {
        let then: Then = Box::new(move |app, ctx, answer| {
            if answer.is_some() {
                then(app, ctx);
            }
        });
        self.asks.push(Ask { dialog, owner: None, then });
    }

    /// Uma pergunta com um campo; `then` só roda se a pessoa confirmou, com o que foi escrito.
    pub(super) fn ask(&mut self, dialog: Dialog, then: impl FnOnce(&mut App, &Context, String) + Send + 'static) {
        let then: Then = Box::new(move |app, ctx, answer| {
            if let Some(answer) = answer {
                then(app, ctx, answer);
            }
        });
        self.asks.push(Ask { dialog, owner: None, then });
    }

    /// As perguntas de um player que fechou somem sem resposta.
    pub(super) fn drop_asks_of(&mut self, owner: u64) {
        self.asks.retain(|ask| ask.owner != Some(owner));
    }

    pub(super) fn show_asks(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let Some(ask) = self.asks.first_mut() else { return };
        let answer = self.shell.overlay(ui, |ui, theme, gradients| ask.dialog.show(ui, theme, gradients));
        if let Some(answer) = answer {
            let ask = self.asks.remove(0);
            (ask.then)(self, ctx, answer);
        }
    }
}
