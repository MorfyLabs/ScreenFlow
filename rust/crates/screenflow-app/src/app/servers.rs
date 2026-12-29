//! Os servidores por rede na janela (`ServerDialogs.cs`, `DiscoverServersWindow.cs` e os menus de `ChatPage.xaml.cs`):
//! adicionar, editar, convidar, descobrir os públicos e tirar da lista.

use screenflow_netroom::RoomServerState;
use super::roles::{Roles, Section};
use super::windows::Window;
use super::{App, Command};
use crate::app::menus::MenuRows;
use crate::pages::settings::Nav;
use crate::room::public::Listing;
use crate::room::service::News;
use crate::room::space::RulesNews;
use crate::room::spaces::{Edit, Link, Secret, network_secret};
use crate::theme::Theme;
use crate::ui::dialog::{self, Dialog, Field, Head};
use crate::ui::fonts::{Weight, font};
use crate::ui::form::{self, Tile};
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, BoxStyle, solid};
use egui::{Align2, Context, FontId, Key, Rect, Sense, Ui, pos2, vec2};
use screenflow_net::local_networks::{self, NetworkKind};
use screenflow_room::notifications::{NotificationKind, NotificationRecord};
use screenflow_room::spaces::{MAX_MANUAL_PEERS, MAX_SPACE_NAME_LENGTH, SpaceInvite, SpaceKeySource, clean_peer, keys};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// De quanto em quanto tempo a lista de "Descobrir servidores" é relida.
const LIST_EVERY: Duration = Duration::from_millis(500);

/// Como anda o que foi pedido numa janela.
#[derive(Clone, Default)]
enum Progress {
    #[default]
    Idle,
    Busy,
    Failed(String),
    Done,
}

type Shared = Arc<Mutex<Progress>>;

fn progress(shared: &Shared) -> Progress {
    shared.lock().map(|p| p.clone()).unwrap_or_default()
}

fn set(shared: &Shared, value: Progress) {
    if let Ok(mut slot) = shared.lock() {
        *slot = value;
    }
}

impl App {
    // ───────────────────────── Menus ─────────────────────────

    /// O botão + da coluna.
    pub(super) fn add_server_menu(&mut self, ctx: &Context) {
        let mut menu = MenuRows::default();
        menu.item("Adicionar um servidor…", "\u{E710}", |app, _| app.add_server())
            .item("Descobrir servidores na rede…", "\u{E774}", |app, _| app.discover_servers())
            .item("Adicionar um amigo pelo IP…", "\u{E8FA}", |app, _| app.ask_peer());
        self.open_menu(ctx, menu);
    }

    /// Botão direito num servidor (ou o ▾ do nome dele).
    pub(super) fn server_menu(&mut self, ctx: &Context, id: Option<Uuid>) {
        let Some(id) = id else { return self.network_room_menu(ctx) };
        let Some(server) = self.rooms.server(Some(id)) else { return };
        let Some(space) = server.space() else { return };
        let mut menu = MenuRows::default();
        if self.rooms.active().id() != Some(id) || self.model.showing_direct {
            menu.item("Abrir", "\u{E8A7}", move |app, _| app.show_server(Some(id)));
        }
        menu.item_if(server.unread() > 0, "Marcar tudo como lido", "\u{E8FB}", move |app, _| {
            if let Some(server) = app.rooms.server_mut(Some(id)) {
                server.mark_all_read();
            }
        });
        menu.separator();
        let has_secret = space.info.secret.is_some();
        if server.can_rename() {
            menu.item("Mudar o nome…", "\u{E8AC}", move |app, _| app.rename_server(id));
        } else if !space.rules.has_owner() && has_secret {
            menu.item("Reivindicar o servidor (para mudar o nome)…", "\u{E734}", move |app, _| app.open_roles(id, Section::Server));
        }
        menu.item("Editar a rede e a conexão…", "\u{E70F}", move |app, _| app.edit_server(id));
        if has_secret {
            menu.item("Copiar o convite…", "\u{E72D}", move |app, _| app.show_invite(id, false));
            let text = if server.is_owner() { "Cargos e servidor…" } else { "Cargos e pessoas…" };
            menu.item(text, "\u{E716}", move |app, _| app.open_roles(id, Section::Server));
        }
        menu.item("Adicionar alguém pelo IP…", "\u{E8FA}", move |app, _| {
            app.show_server(Some(id));
            app.ask_peer();
        });
        if space.info.connected {
            menu.item("Desconectar", "\u{E8CD}", move |app, _| app.rooms.set_server_connected(&mut app.store, id, false));
        } else {
            menu.item("Conectar", "\u{E8CE}", move |app, _| app.rooms.set_server_connected(&mut app.store, id, true));
        }
        if self.rooms.spaces().len() > 1 {
            menu.separator()
                .item("Mover para cima", "\u{E70E}", move |app, _| app.rooms.move_server(id, -1))
                .item("Mover para baixo", "\u{E70D}", move |app, _| app.rooms.move_server(id, 1));
        }
        menu.separator().danger("Remover o servidor…", "\u{E74D}", move |app, _| app.remove_server(id));
        self.open_menu(ctx, menu);
    }

