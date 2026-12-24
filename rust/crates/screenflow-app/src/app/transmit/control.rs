//! O controle remoto do lado de quem transmite: os pedidos, o que está liberado, o registro e a tecla de pânico. Nada é
//! liberado sozinho: só o que for marcado na janela.

use super::super::App;
use super::{Live, StreamMode};
use crate::pages::transmit::{ControlAction, ControlRow, ControlView, DURATIONS, show_control};
use crate::room::rows::Clock;
use crate::ui::dialog::Dialog;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_control::gate::RemoteControlScope as Scope;
use screenflow_control::host::{GrantOutcome, RemoteControlHost};
use screenflow_security::b64;
use screenflow_control::requests::{RemoteControlAction as Logged, RemoteControlRequest, RemoteControlRequests, RequestOutcome};
use screenflow_room::net_time::NetTime;
use screenflow_room::notifications::{NotificationKind, NotificationRecord, NotificationTargetType};
use screenflow_session::host::{ViewerInfo, ViewerState};
use screenflow_session::tick_ms;
use screenflow_update::gamepad_driver::{self, DriverDownloader, DriverError};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Control {
    view: ControlView,
    requests: RemoteControlRequests,
    /// O aviso do sininho de cada pedido.
    notices: HashMap<Uuid, String>,
    sequence: u64,
    installing: bool,
    /// A chave de cada pessoa que pediu o controle nesta transmissão.
    keys: HashMap<Uuid, String>,
    /// Quem você cortou ou recusou: não volta sozinho até a próxima transmissão.
    paused: HashSet<String>,
    next_tick: Option<Instant>,
}

impl Control {
    pub(super) fn pending(&self) -> usize {
        self.requests.pending().len()
    }
}

/// O controle remoto da transmissão no ar. As setas e a tecla de pânico somem junto.
pub(super) struct LiveControl {
    pub(super) host: Arc<RemoteControlHost>,
    _pointers: Option<Box<dyn Any>>,
    _panic: Option<Box<dyn Any>>,
}

/// "chave nome" guardado nas configurações.
fn trusted(list: &[String]) -> Vec<(String, String)> {
    list.iter().filter_map(|entry| entry.split_once(' ')).map(|(key, name)| (key.to_owned(), name.to_owned())).collect()
}

/// A chave está no "sempre permitir" e não foi cortada nesta transmissão. O nome não conta: qualquer um escolhe o seu.
fn enters_without_asking(list: &[String], paused: &HashSet<String>, key: &str) -> bool {
    !paused.contains(key) && trusted(list).iter().any(|(k, _)| k == key)
}

fn now_ms() -> i64 {
    NetTime::now().to_unix_ms()
}

/// "mouse e teclado".
fn names(scope: Scope) -> String {
    let all = [(Scope::MOUSE, "mouse"), (Scope::KEYBOARD, "teclado"), (Scope::GAMEPAD, "controle de jogo")];
    let names: Vec<String> = all.into_iter().filter(|(flag, _)| scope.has(*flag)).map(|(_, name)| name.to_owned()).collect();
    if names.is_empty() { "nada".into() } else { screenflow_media::app_audio::MutedApp::join_names(&names) }
}

fn clock(ms: i64) -> String {
    let at = Clock::local().at(ms);
    format!("{:02}:{:02}", at.hour, at.minute)
}

impl App {
    /// A janela "Controle remoto do seu PC".
    pub(in crate::app) fn open_remote_control(&mut self, ctx: &Context) {
        self.show_window(ctx);
        self.transmit.control.view.open = true;
        for id in self.transmit.control.notices.values() {
            self.center.mark_read(id);
            self.platform.withdraw(id);
        }
    }

