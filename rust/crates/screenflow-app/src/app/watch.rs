//! A transmissão que você assiste na janela.

use super::App;
use egui::Context;
use uuid::Uuid;

impl App {
    /// O que você está assistindo (nada: não está assistindo).
    pub(super) fn watching_summary(&self) -> Option<String> {
        None
    }

    /// Assiste a transmissão de alguém da sala.
    pub(super) fn watch_person(&mut self, _ctx: &Context, _person: Uuid) {}
}