    /// Mostra um servidor (nada: a sala da rede). O que estava sendo escrito em cada um continua nele.
    pub(super) fn show_server(&mut self, id: Option<Uuid>) {
        let before = self.rooms.active().id();
        if before != id && self.rooms.server(id).is_some() {
            // A resposta era a uma mensagem do outro servidor: não vai junto.
            let draft = super::chat::Compose { reply: None, ..self.take_compose(false) };
            self.server_drafts.insert(before, draft);
            let draft = self.server_drafts.remove(&id).unwrap_or_default();
            self.put_compose(false, draft);
            self.model.chat.info = None;
        }
        self.rooms.show_server(&mut self.store, id, false);
        self.model.showing_direct = false;
        self.model.page = None;
    }

    // ───────────────────────── Janelas ─────────────────────────

    /// O nome do servidor ScreenFlow em que este PC está agora (nada: sem servidor, ou fora dele).
    fn screenflow_server_name(&self) -> Option<String> {
        let status = self.rooms.server_status().filter(|status| status.state == RoomServerState::Connected)?;
        Some(status.name.unwrap_or(status.address))
    }

    pub(super) fn add_server(&mut self) {
        let screenflow = self.screenflow_server_name();
        // No servidor oficial, um servidor novo já vem só por ele.
        let only = (screenflow.is_some() && super::default_server::is_official(&self.store)).then(|| local_networks::RELAY_ONLY.to_owned());
        let form = LinkForm::new(only, &[]).with_screenflow(screenflow);
        self.open_window(AddServer { form, ..Default::default() });
    }

    pub(super) fn edit_server(&mut self, id: Uuid) {
        let screenflow = self.screenflow_server_name();
        let Some(space) = self.rooms.server(Some(id)).and_then(|server| server.space()) else { return };
        let info = &space.info;
        self.open_window(EditServer {
            id,
            name: space.name().to_owned(),
            network: info.network_name.clone().unwrap_or_default(),
            password: String::new(),
            invite: String::new(),
            form: LinkForm { open: true, ..LinkForm::new(info.adapter.clone(), &info.manual_peers).with_screenflow(screenflow) },
            shared: Shared::default(),
        });
    }

    pub(super) fn show_invite(&mut self, id: Uuid, created: bool) {
        self.open_window(Invite { id, created });
    }

    pub(super) fn open_roles(&mut self, id: Uuid, section: Section) {
        self.open_window(Roles::new(id, section));
    }

    pub(super) fn discover_servers(&mut self) {
        self.open_window(Discover { list: Vec::new(), read: None, text: None });
    }

    pub(super) fn rename_server(&mut self, id: Uuid) {
        let Some(name) = self.rooms.server(Some(id)).map(|server| server.title().to_owned()) else { return };
        let dialog = Dialog {
            tile: Tile::Cyan,
            glyph: "\u{E8AC}",
            title: "Mudar o nome do servidor".into(),
            message: "O nome vale para todo mundo no servidor.".into(),
            field: Some(Field { text: name, max: MAX_SPACE_NAME_LENGTH, ..Default::default() }),
            confirm: "Mudar o nome".into(),
            cancel: "Cancelar".into(),
            danger: false,
        };
        self.ask(dialog, move |app, _, name| {
            if let Err(problem) = app.rooms.rename_server(Some(id), &name) {
                app.toasts.push(ToastKind::Warning, problem);
            }
        });
    }

    pub(super) fn remove_server(&mut self, id: Uuid) {
        let Some(name) = self.rooms.server(Some(id)).map(|server| server.title().to_owned()) else { return };
        let message = "Você sai do servidor e a conversa guardada dele neste PC é apagada. Quem está nele continua com tudo; para voltar, adicione de novo (a mesma rede e senha, ou o convite).";
        self.confirm(Dialog::confirm(format!("Remover {name} deste PC?"), message, "Remover", true), move |app, _| {
            app.rooms.remove_server(&mut app.store, id);
            app.server_drafts.remove(&Some(id));
            if app.rooms.active().id() != Some(id) {
                let draft = app.server_drafts.remove(&app.rooms.active().id()).unwrap_or_default();
                app.put_compose(false, draft);
            }
            app.toasts.push(ToastKind::Info, format!("{name} saiu da sua lista."));
        });
    }

