//! A chamada na janela.

use super::App;
use egui::Context;

impl App {
    /// Abre a chamada em que você está.
    pub(super) fn open_call(&mut self, _ctx: &Context) {}

    /// Os pedidos de controle remoto deste PC.
    pub(super) fn open_remote_control(&mut self, _ctx: &Context) {}
}