    /// Só a tela transmitida pode ser controlada.
    pub(super) fn attach_control(&mut self) {
        let post = self.jobs.post();
        let Some(studio) = self.transmit.studio.clone() else { return };
        let Some(live) = self.transmit.live.as_mut().filter(|live| live.mode == StreamMode::Screen) else { return };
        let Some(host) = studio.control(&live.session) else { return };
        // Transmissão nova: os cortes da anterior não valem mais.
        self.transmit.control.keys.clear();
        self.transmit.control.paused.clear();
        host.set_separate_mice(!self.store.current.shared_pointer);
        live.session.set_remote_input(Some(host.clone()));
        let changed = post.clone();
        host.on_changed(move || changed.send(|_, _| {}));
        // A tecla corta na hora, na thread dela; a tela só conta o que aconteceu.
        let session = Arc::downgrade(&live.session);
        let panic = studio.panic_key(Box::new(move || {
            let Some(session) = session.upgrade() else { return };
            let grants = session.remote_input().map(|control| control.all_grants()).unwrap_or_default();
            session.revoke_all_control();
            post.send(move |app, _| {
                app.pause_auto_control();
                for grant in &grants {
                    app.transmit.control.requests.record(now_ms(), grant.viewer_id, &grant.name, grant.scope, Logged::CutAll);
                }
                app.toasts.push(ToastKind::Warning, "Controle remoto cortado para todo mundo (Ctrl+Alt+F12).");
            });
        }));
        live.control = Some(LiveControl { _pointers: studio.pointers(host.clone()), host, _panic: panic });
    }

    pub(super) fn detach_control(&mut self, live: &mut Live) {
        if live.control.take().is_some() {
            live.session.revoke_all_control();
            live.session.set_remote_input(None);
        }
        self.transmit.control.requests.clear_pending();
        self.resolve_requests("Pedido encerrado (a pessoa saiu da transmissão).");
    }

    /// Fecha os avisos dos pedidos que não esperam mais resposta.
    fn resolve_requests(&mut self, outcome: &str) {
        let control = &mut self.transmit.control;
        let waiting: HashSet<Uuid> = control.requests.pending().iter().map(|r| r.viewer_id).collect();
        let over: Vec<Uuid> = control.notices.keys().filter(|id| !waiting.contains(id)).copied().collect();
        for id in over {
            if let Some(notice) = control.notices.remove(&id) {
                self.center.resolve(&notice, Some(outcome));
                self.platform.withdraw(&notice);
            }
        }
    }

    pub(super) fn control_requested(&mut self, ctx: &Context, request: RemoteControlRequest) {
        let Some(live) = self.transmit.live.as_ref().filter(|live| live.control.is_some()) else { return };
        let control = &mut self.transmit.control;
        match control.requests.submit(request.clone()) {
            // Recusado há pouco: a pessoa recebe "recusado" de novo, sem incomodar.
            RequestOutcome::Blocked => return live.session.deny_control(request.viewer_id),
            outcome => {
                let key = request.key.as_deref().map(b64::encode);
                if let Some(key) = &key {
                    control.keys.insert(request.viewer_id, key.clone());
                }
                if key.is_some_and(|key| self.auto_grant(&request, &key)) {
                    return;
                }
                if outcome == RequestOutcome::Duplicate {
                    return;
                }
            }
        }
        let control = &mut self.transmit.control;
        control.sequence += 1;
        let id = format!("remote:{}-{}-{}", request.viewer_id.simple(), request.at, control.sequence);
        if let Some(before) = control.notices.insert(request.viewer_id, id.clone()) {
            self.center.resolve(&before, Some("Substituído por um pedido novo."));
            self.platform.withdraw(&before);
        }
        let identity = if request.identity_verified { "identidade conferida" } else { "nome não conferido" };
        let address = request.address.as_ref().map(|a| format!(", de {a}")).unwrap_or_default();
        let title = format!("{} pediu para controlar este PC", request.name);
        let body = format!("Pediu: {} ({identity}{address}). Abra para escolher o que liberar ou recusar.", names(request.scopes));
        let open = control.view.open;
        let record = NotificationRecord {
            id: id.clone(),
            kind: NotificationKind::REMOTE_CONTROL_REQUEST,
            title,
            body,
            critical: true,
            sender_name: Some(request.name.clone()),
            sender_id: Some(request.viewer_id),
            target_type: NotificationTargetType::REMOTE_CONTROL,
            ..Default::default()
        };
        if open {
            let _ = self.center.post(record);
            self.center.mark_read(&id);
        } else {
            self.notice(ctx, record, None);
        }
    }

    pub(super) fn control_viewers_changed(&mut self) {
        let Some(live) = &self.transmit.live else { return };
        let here: HashSet<Uuid> = live.session.viewers().iter().chain(&live.session.relayed_viewers()).map(|v| v.id).collect();
        let requests = &mut self.transmit.control.requests;
        let gone: Vec<Uuid> = requests.pending().iter().map(|r| r.viewer_id).filter(|id| !here.contains(id)).collect();
        for id in &gone {
            requests.forget(*id);
        }
        if !gone.is_empty() {
            self.resolve_requests("Pedido encerrado (a pessoa saiu da transmissão).");
        }
    }