    fn server_added(&mut self, id: Uuid, created: bool) {
        self.show_server(Some(id));
        let Some(server) = self.rooms.server(Some(id)) else { return };
        let (name, network) = (server.title().to_owned(), server.space().is_some_and(|s| s.info.key_source == SpaceKeySource::Network));
        if created {
            return self.show_invite(id, true);
        }
        let text = format!("Servidor {name} adicionado. Quem estiver nele aparece em alguns segundos.");
        if network {
            self.toasts.push_with(ToastKind::Success, text + " Se foi você que criou essa rede, abra Cargos para virar o dono.", "Cargos", Command::Roles(id));
        } else {
            self.toasts.push(ToastKind::Success, text);
        }
    }

    // ───────────────────────── Novidades ─────────────────────────

    pub(super) fn server_news(&mut self, ctx: &Context, item: News) {
        match item {
            News::Public(text, joined) => {
                if joined {
                    self.show_server(self.rooms.active().id());
                }
                self.toasts.push(if joined { ToastKind::Success } else { ToastKind::Warning }, text);
            }
            News::Pending(name) => {
                self.toasts.push_with(ToastKind::Info, format!("{name} tem o convite da sala privada e está pedindo para entrar."), "Ver pedido", Command::Settings(Nav::Voice));
            }
            News::Poll(id, server, question) => {
                let record = NotificationRecord { id: format!("enquete-{}", id.simple()), kind: NotificationKind::SYSTEM, title: format!("Enquete em {server}"), body: question, ..Default::default() };
                self.notice(ctx, record, None);
            }
            News::Rules(_, _, RulesNews::Excluded(text)) => self.toasts.push(ToastKind::Warning, text),
            News::Rules(id, name, RulesNews::OtherOwner(key)) => {
                let record = NotificationRecord {
                    id: format!("dono-{}-{key}", id.simple()),
                    kind: NotificationKind::SYSTEM,
                    title: format!("Outro dono em {name}"),
                    body: format!("Alguém do servidor diz que o dono é outra pessoa (chave {key}). O ScreenFlow continua com o dono que já conhecia. Se foi o dono que reinstalou ou trocou de PC, confira com ele e aceite em Cargos."),
                    ..Default::default()
                };
                self.notice(ctx, record, Some(("Abrir Cargos", Command::Roles(id))));
            }
            News::ArchiveFailed(error) => {
                let record = NotificationRecord {
                    id: "chat-archive".into(),
                    kind: NotificationKind::SYSTEM,
                    title: "O chat não está sendo guardado".into(),
                    body: format!("{error} As conversas continuam na sala; quando a pasta voltar, as novas são guardadas de novo."),
                    ..Default::default()
                };
                self.notice(ctx, record, Some(("Configurações", Command::Settings(Nav::Voice))));
                self.toasts.push(ToastKind::Warning, format!("O chat não foi guardado na pasta: {error}"));
            }
            News::Message(..) | News::WentLive(_) | News::Direct(..) => {}
        }
    }
}

// ───────────────────────── A conexão ─────────────────────────

/// "Rede usada" e "IPs para chamar direto".
#[derive(Default)]
struct LinkForm {
    /// As opções estão à vista.
    open: bool,
    adapters: Vec<(Option<String>, String)>,
    chosen: usize,
    peers: String,
    /// O servidor ScreenFlow conectado agora (o nome dele): o servidor criado vai primeiro por ele.
    screenflow: Option<String>,
}

impl LinkForm {
    fn new(adapter: Option<String>, peers: &[String]) -> Self {
        let mut adapters = vec![
            (None, "Automático: Tailscale e, se faltar, Radmin VPN".to_owned()),
            (Some(local_networks::RELAY_ONLY.to_owned()), "Só o servidor ScreenFlow".into()),
            (Some("*".to_owned()), "Todas as redes ligadas deste PC".into()),
        ];
        for found in local_networks::space_adapters(Some("*")) {
            if !adapters.iter().any(|(name, _)| name.as_deref() == Some(found.adapter.as_str())) {
                adapters.push((Some(found.adapter.clone()), format!("Só {}", found.adapter)));
            }
        }
        let same = |name: &Option<String>| name.as_deref().map(str::to_lowercase) == adapter.as_deref().map(str::to_lowercase);
        let chosen = adapters.iter().position(|(name, _)| same(name)).unwrap_or_else(|| {
            let name = adapter.clone().unwrap_or_default();
            adapters.push((adapter.clone(), format!("Só {name} (desligado agora)")));
            adapters.len() - 1
        });
        Self { open: false, adapters, chosen, peers: peers.join(", "), screenflow: None }
    }

