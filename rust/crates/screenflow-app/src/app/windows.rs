//! As janelas por cima da tela que têm conteúdo próprio: cada uma guarda o que está sendo escolhido e sabe o que fazer.

use super::App;
use egui::{Context, Ui};

pub(super) trait Window: Send {
    /// Desenha e trata o que foi pedido. Falso: fechou.
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool;
}

impl App {
    /// Abre uma janela por cima das outras.
    pub(super) fn open_window(&mut self, window: impl Window + 'static) {
        self.windows.push(Box::new(window));
    }

    pub(super) fn show_windows(&mut self, ui: &mut Ui, ctx: &Context) {
        // A de cima é a que responde; as de baixo esperam.
        let Some(mut window) = self.windows.pop() else { return };
        let place = self.windows.len();
        if window.show(self, ui, ctx) {
            self.windows.insert(place, window);
        } else {
            ctx.request_repaint();
        }
    }
}
