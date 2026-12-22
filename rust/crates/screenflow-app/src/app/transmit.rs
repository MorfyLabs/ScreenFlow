//! A transmissão deste PC na janela.

use super::App;
use egui::Context;

impl App {
    /// O que está no ar e quantas pessoas assistem (nada: não está transmitindo).
    pub(super) fn live_summary(&self) -> Option<(String, usize)> {
        None
    }

    /// Ver a sua própria transmissão, no seu quadro da chamada.
    pub(super) fn watch_self(&mut self, _ctx: &Context) {}

    pub(super) fn open_transmit(&mut self, _ctx: &Context) {}

    pub(super) fn stop_broadcast(&mut self, _ctx: &Context) {}

    /// O atalho global da transmissão.
    pub(super) fn toggle_broadcast(&mut self, _ctx: &Context) {}
}