    /// Com o servidor ScreenFlow conectado, a escolha automática diz que ele vai na frente.
    fn with_screenflow(mut self, server: Option<String>) -> Self {
        if let Some(name) = &server {
            self.adapters[0].1 = format!("Automático: servidor ScreenFlow ({name}); Tailscale e Radmin de reserva");
        }
        self.screenflow = server;
        self
    }

    fn show(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.add_space(12.0);
        let label = if self.open { "Esconder as opções de conexão" } else { "Opções de conexão (rede usada e IPs)" };
        if form::link(ui, theme, label, 13.0).clicked() {
            self.open = !self.open;
        }
        if !self.open {
            return;
        }
        ui.add_space(12.0);
        self.fields(ui, theme);
    }

    fn fields(&mut self, ui: &mut Ui, theme: &Theme) {
        form::label(ui, theme, "Rede usada");
        let options: Vec<String> = self.adapters.iter().map(|(_, text)| text.clone()).collect();
        if let Some(index) = form::combo(ui, theme, "rede-do-servidor", self.chosen, &options) {
            self.chosen = index;
        }
        ui.add_space(6.0);
        let note = match &self.screenflow {
            Some(name) => format!(
                "Conectado ao servidor ScreenFlow {name}: conversa, voz e arquivos vão primeiro por ele (cifrados com a chave do servidor). A rede escolhida aqui é a reserva."
            ),
            None => "O Radmin VPN é o normal. Escolha outra rede (Tailscale, rede local) se o servidor for por ela.".into(),
        };
        form::caption(ui, theme, &note, 14.0);
        form::label(ui, theme, "IPs para chamar direto (opcional)");
        mono_field(ui, theme, &mut self.peers, "26.1.2.3, 26.4.5.6");
        form::caption(ui, theme, "Para quando alguém do servidor não aparece sozinho. Separe com vírgula; a porta é opcional (26.1.2.3:47802).", 0.0);
    }

    fn link(&self, name: &str) -> Result<Link, String> {
        let mut peers: Vec<String> = Vec::new();
        for typed in self.peers.split([',', ';', ' ', '\n', '\t']).map(str::trim).filter(|part| !part.is_empty()) {
            let clean = clean_peer(Some(typed)).ok_or_else(|| format!("\"{typed}\" não é um IP (exemplo: 26.1.2.3 ou 26.1.2.3:47802)."))?;
            if !peers.contains(&clean) {
                peers.push(clean);
            }
        }
        if peers.len() > MAX_MANUAL_PEERS {
            return Err(format!("No máximo {MAX_MANUAL_PEERS} IPs."));
        }
        let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
        Ok(Link { name, adapter: self.adapters.get(self.chosen).and_then(|(name, _)| name.clone()), peers })
    }
}

fn mono_field(ui: &mut Ui, theme: &Theme, value: &mut String, hint: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let style = BoxStyle { placeholder: hint, font: FontId::monospace(13.0), padding: vec2(14.0, 0.0), password: false };
    widgets::text_box_styled(ui, theme, rect, value, &style);
    ui.add_space(6.0);
}

fn password_field(ui: &mut Ui, theme: &Theme, value: &mut String) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let style = BoxStyle { placeholder: "", font: font(14.0, Weight::Regular), padding: vec2(14.0, 0.0), password: true };
    widgets::text_box_styled(ui, theme, rect, value, &style);
    limit(value, keys::MAX_PASSWORD_LENGTH);
}

pub(super) fn limit(value: &mut String, max: usize) {
    if value.chars().count() > max {
        *value = value.chars().take(max).collect();
    }
}

/// Uma legenda numa cor de aviso.
pub(super) fn colored(ui: &mut Ui, theme: &Theme, text: &str, key: &str, bottom: f32) {
    form::paragraph(ui, text, font(12.0, Weight::Regular), solid(theme, key), 17.0);
    ui.add_space(bottom);
}

/// O resultado da janela, com o Enter valendo como o botão.
fn accepted(app: &App, ui: &Ui, answer: Option<bool>, enabled: bool) -> Option<bool> {
    // Uma pergunta por cima responde primeiro.
    if !app.asks.is_empty() {
        return None;
    }
    answer.or_else(|| (enabled && ui.input(|i| i.key_pressed(Key::Enter))).then_some(true))
}

