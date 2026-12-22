//! O que as Configurações mostram do que está acontecendo agora, e os botões da sala privada e do chat guardado.

use super::App;
use crate::desk::FileDialog;
use crate::model::ArchivePill;
use crate::pages::settings::{Nav, PrivateAction, Tab};
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_room::{archive, cloud_folders};
use std::path::PathBuf;
use std::time::Duration;

/// De quanto em quanto tempo as abas com coisas vivas se atualizam.
const LIVE: Duration = Duration::from_millis(500);
const ARCHIVE_OFF: &str = "Desligado. As conversas ficam só enquanto o ScreenFlow está aberto.";

impl App {
    /// Preenche a aba aberta com o que se sabe agora.
    pub(super) fn fill_settings(&mut self, ctx: &Context) {
        self.fill_monitor_or_overview(ctx, self.model.settings.nav);
        match self.model.settings.nav.tab() {
            Some(Tab::Voice) => {
                let mic = self.mic_view(ctx);
                let private = self.rooms.private_room_view(&self.store.current);
                let archive = self.archive_view();
                let view = &mut self.model.settings;
                view.mic = mic;
                view.private_room = private;
                view.archive_on = self.store.current.chat_archive_enabled;
                view.archive_custom = self.store.current.chat_archive_folder.is_some();
                (view.archive_status, view.archive_path) = archive;
            }
            Some(Tab::Server) => {
                self.read_networks(false);
                self.read_tailscale(false);
                let networks = self.reachable_networks();
                let (tailscale, radmin) = (self.tailscale_card(), self.radmin_card());
                let (status, hosted) = (self.relay_text(self.model.settings.draft.server_role), self.relay.describe());
                let view = &mut self.model.settings;
                view.set_networks(&networks);
                (view.tailscale, view.radmin, view.server_status, view.hosted) = (tailscale, radmin, status, hosted);
                ctx.request_repaint_after(LIVE);
            }
            Some(Tab::Network) => {
                (self.model.settings.firewall_ok, self.model.settings.firewall_busy) = self.firewall_view();
                self.model.settings.diagnostics = self.diagnostics_text();
            }
            Some(Tab::Stream) => (self.model.settings.auto_result, self.model.settings.auto_busy) = self.auto_view(),
            _ => {}
        }
    }

    /// Um item da lista acabou de aparecer.
    pub(super) fn settings_shown(&mut self, nav: Nav) {
        if nav == Nav::Overview {
            self.overview_shown();
        }
        match nav.tab() {
            Some(Tab::Network) => {
                self.read_networks(true);
                self.check_firewall();
                self.write_diagnostics(false);
                let up = self.vpn.networks.clone();
                self.model.settings.set_networks(&up);
            }
            Some(Tab::Server) => {
                self.read_networks(true);
                self.read_tailscale(true);
            }
            _ => {}
        }
    }

    // ───────────────────────── Chat guardado ─────────────────────────

