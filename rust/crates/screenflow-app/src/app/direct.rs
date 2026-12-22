//! As mensagens diretas e os amigos na janela.

use super::App;
use egui::Context;
use uuid::Uuid;

impl App {
    /// Abre uma conversa que já existe.
    pub(super) fn open_conversation(&mut self, _ctx: &Context, _peer: Uuid) {
        self.model.showing_direct = true;
        self.model.page = None;
    }

    /// Mostra os amigos disponíveis ou os pedidos.
    pub(super) fn open_friends(&mut self, _available: bool) {
        self.model.showing_direct = true;
        self.model.page = None;
    }
}