// ───────────────────────── Adicionar ─────────────────────────

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum AddMode {
    #[default]
    Network,
    Invite,
    Create,
}

#[derive(Default)]
struct AddServer {
    mode: AddMode,
    network: String,
    password: String,
    invite: String,
    name: String,
    form: LinkForm,
    shared: Shared,
}

impl Window for AddServer {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _ctx: &Context) -> bool {
        let state = progress(&self.shared);
        if matches!(state, Progress::Done) {
            return false;
        }
        let busy = matches!(state, Progress::Busy);
        let ready = match self.mode {
            AddMode::Network => !keys::normalize_network_name(Some(&self.network)).is_empty(),
            AddMode::Invite => !self.invite.trim().is_empty(),
            AddMode::Create => true,
        };
        let head = Head {
            tile: Tile::Cyan,
            glyph: "\u{E710}",
            title: "Adicionar um servidor",
            message: "Um servidor é um grupo só de quem você quer, dentro de uma rede do Radmin: canais de texto e de voz, conversa e transmissões ficam só entre quem está nele, cifrados.",
            confirm: match self.mode {
                _ if busy => "Abrindo…",
                AddMode::Network => "Adicionar",
                AddMode::Invite => "Entrar",
                AddMode::Create => "Criar servidor",
            },
            cancel: "Cancelar",
            width: 560.0,
        };
        let enabled = ready && !busy;
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, enabled, |ui, _| {
                let modes = [(AddMode::Network, "Rede do Radmin"), (AddMode::Invite, "Convite"), (AddMode::Create, "Criar um novo")];
                if let Some(mode) = segments(ui, theme, &modes, self.mode) {
                    self.mode = mode;
                    set(&self.shared, Progress::Idle);
                }
                match self.mode {
                    AddMode::Network => {
                        form::label(ui, theme, "Nome da rede no Radmin");
                        form::text_field(ui, theme, &mut self.network, "ex.: amigos-do-cs", 12.0);
                        limit(&mut self.network, keys::MAX_NETWORK_NAME_LENGTH);
                        form::label(ui, theme, "Senha da rede");
                        password_field(ui, theme, &mut self.password);
                        ui.add_space(6.0);
                        if self.password.is_empty() {
                            colored(ui, theme, "Sem senha, quem souber o nome da rede entra no servidor.", "Amber", 6.0);
                        }
                        form::caption(ui, theme, "Quem digitar o mesmo nome e a mesma senha cai no mesmo servidor, e só quem tem os dois vê e ouve o que acontece nele. A senha não fica guardada: vira a chave do servidor, protegida pelo Windows.", 14.0);
                    }
                    AddMode::Invite => {
                        form::label(ui, theme, "Convite");
                        mono_field(ui, theme, &mut self.invite, "SF3-… ou SF2-…");
                        limit(&mut self.invite, 260);
                        form::caption(ui, theme, "Peça o convite para quem já está no servidor (botão direito no servidor › Copiar o convite).", 14.0);
                    }
                    AddMode::Create => {
                        form::caption(ui, theme, "Um servidor novo, com uma chave só dele. Depois de criar, mande o convite para quem você quer nele.", 14.0);
                    }
                }
                form::label(ui, theme, if self.mode == AddMode::Create { "Nome do servidor" } else { "Nome que aparece para você (opcional)" });
                form::text_field(ui, theme, &mut self.name, "ex.: Amigos do CS", 0.0);
                limit(&mut self.name, MAX_SPACE_NAME_LENGTH);
                self.form.show(ui, theme);
                if let Progress::Failed(problem) = &state {
                    ui.add_space(12.0);
                    colored(ui, theme, problem, "Danger", 0.0);
                }
            })
        });
        match accepted(app, ui, answer, enabled) {
            Some(false) => return false,
            Some(true) => self.submit(app),
            None => {}
        }
        !matches!(progress(&self.shared), Progress::Done)
    }
}

impl AddServer {
    fn submit(&mut self, app: &mut App) {
        let link = match self.form.link(&self.name) {
            Ok(link) => link,
            Err(problem) => return set(&self.shared, Progress::Failed(problem)),
        };
        let shared = self.shared.clone();
        let result = match self.mode {
            AddMode::Network => {
                set(&self.shared, Progress::Busy);
                let (network, password) = (self.network.clone(), self.password.clone());
                let typed = network.clone();
                return app.jobs.run(
                    "chave da rede",
                    move || network_secret(&network, &password),
                    move |app, _, secret| {
                        let result = secret.and_then(|secret| app.rooms.add_network_server(&mut app.store, &typed, secret, link));
                        finish(app, &shared, result, false);
                    },
                );
            }
            AddMode::Invite => app.rooms.join_invite_server(&mut app.store, &self.invite, link),
            AddMode::Create => app.rooms.create_invite_server(&mut app.store, link),
        };
        finish(app, &shared, result, self.mode == AddMode::Create);
    }
}