    /// Os prazos: a liberação por alguns minutos acaba sozinha, e um pedido esquecido expira.
    pub(super) fn sync_control_grants(&mut self) {
        let now = Instant::now();
        let t = &mut self.transmit;
        if t.control.next_tick.is_some_and(|at| now < at) {
            return;
        }
        t.control.next_tick = Some(now + Duration::from_secs(1));
        let Some((live, control)) = t.live.as_ref().and_then(|live| Some((live, live.control.as_ref()?))) else { return };
        for grant in control.host.tick(tick_ms()) {
            live.session.revoke_control(grant.viewer_id, true);
            t.control.requests.record(now_ms(), grant.viewer_id, &grant.name, grant.scope, Logged::GrantExpired);
            self.toasts.push(ToastKind::Info, format!("O prazo do controle de {} acabou.", grant.name));
        }
        if !t.control.requests.tick(now_ms()).is_empty() {
            self.resolve_requests("O pedido expirou sem resposta.");
        }
    }

    // ───────────────────────── A janela ─────────────────────────

    pub(in crate::app) fn show_remote_control(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        if !self.transmit.control.view.open {
            return;
        }
        self.fill_control();
        let view = &mut self.transmit.control.view;
        for action in self.shell.overlay(ui, |ui, theme, gradients| show_control(ui, theme, gradients, view)) {
            self.control_action(action);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// Quem pode ser controlador: quem assiste direto e quem, assistindo pelo servidor, abriu o canal do controle.
    fn controllers(&self) -> Vec<ViewerInfo> {
        let Some(live) = self.transmit.live.as_ref().filter(|live| live.control.is_some()) else { return Vec::new() };
        let mut people: Vec<ViewerInfo> = live.session.viewers().into_iter().filter(|v| v.state == ViewerState::Streaming && !v.is_server).collect();
        people.extend(live.session.relayed_viewers());
        people
    }

    fn fill_control(&mut self) {
        let viewers = self.controllers();
        let trusted = trusted(&self.store.current.trusted_controllers);
        let through_server = self.transmit.live.as_ref().is_some_and(|live| live.session.viewers().iter().any(|v| v.is_server && v.audience > 0));
        let control = &mut self.transmit.control;
        let host = self.transmit.live.as_ref().and_then(|live| live.control.as_ref()).map(|c| c.host.clone());
        let mut before = std::mem::take(&mut control.view.rows);
        let mut rows: Vec<ControlRow> = viewers
            .into_iter()
            .map(|viewer| {
                let scope = host.as_ref().map_or(Scope::NONE, |h| h.scope_of(viewer.id));
                let request = control.requests.find(viewer.id);
                let old = before.iter().position(|row| row.id == viewer.id).map(|i| before.swap_remove(i));
                let granted = !scope.is_none();
                let mut now = if granted {
                    let until = host.as_ref().and_then(|h| h.expires_at(viewer.id)).map(|at| format!(" (até {})", clock(now_ms() + at - tick_ms())));
                    format!("Liberado agora: {}{}.", names(scope), until.unwrap_or_default())
                } else {
                    "Nada liberado.".into()
                };
                if let Some(request) = request {
                    now += &format!(" Pediu às {}: {}.", clock(request.at), names(request.scopes));
                }
                let verified = viewer.member.is_some();
                ControlRow {
                    id: viewer.id,
                    name: viewer.name,
                    identity: if verified {
                        format!("IP {} · membro do servidor (identidade conferida pela assinatura)", viewer.address)
                    } else {
                        format!("IP {} · nome não conferido: confira quem é antes de liberar", viewer.address)
                    },
                    verified,
                    now,
                    // Começa com o que já está liberado, nunca com o que a pessoa pediu.
                    wanted: old.as_ref().map_or_else(|| [Scope::MOUSE, Scope::KEYBOARD, Scope::GAMEPAD].map(|flag| scope.has(flag)), |row| row.wanted),
                    duration: old.map_or(0, |row| row.duration),
                    granted,
                    asked: request.is_some(),
                    key: control.keys.get(&viewer.id).cloned(),
                    always: control.keys.get(&viewer.id).is_some_and(|key| trusted.iter().any(|(k, _)| k == key)),
                }
            })
            .collect();
        rows.sort_by_key(|row| !row.asked);
        let view = &mut control.view;
        view.trusted = trusted;
        view.own_mice = !self.store.current.shared_pointer;
        view.in_use = rows.iter().any(|row| row.granted);
        view.empty = if through_server {
            "Quem assiste pelo servidor aparece aqui quando pedir o controle, no botão do player. Precisa da versão 2.0.3 nos dois PCs e no servidor."
        } else if self.transmit.live.is_some() {
            "Ninguém está assistindo agora."
        } else {
            "Comece uma transmissão para liberar o controle de alguém."
        };
        view.driver_missing = host.is_some_and(|h| !h.gamepad_driver_available()) && !control.installing;
        view.rows = rows;
        view.history = control
            .requests
            .history()
            .iter()
            .rev()
            .take(12)
            .map(|entry| {
                let action = match entry.action {
                    Logged::Requested => "pediu",
                    Logged::Granted => "liberado",
                    Logged::Revoked => "cortado",
                    Logged::Denied => "pedido recusado",
                    Logged::RequestExpired => "pedido expirou sem resposta",
                    Logged::GrantExpired => "prazo da liberação acabou",
                    Logged::CutAll => "cortado (cortar tudo / pânico)",
                };
                format!("{}:{:02} · {} · {action} ({})", clock(entry.at), entry.at.div_euclid(1000).rem_euclid(60), entry.name, names(entry.scopes))
            })
            .collect();
    }

    fn control_action(&mut self, action: ControlAction) {
        let row = |app: &App, id: Uuid| app.transmit.control.view.rows.iter().find(|row| row.id == id).cloned();
        match action {
            ControlAction::Close => self.transmit.control.view = ControlView::default(),
            ControlAction::Grant(id) => {
                if let Some(row) = row(self, id) {
                    self.grant(&row);
                }
            }
            ControlAction::OwnMice(on) => {
                self.store.current.shared_pointer = !on;
                self.save("o mouse do controle remoto");
                if let Some(control) = self.transmit.live.as_ref().and_then(|live| live.control.as_ref()) {
                    control.host.set_separate_mice(on);
                }
            }
            ControlAction::Always(id, false) => {
                if let Some(key) = row(self, id).and_then(|row| row.key) {
                    self.forget_controller(&key);
                }
            }
            ControlAction::Always(id, true) => {
                let Some(row) = row(self, id) else { return };
                let Some(key) = row.key else { return };
                let text = "Quando pedir, essa pessoa vai controlar mouse, teclado e controle de jogo sem você confirmar, inclusive em janelas de administrador. Vale enquanto você estiver transmitindo.";
                let name = row.name;
                self.confirm(Dialog::confirm(format!("Sempre permitir {name}?"), text, "Sempre permitir", true), move |app, _| app.trust_controller(id, &key, &name));
            }
            ControlAction::Forget(key) => self.forget_controller(&key),
            ControlAction::Deny(id) => {
                let Some(row) = row(self, id) else { return };
                self.pause_auto(id);
                self.transmit.control.requests.deny(id, &row.name, now_ms());
                if let Some(live) = &self.transmit.live {
                    live.session.deny_control(id);
                }
                self.resolve_requests("Pedido recusado.");
                self.toasts.push(ToastKind::Info, format!("Pedido de {} recusado.", row.name));
            }
            ControlAction::Cut(id) => {
                if let Some(row) = row(self, id) {
                    self.pause_auto(id);
                    self.cut(id, &row.name);
                    self.toasts.push(ToastKind::Info, format!("Controle de {} cortado.", row.name));
                }
            }
            ControlAction::CutAll => {
                let Some((session, host)) = self.transmit.live.as_ref().and_then(|live| Some((&live.session, &live.control.as_ref()?.host))) else { return };
                let grants = host.all_grants();
                session.revoke_all_control();
                self.pause_auto_control();
                for grant in grants {
                    self.transmit.control.requests.record(now_ms(), grant.viewer_id, &grant.name, grant.scope, Logged::CutAll);
                }
                self.transmit.control.view.rows.clear();
                self.toasts.push(ToastKind::Info, "Controle remoto cortado para todo mundo.");
            }
            ControlAction::InstallDriver => self.install_driver(),
        }
    }

    /// Quem está no "sempre permitir" entra sem perguntar, pelo mesmo caminho do botão Liberar (os cargos continuam valendo).
    fn auto_grant(&mut self, request: &RemoteControlRequest, key: &str) -> bool {
        if !enters_without_asking(&self.store.current.trusted_controllers, &self.transmit.control.paused, key) {
            return false;
        }
        let Some(live) = &self.transmit.live else { return false };
        let scope = request.scopes;
        if scope.is_none() || !matches!(live.session.grant_control(request.viewer_id, scope, None), Some(GrantOutcome::Granted | GrantOutcome::GrantedWithoutGamepad)) {
            return false;
        }
        self.transmit.control.requests.approve(request.viewer_id, &request.name, scope, now_ms());
        self.resolve_requests(&format!("Liberado: {}.", names(scope)));
        self.toasts.push(ToastKind::Warning, format!("{} está controlando este PC (sempre permitir). Ctrl+Alt+F12 corta.", request.name));
        true
    }

    fn trust_controller(&mut self, id: Uuid, key: &str, name: &str) {
        let list = &mut self.store.current.trusted_controllers;
        list.retain(|entry| entry.split(' ').next() != Some(key));
        list.push(format!("{key} {name}"));
        self.transmit.control.paused.remove(key);
        self.save("quem pode controlar este PC");
        // Se o pedido está esperando, já libera.
        if let Some(request) = self.transmit.control.requests.find(id).cloned() {
            self.auto_grant(&request, key);
        }
    }

    fn forget_controller(&mut self, key: &str) {
        self.store.current.trusted_controllers.retain(|entry| entry.split(' ').next() != Some(key));
        self.save("quem pode controlar este PC");
        let ids: Vec<Uuid> = self.transmit.control.keys.iter().filter(|(_, k)| k.as_str() == key).map(|(id, _)| *id).collect();
        for id in ids {
            let name = self.transmit.control.view.rows.iter().find(|row| row.id == id).map_or_else(String::new, |row| row.name.clone());
            self.cut(id, &name);
        }
    }

    fn pause_auto(&mut self, id: Uuid) {
        if let Some(key) = self.transmit.control.keys.get(&id) {
            self.transmit.control.paused.insert(key.clone());
        }
    }

    /// "Cortar tudo" e a tecla de pânico: ninguém volta sozinho nesta transmissão.
    fn pause_auto_control(&mut self) {
        let all: Vec<String> = self.transmit.control.keys.values().cloned().collect();
        self.transmit.control.paused.extend(all);
    }

    fn cut(&mut self, id: Uuid, name: &str) {
        let Some((session, host)) = self.transmit.live.as_ref().and_then(|live| Some((&live.session, &live.control.as_ref()?.host))) else { return };
        let scope = host.scope_of(id);
        session.revoke_control(id, true);
        let control = &mut self.transmit.control;
        if !scope.is_none() {
            control.requests.record(now_ms(), id, name, scope, Logged::Revoked);
        }
        control.requests.forget(id);
        if let Some(row) = control.view.rows.iter_mut().find(|row| row.id == id) {
            row.wanted = [false; 3];
        }
        self.resolve_requests("Controle cortado.");
    }

    fn grant(&mut self, row: &ControlRow) {
        let flags = [Scope::MOUSE, Scope::KEYBOARD, Scope::GAMEPAD];
        let wanted = flags.into_iter().zip(row.wanted).filter(|(_, on)| *on).fold(Scope::NONE, |all, (flag, _)| all | flag);
        if wanted.is_none() {
            self.cut(row.id, &row.name);
            return self.toasts.push(ToastKind::Info, "Nada marcado: o controle desta pessoa foi cortado.");
        }
        let minutes = DURATIONS[row.duration.min(DURATIONS.len() - 1)].1;
        let expires = (minutes > 0).then(|| tick_ms() + minutes * 60_000);
        let Some(live) = &self.transmit.live else { return };
        let outcome = live.session.grant_control(row.id, wanted, expires);
        if matches!(outcome, Some(GrantOutcome::Granted | GrantOutcome::GrantedWithoutGamepad)) {
            self.transmit.control.requests.approve(row.id, &row.name, wanted, now_ms());
            self.resolve_requests(&format!("Liberado: {}.", names(wanted)));
        }
        let (kind, text) = match outcome {
            Some(GrantOutcome::Granted) => {
                let time = if minutes > 0 { format!(", por {minutes} min") } else { String::new() };
                (ToastKind::Success, format!("Liberado: {}{time}. Você pode cortar a qualquer momento.", names(wanted)))
            }
            Some(GrantOutcome::GrantedWithoutGamepad) => {
                (ToastKind::Warning, format!("Liberado: {}. Falta o driver do controle virtual (botão abaixo) para o controle de jogo funcionar.", names(wanted)))
            }
            Some(GrantOutcome::NotAllowed) => {
                (ToastKind::Warning, "Essa pessoa não tem a permissão \"Pedir controle remoto\" nos cargos deste servidor. Mude o cargo dela para liberar.".into())
            }
            None => (ToastKind::Warning, "Essa pessoa não está mais assistindo, ou usa uma versão sem controle remoto.".into()),
        };
        self.toasts.push(kind, text);
    }

    /// O driver do controle de jogo virtual: só depois de a pessoa aceitar o aviso (e a permissão do Windows).
    fn install_driver(&mut self) {
        let text = format!(
            "Para a outra pessoa usar um controle de jogo no seu PC, o Windows precisa do driver ViGEmBus {}, de {}. O ScreenFlow baixa do GitHub oficial do autor, confere se é exatamente o arquivo oficial e a assinatura digital, e instala. O Windows vai pedir permissão de administrador. Só acontece esta vez.",
            gamepad_driver::VERSION,
            gamepad_driver::PUBLISHER
        );
        self.confirm(Dialog::confirm("Instalar o driver do controle virtual?", text, "Instalar o driver", false), |app, _| {
            app.transmit.control.installing = true;
            app.toasts.push(ToastKind::Info, "Baixando o driver…");
            let post = app.jobs.post();
            let version = super::super::current_version();
            app.jobs.run(
                "instalar o driver do controle",
                move || {
                    let never = AtomicBool::new(false);
                    let path = DriverDownloader::new(version).download(&mut |_| {}, &never)?;
                    post.send(|app, _| app.toasts.push(ToastKind::Info, "Instalando o driver (aceite o pedido de permissão do Windows)…"));
                    run_installer(&path, &never)
                },
                |app, _, result: Result<u32, DriverError>| {
                    app.transmit.control.installing = false;
                    let (kind, text) = match result {
                        Ok(0 | 3010) => (ToastKind::Success, "Driver instalado.".to_owned()),
                        Ok(code) => (ToastKind::Warning, format!("O instalador terminou com o código {code}. Tente de novo ou reinicie o PC.")),
                        Err(DriverError::Cancelled(_)) => (ToastKind::Info, "Você recusou a permissão do Windows: o controle virtual não foi instalado.".into()),
                        Err(DriverError::Failed(error)) => (ToastKind::Warning, format!("Não deu para instalar o driver: {error}")),
                    };
                    app.toasts.push(kind, text);
                },
            );
        });
    }
}

#[cfg(windows)]
fn run_installer(path: &std::path::Path, cancel: &AtomicBool) -> Result<u32, DriverError> {
    gamepad_driver::install(path, cancel)
}

#[cfg(not(windows))]
fn run_installer(_: &std::path::Path, _: &AtomicBool) -> Result<u32, DriverError> {
    Err(DriverError::Failed("só funciona no Windows.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_key_enters_without_asking() {
        let list = vec!["chaveDaAna Ana Lu".to_owned()];
        let mut paused = HashSet::new();
        assert!(enters_without_asking(&list, &paused, "chaveDaAna"));
        // Mesmo nome com outra chave, o nome no lugar da chave e um pedaço da chave não entram.
        assert!(!enters_without_asking(&list, &paused, "outraChave"));
        assert!(!enters_without_asking(&list, &paused, "Ana"));
        assert!(!enters_without_asking(&list, &paused, "chaveDa"));
        assert!(!enters_without_asking(&[], &paused, "chaveDaAna"));
        // Cortada por você: não volta sozinha.
        paused.insert("chaveDaAna".to_owned());
        assert!(!enters_without_asking(&list, &paused, "chaveDaAna"));
    }
}