    fn archive_view(&self) -> ((String, &'static str), Option<String>) {
        let settings = &self.store.current;
        let folder = self.rooms.archive_folder().map(|folder| folder.to_string_lossy().into_owned());
        let custom = settings.chat_archive_folder.is_some();
        let status = if !settings.chat_archive_enabled {
            (ARCHIVE_OFF, "TextSubtle")
        } else if let Some(problem) = self.rooms.archive_problem() {
            return ((problem.to_owned(), "Warning"), folder);
        } else {
            match (folder.is_some(), custom) {
                (false, true) => ("Abrindo a pasta…", "TextSubtle"),
                (false, false) => ("Procurando o Google Drive deste PC…", "TextSubtle"),
                (true, true) => ("Guardando as conversas nesta pasta:", "Success"),
                (true, false) => ("Guardando no Google Drive, nesta pasta:", "Success"),
            }
        };
        ((status.0.to_owned(), status.1), folder)
    }

    /// O aviso no topo da conversa. Os servidores guardam o histórico neles, e não na pasta.
    pub(super) fn archive_pill(&self) -> Option<ArchivePill> {
        if self.rooms.active().is_space() {
            return None;
        }
        if let Some(problem) = self.rooms.archive_problem() {
            return Some(ArchivePill { text: "Chat não guardado", tip: problem.to_owned(), problem: true });
        }
        let folder = self.rooms.archive_folder()?;
        let text = if self.store.current.chat_archive_folder.is_some() { "Guardado na pasta" } else { "Guardado no Google Drive" };
        Some(ArchivePill { text, tip: format!("As conversas ficam guardadas em {}. Clique para abrir a pasta.", folder.display()), problem: false })
    }

    /// Liga, desliga ou muda a pasta: vale na hora.
    pub(super) fn set_archive(&mut self, on: bool, folder: Option<String>) {
        self.store.current.chat_archive_enabled = on;
        self.store.current.chat_archive_folder = folder;
        if !self.save("o chat guardado") {
            self.toasts.push(ToastKind::Warning, "Não deu para salvar a escolha do chat guardado.");
        }
        self.rooms.update_archive(&self.store.current);
    }

    pub(super) fn choose_archive(&mut self) {
        let start = self.store.current.chat_archive_folder.clone().map(PathBuf::from).or_else(|| self.rooms.archive_folder());
        self.jobs.run(
            "procurar a pasta do chat",
            move || start.filter(|folder| folder.is_dir()).or_else(cloud_folders::find_google_drive_here),
            |app, _, start| {
                let dialog = FileDialog::Folder { title: "Escolha a pasta em que o chat vai ficar guardado".into(), start };
                app.pick(dialog, |app, _, paths| {
                    if let Some(folder) = paths.first() {
                        app.set_archive(true, Some(archive::root_for(&folder.to_string_lossy())));
                    }
                });
            },
        );
    }

    pub(super) fn open_archive(&mut self) {
        if self.rooms.archive_folder().is_none() {
            return self.open_settings(Nav::Voice);
        }
        let opened = self.rooms.archive_folder().is_some_and(|folder| self.platform.open(&folder.to_string_lossy()).is_ok());
        if !opened {
            self.toasts.push(ToastKind::Warning, "O Windows não abriu a pasta do chat guardado.");
        }
    }

    // ───────────────────────── Sala privada ─────────────────────────

    pub(super) fn private_action(&mut self, ctx: &Context, action: PrivateAction) {
        let store = &mut self.store;
        match action {
            PrivateAction::Create { approved_only } => {
                let code = self.rooms.create_private_room(store, approved_only);
                self.copy_invite(ctx, code);
            }
            PrivateAction::Join(code) => {
                if self.rooms.join_private_room(store, &code) {
                    self.model.settings.private_invite.clear();
                    self.toasts.push(ToastKind::Success, "Você entrou na sala privada.");
                } else {
                    self.toasts.push(ToastKind::Warning, "Esse convite não é válido. Confira se copiou o código inteiro, começando por SF1-.");
                }
            }
            PrivateAction::Copy => {
                if let Some(code) = store.current.private_room_code.clone() {
                    self.copy_invite(ctx, code);
                }
            }
            PrivateAction::ApprovedOnly(on) => self.rooms.set_private_approved_only(store, on),
            PrivateAction::Approve(id) => self.rooms.approve_private_member(store, id),
            PrivateAction::Remove(id) => self.remove_from_private_room(id),
            PrivateAction::Unblock(id) => self.rooms.set_blocked(store, id, false),
            PrivateAction::Rotate => {
                if self.rooms.rotate_private_key(store) {
                    self.toasts.push(ToastKind::Success, "Chave trocada. Quem está na sala agora recebeu a nova; para os outros, mande o convite novo.");
                }
            }
            PrivateAction::Leave => {
                self.rooms.leave_private_room(store);
                self.toasts.push(ToastKind::Info, "Você voltou para a sala aberta da rede.");
            }
        }
    }

    fn copy_invite(&mut self, ctx: &Context, code: String) {
        ctx.copy_text(code);
        self.toasts.push(ToastKind::Success, "Convite copiado. Mande só para quem pode entrar na sala.");
    }

    /// Tira alguém da sala privada: a chave troca para os outros e a pessoa fica bloqueada aqui.
    pub(super) fn remove_from_private_room(&mut self, id: uuid::Uuid) {
        let name = self.rooms.person(id).map_or_else(|| "A pessoa".to_owned(), |person| person.name.clone());
        if self.rooms.remove_private_member(&mut self.store, id) {
            self.toasts.push(ToastKind::Success, format!("{name} saiu da sala privada e a chave foi trocada para os outros."));
        }
    }
}