fn finish(app: &mut App, shared: &Shared, result: Result<Uuid, String>, created: bool) {
    match result {
        Ok(id) => {
            set(shared, Progress::Done);
            app.server_added(id, created);
        }
        Err(problem) => set(shared, Progress::Failed(problem)),
    }
}

/// As abas redondas do topo de uma janela.
pub(super) fn segments<T: Copy + PartialEq>(ui: &mut Ui, theme: &Theme, options: &[(T, &str)], current: T) -> Option<T> {
    let widths: Vec<f32> = options.iter().map(|(_, label)| widgets::button_width(ui, label, 13.0, 16.0)).collect();
    let (slot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let frame = Rect::from_min_size(slot.min, vec2(widths.iter().sum::<f32>() + 8.0, 38.0));
    ui.painter().rect(frame, 19.0, solid(theme, "SurfaceRaised"), egui::Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
    let mut x = frame.min.x + 4.0;
    let mut chosen = None;
    for ((value, label), width) in options.iter().zip(widths) {
        let rect = Rect::from_min_size(pos2(x, frame.min.y + 4.0), vec2(width, 30.0));
        if widgets::segment(ui, theme, rect, label, *value == current).clicked() {
            chosen = Some(*value);
        }
        x += width;
    }
    ui.add_space(16.0);
    chosen
}

// ───────────────────────── Editar ─────────────────────────

struct EditServer {
    id: Uuid,
    name: String,
    network: String,
    password: String,
    invite: String,
    form: LinkForm,
    shared: Shared,
}

impl Window for EditServer {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        let state = progress(&self.shared);
        let Some(server) = app.rooms.server(Some(self.id)).filter(|_| !matches!(state, Progress::Done)) else { return false };
        let Some(space) = server.space() else { return false };
        let (can_rename, has_owner) = (server.can_rename(), space.rules.has_owner());
        let (by_network, has_secret) = (space.info.key_source == SpaceKeySource::Network, space.info.secret.is_some());
        let fingerprint = space.info.fingerprint();
        let title = format!("Editar {}", server.title());
        let busy = matches!(state, Progress::Busy);
        let head = Head {
            tile: Tile::Cyan,
            glyph: "\u{E70F}",
            title: &title,
            message: "O nome, a rede do servidor e como este PC acha quem está nele.",
            confirm: if busy { "Salvando…" } else { "Salvar" },
            cancel: "Cancelar",
            width: 560.0,
        };
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, !busy, |ui, _| {
                form::label(ui, theme, "Nome do servidor");
                ui.add_enabled_ui(can_rename, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    form::text_field(ui, theme, &mut self.name, "", 6.0);
                });
                limit(&mut self.name, MAX_SPACE_NAME_LENGTH);
                form::caption(
                    ui,
                    theme,
                    match (can_rename, has_owner) {
                        (true, _) => "Vale para todo mundo no servidor.",
                        (false, true) => "Só o dono do servidor, ou quem tem o cargo \"Gerenciar o servidor\", muda o nome.",
                        (false, false) => "Este servidor ainda não tem dono. Quem criou a rede reivindica o servidor em Cargos e então muda o nome.",
                    },
                    14.0,
                );
                if by_network {
                    form::label(ui, theme, "Nome da rede no Radmin");
                    form::text_field(ui, theme, &mut self.network, "ex.: amigos-do-cs", 12.0);
                    limit(&mut self.network, keys::MAX_NETWORK_NAME_LENGTH);
                    form::label(ui, theme, "Senha da rede");
                    password_field(ui, theme, &mut self.password);
                    ui.add_space(6.0);
                    if has_secret {
                        form::caption(ui, theme, "Para continuar na mesma rede, deixe a senha em branco. Para mudar de rede, digite o nome e a senha dela: os canais e a conversa guardados aqui do servidor antigo são apagados.", 14.0);
                    } else {
                        colored(ui, theme, "A chave do servidor não abriu neste PC (ela fica protegida pela sua conta do Windows). Digite a senha da rede de novo para abrir.", "Amber", 14.0);
                    }
                } else if !has_secret {
                    form::label(ui, theme, "Convite");
                    mono_field(ui, theme, &mut self.invite, "SF3-… ou SF2-…");
                    colored(ui, theme, "A chave do servidor não abriu neste PC (ela fica protegida pela sua conta do Windows). Cole o convite do servidor de novo para abrir.", "Amber", 14.0);
                }
                self.form.fields(ui, theme);
                if let Some(code) = &fingerprint {
                    ui.add_space(14.0);
                    form::caption(ui, theme, &format!("Código de segurança do servidor: {code}. Quem está no mesmo servidor vê o mesmo código."), 0.0);
                }
                if let Progress::Failed(problem) = &state {
                    ui.add_space(12.0);
                    colored(ui, theme, problem, "Danger", 0.0);
                }
            })
        });
        match accepted(app, ui, answer, !busy) {
            Some(false) => false,
            Some(true) => {
                self.submit(app, ctx);
                true
            }
            None => true,
        }
    }
}

impl EditServer {
    fn submit(&mut self, app: &mut App, ctx: &Context) {
        let link = match self.form.link(&self.name) {
            Ok(link) => link,
            Err(problem) => return set(&self.shared, Progress::Failed(problem)),
        };
        let Some(info) = app.rooms.server(Some(self.id)).and_then(|server| server.space()).map(|space| &space.info) else { return };
        let network = keys::clean_network_name(Some(&self.network));
        let known = keys::normalize_network_name(info.network_name.as_deref());
        let by_network = info.key_source == SpaceKeySource::Network;
        let retyped = by_network && (!self.password.is_empty() || info.secret.is_none() || keys::normalize_network_name(Some(&network)) != known);
        let pasted = !by_network && info.secret.is_none() && !self.invite.trim().is_empty();
        let edit = Edit { link, secret: None, network_name: None };
        let (id, shared) = (self.id, self.shared.clone());
        if pasted {
            return match SpaceInvite::parse(Some(&self.invite)) {
                None => set(&shared, Progress::Failed("Esse convite não é válido. Confira se copiou o código inteiro (começa com SF3- ou SF2-).".into())),
                Some(invite) => apply(app, ctx, id, Edit { secret: Some(Secret::new(invite.secret.clone())), ..edit }, shared),
            };
        }
        if !retyped {
            return apply(app, ctx, id, edit, shared);
        }
        set(&shared, Progress::Busy);
        let (typed, password) = (network.clone(), self.password.clone());
        app.jobs.run(
            "chave da rede",
            move || network_secret(&typed, &password),
            move |app, ctx, secret| match secret {
                Err(problem) => set(&shared, Progress::Failed(problem)),
                Ok(secret) => {
                    let edit = Edit { network_name: Some(network), secret: Some(secret), ..edit };
                    let other = edit.secret.as_ref().is_some_and(|secret| app.rooms.changes_network(id, secret));
                    if !other {
                        return apply(app, ctx, id, edit, shared);
                    }
                    set(&shared, Progress::Idle);
                    let text = "Com esse nome e essa senha, é o servidor de outra rede. Os canais e a conversa guardados aqui do servidor antigo são apagados deste PC (quem está nele continua com tudo).";
                    app.confirm(Dialog::confirm("Mudar para outro servidor?", text, "Mudar", true), move |app, ctx| apply(app, ctx, id, edit, shared));
                }
            },
        );
    }
}

fn apply(app: &mut App, ctx: &Context, id: Uuid, edit: Edit, shared: Shared) {
    // Quem estava na voz do servidor volta para o mesmo canal se ele abrir de novo.
    let server = app.rooms.server(Some(id));
    let voice = server.and_then(|server| server.voice_channel());
    match app.rooms.edit_server(&mut app.store, id, edit) {
        Err(problem) => set(&shared, Progress::Failed(problem)),
        Ok(()) => {
            set(&shared, Progress::Done);
            app.toasts.push(ToastKind::Success, "Servidor salvo.");
            if let Some(channel) = voice.filter(|_| !app.rooms.in_voice()) {
                app.join_voice_of(ctx, Some(id), &channel, false);
            }
        }
    }
}

// ───────────────────────── Convite ─────────────────────────

struct Invite {
    id: Uuid,
    created: bool,
}

impl Window for Invite {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        let Some(server) = app.rooms.server(Some(self.id)) else { return false };
        let Some((space, code)) = server.space().and_then(|space| Some((space, space.invite_code()?))) else { return false };
        let name = server.title();
        let title = if self.created { format!("{name} foi criado") } else { format!("Convite de {name}") };
        let fingerprint = space.info.fingerprint().unwrap_or_default();
        let head = Head {
            tile: Tile::Violet,
            glyph: "\u{E72D}",
            title: &title,
            message: "Mande este convite para quem você quer no servidor. A pessoa cola em Adicionar um servidor › Convite e entra.",
            confirm: "Copiar o convite",
            cancel: "Fechar",
            width: 540.0,
        };
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, _| {
                let width = ui.available_width();
                let text = widgets::Lines::new(ui, &code, widgets::Wrap::left(width - 28.0, FontId::monospace(13.0), solid(theme, "Text"), 19.0));
                let (rect, _) = ui.allocate_exact_size(vec2(width, text.height() + 24.0), Sense::hover());
                ui.painter().rect(rect, 10.0, solid(theme, "SurfaceSunken"), egui::Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
                text.paint(ui.painter(), rect.min + vec2(14.0, 12.0));
                ui.add_space(10.0);
                form::caption(ui, theme, &format!("Código de segurança: {fingerprint}. Quem entrar vê o mesmo código ao editar o servidor."), 6.0);
                colored(ui, theme, "Quem tem o convite entra no servidor: mande só para quem você quer nele.", "Amber", 0.0);
            })
        });
        match accepted(app, ui, answer, true) {
            Some(true) => {
                app.copy_text(ctx, code, "Convite copiado.");
                false
            }
            Some(false) => false,
            None => true,
        }
    }
}

// ───────────────────────── Descobrir ─────────────────────────

struct Discover {
    list: Vec<Listing>,
    read: Option<Instant>,
    text: Option<(String, bool)>,
}

/// "3 pessoas · Radmin VPN".
fn about(listing: &Listing) -> String {
    let people = if listing.members == 1 { "1 pessoa".to_owned() } else { format!("{} pessoas", listing.members) };
    let address = listing.source.parse::<std::net::SocketAddr>().map(|source| source.ip());
    let place = match address {
        Ok(ip) if local_networks::classify(None, None, ip) == NetworkKind::Radmin => "Radmin VPN",
        Ok(ip) if local_networks::is_tailscale(ip) => "Tailscale",
        Ok(ip) if local_networks::is_private(ip) => "rede local",
        _ => "na rede",
    };
    format!("{people} · {place}")
}

impl Window for Discover {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        if self.read.is_none_or(|at| at.elapsed() >= LIST_EVERY) {
            self.list = app.rooms.listings();
            self.read = Some(Instant::now());
        }
        ctx.request_repaint_after(LIST_EVERY);
        let head = Head {
            tile: Tile::Cyan,
            glyph: "\u{E774}",
            title: "Descobrir servidores",
            message: "Servidores que o dono deixou públicos na sua rede (Radmin, Tailscale ou rede local). Entrar é pedir ao dono; ele responde sozinho, e só o ScreenFlow dele precisa estar aberto.",
            confirm: "",
            cancel: "Fechar",
            width: 560.0,
        };
        let mut asked = None;
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, gradients| {
                if self.list.is_empty() {
                    form::caption(ui, theme, "Nenhum servidor público por aqui ainda. A lista se atualiza sozinha a cada poucos segundos.", 0.0);
                }
                for listing in &self.list {
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
                    ui.painter().rect(row, 12.0, solid(theme, "SurfaceRaised"), egui::Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
                    let label = if listing.mine { "Você já está" } else if listing.asked { "Pedindo…" } else { "Pedir para entrar" };
                    let width = widgets::button_width(ui, label, 13.0, 16.0);
                    let button = Rect::from_center_size(pos2(row.max.x - 14.0 - width / 2.0, row.center().y), vec2(width, 34.0));
                    let left = row.min.x + 16.0;
                    widgets::raw_trimmed(ui, pos2(left, row.min.y + 11.0), &listing.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), button.min.x - left - 12.0);
                    widgets::text(ui, pos2(left, row.min.y + 32.0), Align2::LEFT_TOP, &about(listing), font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                    ui.add_enabled_ui(!listing.mine && !listing.asked, |ui| {
                        if widgets::primary_button(ui, theme, gradients, button, label, 13.0).clicked() {
                            asked = Some(listing.key.clone());
                        }
                    });
                    ui.add_space(8.0);
                }
                if let Some((text, bad)) = &self.text {
                    ui.add_space(6.0);
                    colored(ui, theme, text, if *bad { "Danger" } else { "TextSubtle" }, 0.0);
                }
            })
        });
        if let Some(key) = asked {
            self.text = Some(match app.rooms.ask_to_join(&key) {
                Ok(()) => ("Pedido enviado. Aguarde a resposta do dono (alguns segundos).".into(), false),
                Err(problem) => (problem, true),
            });
            self.read = None;
        }
        accepted(app, ui, answer, false).is_none()
    }
}
