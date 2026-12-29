//! As transmissões que você assiste: conectar, qual delas toca o som, a tela cheia, a janela separada e a tela "Assistir".
//! Cada uma tem a sessão dela, com as threads dela; aqui só se trata o que elas avisaram.

use super::App;
use super::asks::Ask;
use crate::model::{Center, Page};
use crate::pages::call::{Part, Stream};
use crate::pages::player::{CameraPlace, Feed, Opening, Place, Player, PlayerAction, thousands};
use crate::pages::settings::Nav;
use crate::pages::watch::{Now, SessionCard, StateLine, WatchAction};
use crate::platform::{CaptureNote, RemoteCapture};
use crate::theme::{Mode, Theme};
use crate::ui::app_icon::{self, Badge};
use crate::ui::dialog::{Dialog, Field};
use crate::ui::form::Tile;
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::solid;
use base64::Engine;
use egui::{Context, Rect, ViewportBuilder, ViewportCommand, ViewportId, vec2};
use screenflow_control::gate::RemoteControlScope;
use screenflow_net::local_networks::{NetworkKind, classify, label, try_split_host_port};
use screenflow_protocol::control::{StreamMode, VideoCodec};
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::net_time::NetTime;
use screenflow_security::host_auth::{HostIdentityCheck, HostKeyStore, HostTrustDecision, pins};
use screenflow_security::signer;
use screenflow_security::stream_access::create_member_proof;
use crate::desk::SystemMedia;
use screenflow_session::viewer::{ConnectionState, ViewerHooks, ViewerOptions, ViewerSession, ViewerStatistics};
use screenflow_settings::settings::{ServerRole, StoredHostKey};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Quantas transmissões cabem na tela ao mesmo tempo.
// A tela mais as câmeras do teatro, com folga para quem entra quando fala.
const MAX_GRID: usize = 10;
/// De quanto em quanto tempo a lista de quem está ao vivo é conferida com a tela "Assistir" aberta.
const SESSIONS_EVERY: Duration = Duration::from_secs(1);
/// Quanto esperar as conexões se despedirem ao fechar o programa.
const GOODBYE: Duration = Duration::from_secs(2);

/// O que assistir.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct WatchRequest {
    pub host: String,
    pub port: i32,
    /// Pelo servidor: qual transmissão (o id de quem transmite).
    pub stream_id: Option<String>,
    pub server_password: Option<String>,
    pub name: Option<String>,
    pub mode: Option<StreamMode>,
    pub person: Option<Uuid>,
    /// A sua própria transmissão (a chave dela).
    pub self_view_token: Option<String>,
}

impl WatchRequest {
    pub fn key(&self) -> String {
        match &self.stream_id {
            Some(stream) => format!("{}:{}/{stream}", self.host.to_lowercase(), self.port),
            None => format!("{}:{}", self.host.to_lowercase(), self.port),
        }
    }

    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.host)
    }

    pub fn via_server(&self) -> bool {
        self.stream_id.is_some()
    }

    pub fn is_self(&self) -> bool {
        self.self_view_token.is_some()
    }
}

struct Watched {
    /// Um número só desta conexão (assistir de novo a mesma pessoa é outro).
    id: u64,
    request: WatchRequest,
    player: Player,
    /// Numa janela só dela; e essa janela está em tela cheia.
    window: bool,
    window_fullscreen: bool,
    /// O último estado já mostrado.
    seen: ConnectionState,
    /// O mouse e o teclado (ou só o controle de jogo) indo para o host.
    capture: Option<Capture>,
}

struct Capture {
    /// Só o controle de jogo, sem tocar no mouse e no teclado deste PC.
    gamepad_only: bool,
    running: Box<dyn RemoteCapture>,
}

pub(super) struct Watching {
    players: Vec<Watched>,
    /// O player que toca.
    active: Option<u64>,
    /// O player que cobre a janela inteira.
    fullscreen: Option<u64>,
    /// Como a janela estava antes da tela cheia.
    was_maximized: bool,
    next_id: u64,
    connecting: bool,
    decoders: Option<Vec<VideoCodec>>,
    /// O player é sempre escuro, com os degradês dele.
    theme: Theme,
    gradients: Gradients,
    next_sessions: Option<Instant>,
    /// Quem está ao vivo na rede, na ordem da tela.
    found: Vec<DiscoveryAnnouncement>,
    /// O ícone das janelas separadas, na cor do tema.
    icon: Option<Arc<egui::IconData>>,
    /// O player com som nos controles de mídia do Windows, e quando eles foram atualizados.
    system: Option<Box<dyn SystemMedia>>,
    system_at: Option<Instant>,
}

impl Watching {
    pub(super) fn new(color: Option<&str>) -> Self {
        Watching {
            players: Vec::new(),
            active: None,
            fullscreen: None,
            was_maximized: false,
            next_id: 1,
            connecting: false,
            decoders: None,
            theme: Theme::new(Mode::Dark, color),
            gradients: Gradients::default(),
            next_sessions: None,
            found: Vec::new(),
            icon: None,
            system: None,
            system_at: None,
        }
    }

    pub(super) fn set_color(&mut self, color: &str) {
        self.theme = Theme::new(Mode::Dark, Some(color));
        self.gradients.clear();
        self.icon = None;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    fn get(&mut self, id: u64) -> Option<&mut Watched> {
        self.players.iter_mut().find(|w| w.id == id)
    }

    /// As transmissões que aparecem na chamada (as da janela separada ficam fora).
    pub(super) fn streams(&self) -> Vec<Stream> {
        self.players
            .iter()
            .filter(|w| !w.window)
            .map(|w| Stream {
                key: w.player.key.clone(),
                person: w.player.person.map(|id| id.to_string()),
                screen: w.player.is_screen(),
                camera: w.player.camera_visible(),
            })
            .collect()
    }

    /// Desenha uma das transmissões da chamada (a do número em [`Self::streams`]).
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, index: usize, rect: Rect, part: Part, focus: Option<&str>, actions: &mut Vec<(u64, PlayerAction)>) {
        let count = self.players.iter().filter(|w| !w.window).count();
        let Some(watched) = self.players.iter_mut().filter(|w| !w.window).nth(index) else { return };
        // Quem está sendo controlado recebe o teclado mesmo com outras transmissões abertas ao lado.
        let keys = count == 1 || watched.player.controlling || focus == Some(&watched.player.key);
        if part == Part::Camera {
            return watched.player.camera_tile(ui, &self.theme, rect);
        }
        let (detached_camera, reserved) = match part {
            Part::Screen(reserved) => (true, reserved),
            _ => (false, None),
        };
        let place = Place { embedded: true, fullscreen: false, keys, detached_camera, reserved };
        let done = watched.player.show(ui, &self.theme, &mut self.gradients, rect, place);
        actions.extend(done.into_iter().map(|action| (watched.id, action)));
    }

    /// A transmissão que se pode controlar agora: a que toca ou, sem ela, a primeira que deixa.
    fn controllable(&self) -> Option<u64> {
        let can = |w: &&Watched| w.player.can_control();
        self.players.iter().filter(|w| Some(w.id) == self.active).find(can).or_else(|| self.players.iter().find(can)).map(|w| w.id)
    }
}

/// As chaves de quem transmite já vistas, como estavam ao conectar; as novas vão para as configurações.
struct PinStore {
    known: HashMap<String, Vec<u8>>,
    post: super::jobs::Post,
}

impl HostKeyStore for PinStore {
    fn find(&self, key: &str) -> Option<Vec<u8>> {
        self.known.get(key).cloned()
    }

    fn pin(&mut self, key: &str, public_key: &[u8]) {
        if !signer::is_valid_public_key(public_key) {
            return;
        }
        self.known.insert(key.to_owned(), public_key.to_vec());
        let (key, public_key) = (key.to_owned(), base64::engine::general_purpose::STANDARD.encode(public_key));
        self.post.send(move |app, _| {
            let keys = app.store.current.trusted_host_keys.get_or_insert_default();
            keys.retain(|(known, _)| *known != key);
            keys.push((key, Some(StoredHostKey { key: Some(public_key), last_seen: NetTime::now() })));
            // Passou do limite: saem as vistas há mais tempo.
            while keys.len() > pins::CAPACITY {
                let seen = |(_, stored): &(String, Option<StoredHostKey>)| stored.as_ref().map_or(i64::MIN, |stored| stored.last_seen.to_unix_ms());
                let Some(oldest) = (0..keys.len()).min_by_key(|i| seen(&keys[*i])) else { break };
                keys.remove(oldest);
            }
            app.save("a chave de quem transmite");
        });
    }
}

impl App {
    // ───────────────────────── Conectar ─────────────────────────

    /// Assiste a transmissão de alguém da sala.
    pub(super) fn watch_person(&mut self, ctx: &Context, person: Uuid) {
        let Some(who) = self.rooms.person(person).filter(|p| p.live).cloned() else { return };
        let mode = who.party.then_some(StreamMode::AudioOnly);
        if who.via_server {
            let Some((host, port, server_password)) = self.server_access() else {
                let text = format!("{} está transmitindo pelo servidor. Entre no mesmo servidor em Configurações › Servidor para assistir.", who.name);
                return self.toasts.push_with(ToastKind::Info, text, "Configurações", super::Command::Settings(Nav::Server));
            };
            self.show_for_watching(ctx);
            return self.connect(
                ctx,
                WatchRequest {
                    host,
                    port,
                    stream_id: Some(person.simple().to_string()),
                    server_password,
                    name: Some(who.name),
                    mode,
                    person: Some(person),
                    self_view_token: None,
                },
                false,
            );
        }
        let Some((address, port)) = who.watch else { return };
        self.show_for_watching(ctx);
        let request = WatchRequest { host: address.to_string(), port, name: Some(who.name), mode, person: Some(person), ..Default::default() };
        self.connect(ctx, request, false);
    }

    /// Traz a janela e abre onde o player vai aparecer.
    fn show_for_watching(&mut self, ctx: &Context) {
        self.show_window(ctx);
        self.model.settings.open = false;
        if self.store.current.player_in_own_window { self.model.page = Some(Page::Watch) } else { self.open_call(ctx) }
    }

    fn watch_state(&mut self, text: impl Into<String>, color: &'static str, can_cancel: bool) {
        self.model.watch.state = Some(StateLine { text: text.into(), color, can_cancel });
    }

    /// Conecta no que foi digitado: um IP ou o nome de um PC, com ":porta" se não for a de sempre.
    pub(super) fn connect_text(&mut self, ctx: &Context, text: &str) {
        let Some((host, port)) = try_split_host_port(Some(text), self.store.current.control_port) else {
            return self.watch_state("Digite o IP de quem transmite (por exemplo 26.12.34.56 ou 100.64.1.2) ou o nome do PC no Tailscale.", "Danger", false);
        };
        self.connect(ctx, WatchRequest { host, port, ..Default::default() }, false);
    }

    /// Abre uma transmissão. `own_window`: numa janela separada mesmo que a escolha geral seja a chamada.
    pub(super) fn connect(&mut self, ctx: &Context, request: WatchRequest, own_window: bool) {
        let key = request.key();
        if let Some(open) = self.watching.players.iter().find(|w| w.request.key() == key) {
            let (id, window) = (open.id, open.window);
            return if window {
                ctx.send_viewport_cmd_to(viewport(id), ViewportCommand::Focus);
            } else {
                self.model.call.focus = (self.watching.players.len() > 1).then_some(key);
                self.open_call(ctx);
            };
        }
        if self.watching.players.len() >= MAX_GRID {
            let text = format!("Você já está assistindo {MAX_GRID} transmissões ao mesmo tempo. Feche uma para abrir outra.");
            self.toasts.push(ToastKind::Warning, text.clone());
            return self.watch_state(text, "Warning", true);
        }
        if self.watching.connecting {
            return;
        }
        self.watching.connecting = true;
        if !request.via_server() && !request.is_self() {
            let settings = &mut self.store.current;
            let host = if request.port == settings.control_port { request.host.clone() } else { format!("{}:{}", request.host, request.port) };
            settings.remember_host(&host);
            self.save("os endereços recentes");
        }
        let text = if request.via_server() { format!("Conectando em {} pelo servidor…", request.label()) } else { format!("Conectando em {}…", request.host) };
        self.watch_state(text, "Warning", false);
        match self.watching.decoders.clone() {
            Some(decoders) => self.open_player(ctx, request, decoders, own_window),
            // Da primeira vez, descobrir o que a placa de vídeo decodifica leva um instante.
            None => self.jobs.run("procurar os decoders", screenflow_ffmpeg::video::supported_decoders, move |app, ctx, decoders| {
                app.watching.decoders = Some(decoders.clone());
                app.open_player(ctx, request, decoders, own_window);
            }),
        }
    }

    fn open_player(&mut self, ctx: &Context, request: WatchRequest, decoders: Vec<VideoCodec>, own_window: bool) {
        self.watching.connecting = false;
        if decoders.is_empty() && request.mode != Some(StreamMode::AudioOnly) {
            const MISSING: &str = "Nenhum decoder de vídeo foi encontrado: confira se a pasta 'ffmpeg' está junto do ScreenFlow.exe. Festas de música funcionam mesmo assim.";
            if request.mode.is_some() {
                return self.watch_state(MISSING, "Danger", false);
            }
            self.toasts.push(ToastKind::Warning, MISSING);
        }
        let settings = &self.store.current;
        // Quem transmite está na sala: tenta todos os IPs dele e fica com o primeiro que conectar.
        let live = if request.via_server() || request.is_self() { None } else { self.rooms.live_stream_at(&request.host) };
        let mut options = ViewerOptions::new(request.host.clone(), settings.device_name.clone());
        options.control_port = request.port;
        options.pin = request.server_password.clone();
        options.volume = settings.volume as f32;
        options.decoders = decoders;
        // (2.1.2) Não limita o tamanho pela tela de quem assiste: a qualidade é a que quem transmite escolheu (antes, um
        // monitor de 1080p puxava o 1440p de todo mundo para 1080p). Os quadros por segundo seguem a tela, que não mostra
        // mais do que isso.
        let screen = self.platform.screen().unwrap_or((1920, 1080, 60));
        (options.max_width, options.max_height, options.max_fps) = (7680, 4320, if request.is_self() { 480 } else { screen.2.max(60) });
        options.stream_id = request.stream_id.clone();
        options.via_server = request.via_server();
        options.alternate_hosts = live.iter().flat_map(|live| &live.addresses).map(ToString::to_string).filter(|a| *a != request.host).collect();
        options.server_access = live.as_ref().and_then(|live| live.access.clone());
        if options.server_access.is_none() {
            options.server_access = request.person.and_then(|person| self.rooms.live_access(person));
        }
        // Vendo a própria tela, a chave é a da transmissão no ar.
        options.seal = match request.is_self() {
            true => self.transmit.seal(),
            false => options.server_access.as_deref().map(screenflow_security::frame_seal::FrameSeal::new),
        };
        if options.server_access.is_some() {
            let (signer, me) = (self.rooms.signer(), self.rooms.self_id());
            options.member_proof = Some(Arc::new(move |transcript| Some(create_member_proof(&signer, me, transcript))));
        }
        if options.via_server && !request.is_self() {
            // O controle remoto pelo servidor vai cifrado até quem transmite, assinado com a chave deste PC.
            options.signer = Some(self.rooms.signer());
            let streamer = options.stream_id.as_deref().and_then(|id| Uuid::parse_str(id).ok());
            options.host_key = streamer.and_then(|person| self.rooms.known_people().key_of(person));
        }
        options.audio_output = !request.is_self();
        options.self_view_token = request.self_view_token.clone();
        options.speaker_id = settings.resolve_stream_speaker().map(str::to_owned);
        let camera = CameraPlace { corner: settings.player_camera_corner, x: settings.player_camera_x, y: settings.player_camera_y, width: settings.player_camera_width };
        let (volume, stats, window) = (settings.volume, settings.show_stats_overlay, settings.player_in_own_window || own_window);

        let id = self.watching.next_id;
        self.watching.next_id += 1;
        let feed = Arc::new(Feed::new(ctx));
        let session = Arc::new(ViewerSession::new(options, self.viewer_hooks(id, &request, &feed)));
        let player = Player::new(Opening {
            key: request.key(),
            label: request.label().to_owned(),
            person: request.person.or(live.map(|live| live.person)),
            is_self: request.is_self(),
            session: session.clone(),
            feed,
            mode: request.mode.unwrap_or_default(),
            volume,
            stats,
            camera,
        });
        let is_self = request.is_self();
        self.watching.players.push(Watched { id, request, player, window, window_fullscreen: false, seen: ConnectionState::Idle, capture: None });
        // A sua própria transmissão não tira o som de quem você já está assistindo.
        let active = if !is_self || self.watching.active.is_none() { Some(id) } else { self.watching.active };
        self.set_active_player(active);
        session.start();
        if !window {
            self.open_call(ctx);
        }
    }

    /// Como a sessão fala com a tela. O PIN e a identidade de quem transmite são perguntados na thread da sessão, que espera
    /// a resposta; se o player fechar antes, a resposta é "não".
    fn viewer_hooks(&self, id: u64, request: &WatchRequest, feed: &Arc<Feed>) -> ViewerHooks {
        let sink = feed.clone();
        let post = self.jobs.post();
        let (host, via_server) = (request.host.clone(), request.via_server());
        let pin_provider = move |wrong: bool| {
            let (sender, receiver) = channel();
            let host = host.clone();
            post.send(move |app, ctx| {
                app.show_window(ctx);
                if app.watching.get(id).is_none() {
                    return;
                }
                app.ask_for(id, pin_dialog(&host, wrong, via_server), move |app, _, answer| {
                    if let Some(password) = answer.as_ref().filter(|_| via_server) {
                        app.keep_server_password(id, password);
                    }
                    let _ = sender.send(answer);
                });
            });
            receiver.recv().ok().flatten()
        };
        let post = self.jobs.post();
        let host_identity = move |check: &HostIdentityCheck| {
            if check.decision == HostTrustDecision::New {
                let text = format!(
                    "Primeira conexão com {}: a chave dele ({}) ficou guardada neste PC.",
                    check.host_name,
                    check.fingerprint.as_deref().unwrap_or_default()
                );
                post.send(move |app, _| app.toasts.push(ToastKind::Info, text));
                return true;
            }
            let Some(dialog) = identity_dialog(check) else { return false };
            let (sender, receiver) = channel();
            post.send(move |app, ctx| {
                app.show_window(ctx);
                if app.watching.get(id).is_some() {
                    app.ask_for(id, dialog, move |_, _, answer| {
                        let _ = sender.send(answer.is_some());
                    });
                }
            });
            receiver.recv().unwrap_or(false)
        };
        let keys = self.store.current.trusted_host_keys.iter().flatten();
        let known = keys.filter_map(|(key, stored)| Some((key.clone(), signer::decode_public_key(stored.as_ref()?.key.as_deref())?))).collect();
        let post = self.jobs.post();
        let streamer = request.label().to_owned();
        let password_provider = move |wrong: bool| {
            let (sender, receiver) = channel();
            let streamer = streamer.clone();
            post.send(move |app, ctx| {
                app.show_window(ctx);
                if app.watching.get(id).is_none() {
                    return;
                }
                app.ask_for(id, pin_dialog(&streamer, wrong, false), move |_, _, answer| {
                    let _ = sender.send(answer);
                });
            });
            receiver.recv().ok().flatten()
        };
        ViewerHooks {
            password_provider: Some(Arc::new(password_provider)),
            events: Some(Arc::new(move |event| sink.push(event))),
            pin_provider: Some(Arc::new(pin_provider)),
            host_identity: Some(Arc::new(host_identity)),
            host_keys: Some(Box::new(PinStore { known, post: self.jobs.post() })),
            expected_host_key: None,
            playback: self.platform.playback(),
        }
    }

    /// A senha do servidor que deu certo fica salva para as próximas vezes.
    fn keep_server_password(&mut self, id: u64, password: &str) {
        if let Some(watched) = self.watching.get(id) {
            watched.request.server_password = Some(password.to_owned());
        }
        let settings = &mut self.store.current;
        if settings.server_role == ServerRole::Join && settings.server_password.as_deref() != Some(password) {
            settings.server_password = Some(password.to_owned());
            self.save("a senha do servidor");
        }
    }

    // ───────────────────────── A cada volta ─────────────────────────

    /// Trata o que as transmissões avisaram.
    /// Conta para o Windows o que está tocando e faz o que foi pedido nas teclas de mídia.
    fn sync_system_media(&mut self, ctx: &Context) {
        let wanted = self.store.current.system_media_controls;
        let Some((id, state)) = self.active_player().filter(|_| wanted).map(|w| (w.id, w.player.now_playing(w.request.label()))) else {
            (self.watching.system, self.watching.system_at) = (None, None);
            return;
        };
        if self.watching.system.is_none() {
            if self.watching.system_at.is_some() {
                // O Windows não deixou: não insiste a cada quadro.
                return;
            }
            self.watching.system_at = Some(Instant::now());
            self.watching.system = self.platform.system_media();
        }
        let Some(system) = &mut self.watching.system else { return };
        let buttons = system.take();
        if buttons.is_empty() {
            return system.update(state);
        }
        for button in buttons {
            let Some(watched) = self.watching.players.iter_mut().find(|w| w.id == id) else { return };
            for action in watched.player.media_button(button) {
                self.player_action(ctx, id, action);
            }
        }
    }

    pub(super) fn sync_watch(&mut self, ctx: &Context) {
        self.sync_system_media(ctx);
        if self.watching.players.is_empty() {
            return;
        }
        let in_call = self.model.center() == Center::Call && !self.desk.hidden && ctx.input(|i| i.viewport().minimized != Some(true));
        let count = self.watching.players.len();
        let full = self.watching.fullscreen;
        let mut lines = Vec::new();
        for watched in &mut self.watching.players {
            // Muitas na tela ao mesmo tempo gastam menos; o que ninguém vê só mantém a última imagem.
            let shown = watched.window || full.map_or(in_call, |id| id == watched.id);
            watched.player.limit(match count {
                _ if !shown => 1,
                1 => 0,
                2..=4 => 60,
                _ => 30,
            });
            watched.player.update(ctx);
            let state = watched.player.state;
            if state == watched.seen {
                continue;
            }
            watched.seen = state;
            lines.push((Some(watched.id) == self.watching.active, state, watched.request.label().to_owned(), watched.player.message.clone()));
        }
        for (active, state, label, message) in lines {
            match (active, state) {
                (true, ConnectionState::Connected) => self.watch_state(message, "Success", true),
                (true, ConnectionState::Error) => self.watch_state(message, "Danger", true),
                (_, ConnectionState::Closed) => {}
                (true, _) => self.watch_state(message, "Warning", true),
                // Uma transmissão sem som caiu ou deu erro: diz qual foi.
                (false, ConnectionState::Error) => self.watch_state(format!("{label}: {message}"), "Danger", false),
                (false, ConnectionState::Reconnecting) => self.watch_state(format!("{label}: {message}"), "Warning", false),
                (false, _) => {}
            }
        }
        let can = self.watching.controllable().is_some();
        if let Some(dock) = &mut self.model.voice {
            dock.can_remote = can;
        }
    }

    /// Só um player toca por vez.
    fn set_active_player(&mut self, active: Option<u64>) {
        self.watching.active = active;
        for watched in &mut self.watching.players {
            watched.player.set_silent(Some(watched.id) != active);
        }
    }

    /// O que está sendo assistido, para a dica do ícone e o seu cartão.
    pub(super) fn watching_summary(&self) -> Option<String> {
        let first = self.active_player()?;
        let count = self.watching.players.len();
        if count > 1 {
            return Some(format!("{count} transmissões em grade"));
        }
        Some(match &first.player.stats {
            Some(stats) if first.player.connected() && !first.player.is_party() => {
                format!("{}: {}p · {:.0} FPS · {:.0} ms", first.request.label(), stats.height, stats.fps, stats.round_trip_ms)
            }
            _ if first.player.connected() => format!("{}: festa de música", first.request.label()),
            _ => format!("Conectando em {}", first.request.label()),
        })
    }

    /// O que está sendo assistido: o número, se conectou, as estatísticas e de quem é.
    pub(super) fn watched_numbers(&self) -> Option<(u64, bool, Option<ViewerStatistics>, String)> {
        self.active_player().map(|w| (w.id, w.player.connected(), w.player.stats.clone(), w.request.label().to_owned()))
    }

    fn active_player(&self) -> Option<&Watched> {
        let players = &self.watching.players;
        players.iter().find(|w| Some(w.id) == self.watching.active).or(players.first())
    }

    // ───────────────────────── O que foi pedido no player ─────────────────────────

    pub(super) fn player_action(&mut self, ctx: &Context, id: u64, action: PlayerAction) {
        let silent = self.watching.get(id).is_some_and(|w| w.player.silent && !w.player.is_self);
        match action {
            PlayerAction::Close => self.close_player(ctx, id),
            PlayerAction::Fullscreen => self.toggle_fullscreen(ctx, id),
            PlayerAction::PopOut => {
                // Fecha e conecta de novo na janela separada, com o PIN já lembrado pela conexão nova quando preciso.
                let Some(request) = self.watching.get(id).map(|w| w.request.clone()) else { return };
                self.close_player(ctx, id);
                self.connect(ctx, request, true);
            }
            PlayerAction::TakeSound => self.set_active_player(Some(id)),
            PlayerAction::Clicked => {
                let count = self.watching.players.len();
                let Some(watched) = self.watching.get(id) else { return };
                let key = watched.player.key.clone();
                if !watched.window && self.model.center() == Center::Call && (count > 1 || self.model.call.in_voice) {
                    self.model.call.focus = (self.model.call.focus.as_ref() != Some(&key)).then_some(key);
                }
                if silent {
                    self.set_active_player(Some(id));
                }
            }
            PlayerAction::Volume(volume) => {
                self.store.current.volume = volume;
                self.save_soon();
            }
            PlayerAction::Stats(on) => {
                self.store.current.show_stats_overlay = on;
                self.save("as estatísticas do player");
            }
            PlayerAction::Camera(place) => {
                let settings = &mut self.store.current;
                (settings.player_camera_corner, settings.player_camera_x) = (place.corner, place.x);
                (settings.player_camera_y, settings.player_camera_width) = (place.y, place.width);
                self.save_soon();
            }
            PlayerAction::Control => self.control_clicked(ctx, id),
        }
    }

    /// O botão do controle remoto: larga, começa ou pede.
    fn control_clicked(&mut self, ctx: &Context, id: u64) {
        let Some(index) = self.watching.players.iter().position(|w| w.id == id) else { return };
        let watched = &mut self.watching.players[index];
        if watched.player.controlling {
            watched.player.controlling = false;
            watched.capture = None;
            return;
        }
        if watched.player.pc_scope().is_none() {
            return watched.player.ask_control(self.platform.gamepad_connected());
        }
        // Só um player controla por vez, e a captura completa toma o lugar da que só levava o controle de jogo.
        for other in &mut self.watching.players {
            other.capture = None;
        }
        // O teclado só vai para o host com o foco no player.
        ctx.memory_mut(|m| m.focused().inspect(|id| m.surrender_focus(*id)));
        self.start_capture(index, false);
    }

    fn start_capture(&mut self, index: usize, gamepad_only: bool) {
        let watched = &mut self.watching.players[index];
        let (id, post) = (watched.id, self.jobs.post());
        let notify = move |note| {
            post.send(move |app, ctx| match note {
                CaptureNote::GameMode(on) => {
                    if let Some(watched) = app.watching.get(id) {
                        watched.player.game_mode = on;
                        ctx.request_repaint();
                    }
                }
                CaptureNote::Exit => {
                    if let Some(watched) = app.watching.get(id) {
                        watched.player.game_mode = false;
                        watched.capture = None;
                    }
                }
                CaptureNote::Menu => {
                    if let Some(watched) = app.watching.get(id) {
                        watched.player.toggle_control_menu();
                        ctx.request_repaint();
                    }
                }
                CaptureNote::Pasting => {
                    app.toasts.push(ToastKind::Info, "Enviando para o outro PC… vai colar quando chegar.");
                }
                CaptureNote::PasteTooBig => {
                    app.toasts.push(ToastKind::Warning, "Não deu para colar no outro PC: o que você copiou passa de 25 MB.");
                }
                CaptureNote::VideoClicked => {
                    ctx.memory_mut(|m| m.focused().inspect(|id| m.surrender_focus(*id)));
                }
            });
        };
        let running = self.platform.capture_input(watched.player.session.clone(), gamepad_only, Arc::new(notify));
        watched.capture = running.map(|running| Capture { gamepad_only, running });
    }

    /// Diz ao controle remoto onde o player ficou nesta volta, e liga sozinho o controle de jogo que o host deixou.
    pub(super) fn sync_control(&mut self) {
        for index in 0..self.watching.players.len() {
            let watched = &mut self.watching.players[index];
            let spot = watched.player.spot.take();
            let scope = watched.player.session.control_scope();
            let allowed = watched.player.can_control();
            if watched.capture.as_ref().is_some_and(|c| !allowed || (!c.gamepad_only && watched.player.pc_scope().is_none())) {
                watched.capture = None;
            }
            let pad = allowed && scope.has(RemoteControlScope::GAMEPAD) && spot.is_some();
            if !pad && watched.capture.as_ref().is_some_and(|c| c.gamepad_only) {
                watched.capture = None;
            }
            // O controle de jogo sozinho não toma o lugar de ninguém.
            if pad && self.watching.players.iter().all(|w| w.capture.is_none()) {
                self.start_capture(index, true);
            }
            let watched = &mut self.watching.players[index];
            if let Some(capture) = &watched.capture {
                capture.running.update(spot);
            }
            watched.player.controlling = watched.capture.as_ref().is_some_and(|c| !c.gamepad_only);
            watched.player.gamepad_on = watched.capture.as_ref().is_some_and(|c| c.gamepad_only);
        }
    }

    /// O botão do controle remoto da chamada.
    pub(super) fn toggle_control(&mut self, ctx: &Context) {
        if let Some(id) = self.watching.controllable() {
            self.control_clicked(ctx, id);
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &Context, id: u64) {
        let Some(watched) = self.watching.get(id) else { return };
        if watched.window {
            watched.window_fullscreen = !watched.window_fullscreen;
            let on = watched.window_fullscreen;
            return ctx.send_viewport_cmd_to(viewport(id), ViewportCommand::Fullscreen(on));
        }
        if self.watching.fullscreen.is_some() {
            return self.leave_fullscreen(ctx);
        }
        self.watching.fullscreen = Some(id);
        self.watching.was_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Fullscreen(true));
    }

    fn leave_fullscreen(&mut self, ctx: &Context) {
        if self.watching.fullscreen.take().is_some() {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Fullscreen(false));
            if self.watching.was_maximized {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Maximized(true));
            }
        }
    }

    /// Fecha um player. A despedida da conexão pode demorar: fica numa thread.
    fn close_player(&mut self, ctx: &Context, id: u64) {
        let Some(index) = self.watching.players.iter().position(|w| w.id == id) else { return };
        if self.watching.fullscreen == Some(id) {
            self.leave_fullscreen(ctx);
        }
        let watched = self.watching.players.remove(index);
        self.drop_asks_of(id);
        let session = watched.player.session.clone();
        drop(watched);
        self.jobs.run("sair da transmissão", move || session.stop(), |_, _, ()| {});
        if self.watching.active == Some(id) {
            // O som passa para a última que sobrou.
            let next = self.watching.players.iter().rev().find(|w| !w.player.is_self).or(self.watching.players.last()).map(|w| w.id);
            self.set_active_player(next);
        }
        if self.watching.players.is_empty() {
            self.model.watch.state = None;
            self.show_after_session(ctx);
            // Sem transmissões, a chamada continua na tela se você está na voz; senão volta para a página.
            if self.model.page == Some(Page::Call) && !self.rooms.in_voice() {
                self.model.page = None;
            }
        }
        ctx.request_repaint();
    }

    /// Fecha a sua própria transmissão, se ela estava aberta aqui.
    pub(super) fn close_self_player(&mut self, ctx: &Context) {
        let own: Vec<u64> = self.watching.players.iter().filter(|w| w.player.is_self).map(|w| w.id).collect();
        for id in own {
            self.close_player(ctx, id);
        }
    }

    fn close_all_players(&mut self, ctx: &Context) {
        for id in self.watching.players.iter().map(|w| w.id).collect::<Vec<_>>() {
            self.close_player(ctx, id);
        }
    }

    /// Ao fechar o programa: larga as perguntas e espera pouco as conexões se despedirem.
    pub(super) fn stop_watching(&mut self) {
        self.asks.retain(|_: &Ask| false);
        self.discard_jobs();
        let (sender, receiver) = channel::<()>();
        for watched in self.watching.players.drain(..) {
            let (session, sender) = (watched.player.session.clone(), sender.clone());
            let _ = std::thread::Builder::new().name("ScreenFlow sair da transmissão".into()).spawn(move || {
                session.stop();
                drop(sender);
            });
        }
        drop(sender);
        // Quando a última thread terminar, o canal fecha.
        let _ = receiver.recv_timeout(GOODBYE);
    }

    /// A caixa de som das transmissões mudou nas configurações.
    pub(super) fn stream_speaker_changed(&self) {
        let speaker = self.store.current.resolve_stream_speaker();
        for watched in &self.watching.players {
            watched.player.session.set_speaker(speaker);
        }
    }

    // ───────────────────────── Tela cheia e janela separada ─────────────────────────

    /// O player que cobre a janela inteira. Devolve se há um.
    pub(super) fn show_fullscreen(&mut self, ui: &mut egui::Ui, ctx: &Context) -> bool {
        let Some(id) = self.watching.fullscreen else { return false };
        let Watching { players, theme, gradients, .. } = &mut self.watching;
        let Some(watched) = players.iter_mut().find(|w| w.id == id) else {
            self.watching.fullscreen = None;
            return false;
        };
        let place = Place { embedded: false, fullscreen: true, keys: self.asks.is_empty(), ..Default::default() };
        for action in watched.player.show(ui, theme, gradients, ctx.content_rect(), place) {
            self.player_action(ctx, id, action);
        }
        true
    }

    /// Os players das janelas separadas.
    pub(super) fn show_player_windows(&mut self, ctx: &Context) {
        if !self.watching.players.iter().any(|w| w.window) {
            return;
        }
        let mut asked = Vec::new();
        let accent = solid(&self.shell.theme, "Accent");
        let icon = self.watching.icon.get_or_insert_with(|| Arc::new(egui::IconData { rgba: app_icon::render(32, accent, Badge::None), width: 32, height: 32 })).clone();
        let Watching { players, theme, gradients, .. } = &mut self.watching;
        for watched in players.iter_mut().filter(|w| w.window) {
            let silent = if watched.player.silent && !watched.player.is_self { " (sem som)" } else { "" };
            let title = format!("{}{silent} · ScreenFlow", watched.player.label);
            let mut builder = ViewportBuilder::default().with_title(crate::i18n::tr(&title).into_owned()).with_inner_size(vec2(1280.0, 760.0)).with_min_inner_size(vec2(640.0, 400.0));
            builder = builder.with_icon(icon.clone());
            let (id, fullscreen) = (watched.id, watched.window_fullscreen);
            ctx.show_viewport_immediate(viewport(id), builder, |ui, _| {
                let ctx = ui.ctx().clone();
                let place = Place { embedded: false, fullscreen, keys: true, ..Default::default() };
                let actions = watched.player.show(ui, theme, gradients, ctx.content_rect(), place);
                asked.extend(actions.into_iter().map(|action| (id, action)));
                if ctx.input(|i| i.viewport().close_requested()) {
                    asked.push((id, PlayerAction::Close));
                }
            });
        }
        for (id, action) in asked {
            self.player_action(ctx, id, action);
        }
    }

    // ───────────────────────── A tela "Assistir" ─────────────────────────

    /// Preenche a tela com o que mudou.
    pub(super) fn fill_watch(&mut self, ctx: &Context) {
        let now = Instant::now();
        if self.watching.next_sessions.is_none_or(|at| now >= at) {
            self.watching.next_sessions = Some(now + SESSIONS_EVERY);
            self.watching.found = self.rooms.hosts();
            self.watching.found.sort_by_key(|a| a.host_name.to_lowercase());
            let found = std::mem::take(&mut self.watching.found);
            self.model.watch.sessions = found.iter().map(|announcement| self.session_card(announcement)).collect();
            self.watching.found = found;
        }
        ctx.request_repaint_after(SESSIONS_EVERY);
        let view = &mut self.model.watch;
        view.searching = self.rooms.active().is_available();
        view.connecting = self.watching.connecting;
        view.recent = self.store.current.recent_hosts.iter().flatten().cloned().collect();
        self.model.watch.now = self.active_player().map(|w| now_card(w, self.watching.players.len()));
    }

    fn request_for(&self, found: &DiscoveryAnnouncement) -> WatchRequest {
        let mode = StreamMode::from_i64(i64::from(found.mode));
        let direct = WatchRequest { host: found.address.clone(), port: found.control_port, mode, ..Default::default() };
        match found.stream.as_ref().filter(|stream| !stream.is_empty()) {
            // Pelo servidor: o endereço já é o dele, e a senha é a do servidor em uso.
            Some(stream) => WatchRequest {
                stream_id: Some(stream.clone()),
                server_password: self.server_access().and_then(|(_, _, password)| password),
                name: Some(found.host_name.clone()),
                ..direct
            },
            None => WatchRequest { name: Some(found.host_name.clone()).filter(|name| !name.is_empty()), ..direct },
        }
    }

    fn session_card(&self, found: &DiscoveryAnnouncement) -> SessionCard {
        let request = self.request_for(found);
        let open = self.watching.players.iter().any(|w| w.request.key() == request.key());
        let party = found.mode == 2;
        SessionCard {
            key: found.key(),
            name: found.host_name.clone(),
            place: found.via.as_ref().filter(|_| request.via_server()).map_or_else(|| found.address.clone(), |via| format!("pelo servidor {via}")),
            mode: found.mode,
            mode_text: match (found.mode, found.camera_overlay) {
                (1, _) => "Câmera",
                (2, _) => "Festa de música",
                (_, true) => "Tela + câmera",
                _ => "Tela",
            }
            .into(),
            network: network_label(&found.address),
            lock: match (found.pin_required, request.via_server()) {
                (true, true) => "Senha",
                (true, false) => "PIN",
                _ => "",
            },
            viewers: match found.viewers {
                n if n <= 0 => "ninguém ainda".into(),
                1 => "1 assistindo".into(),
                n => format!("{n} assistindo"),
            },
            action: if open {
                "Abrir o player"
            } else if party {
                "Entrar na festa"
            } else {
                "Assistir"
            },
        }
    }

    pub(super) fn watch_action(&mut self, ctx: &Context, action: WatchAction) {
        match action {
            WatchAction::Connect(address) => {
                self.model.watch.address = address.trim().to_owned();
                self.connect_text(ctx, &address);
            }
            WatchAction::Join(key) => {
                let Some(request) = self.watching.found.iter().find(|a| a.key() == key).map(|a| self.request_for(a)) else { return };
                self.connect(ctx, request, false);
            }
            WatchAction::Cancel | WatchAction::Leave => {
                match self.active_player().map(|w| w.id) {
                    Some(id) => self.close_player(ctx, id),
                    None => self.model.watch.state = None,
                }
            }
            WatchAction::OpenPlayer => {
                let Some((id, window)) = self.active_player().map(|w| (w.id, w.window)) else { return };
                if window { ctx.send_viewport_cmd_to(viewport(id), ViewportCommand::Focus) } else { self.open_call(ctx) }
            }
            WatchAction::Arrange => {
                self.model.call.focus = None;
                self.open_call(ctx);
            }
            WatchAction::LeaveAll => self.close_all_players(ctx),
        }
    }
}

/// A rede do endereço, para o selo do cartão.
fn network_label(address: &str) -> String {
    let Ok(address) = address.parse() else { return String::new() };
    match classify(None, None, address) {
        NetworkKind::Other => String::new(),
        kind => label(kind).into(),
    }
}

fn viewport(id: u64) -> ViewportId {
    ViewportId::from_hash_of(("player", id))
}

/// O cartão "Ao vivo" da tela.
fn now_card(watched: &Watched, count: usize) -> Now {
    let (player, host) = (&watched.player, watched.session_name());
    let party = player.is_party();
    let label = watched.request.label();
    let stats = player.stats.as_ref().filter(|_| player.connected());
    let detail = match player.state {
        ConnectionState::Connected if party => format!("Festa de música · {host}"),
        ConnectionState::Connected => {
            let what = if player.mode == StreamMode::Camera { "Câmera" } else { "Tela" };
            match stats.filter(|s| s.width > 0) {
                Some(stats) => format!("{what} · {} × {} · {} · {host}", stats.width, stats.height, stats.codec),
                None => format!("{what} · {host}"),
            }
        }
        ConnectionState::WaitingApproval => "Esperando o anfitrião aprovar a entrada…".into(),
        ConnectionState::Reconnecting => "A conexão caiu, reconectando…".into(),
        ConnectionState::Error | ConnectionState::Closed => "Não foi possível conectar. Veja o aviso no player.".into(),
        _ => format!("Conectando em {host}…"),
    };
    let value = |text: Option<String>| text.unwrap_or_else(|| "—".into());
    let ping = ("Ping", value(stats.map(|s| format!("{} ms", thousands(s.round_trip_ms.round() as i64)))));
    let numbers = if party {
        [("Buffer", value(stats.map(|s| format!("{:.0} ms", s.audio_buffer_ms)))), ("Áudio", value(stats.map(|s| format!("{:.0} kbps", s.audio_kbps / 2.0)))), ping]
    } else {
        [("FPS", value(stats.map(|s| format!("{:.0}", s.fps)))), ("Mbps", value(stats.map(|s| format!("{:.1}", s.bitrate_mbps).replace('.', ",")))), ping]
    };
    Now {
        party,
        title: if count > 1 { format!("{label} (+{} em grade)", count - 1) } else { label.to_owned() },
        detail,
        stats: numbers,
        connected: player.connected(),
        several: count > 1,
    }
}

impl Watched {
    /// O nome que quem transmite mostra ou, sem ele, o endereço.
    fn session_name(&self) -> String {
        let name = self.player.session.host_name();
        if name.is_empty() { self.request.host.clone() } else { name }
    }
}

/// O PIN da transmissão ou a senha do servidor.
fn pin_dialog(host: &str, wrong: bool, server: bool) -> Dialog {
    let (title, message, problem) = if server {
        (
            format!("O servidor {host} pede senha"),
            "O servidor ScreenFlow tem senha. Ela fica salva em Configurações › Servidor para as próximas vezes.",
            "Senha incorreta. Confira com quem cuida do servidor e tente de novo.",
        )
    } else {
        (
            format!("{host} pede um PIN"),
            "Quem está transmitindo protegeu a sessão com um PIN. Peça para essa pessoa e digite aqui.",
            "PIN incorreto. Confira com quem está transmitindo e tente de novo.",
        )
    };
    Dialog {
        tile: if wrong { Tile::Pink } else { Tile::Amber },
        glyph: "\u{E72E}",
        title,
        message: message.into(),
        field: Some(Field { password: true, max: 32, problem: wrong.then(|| problem.into()), ..Default::default() }),
        confirm: "Entrar".into(),
        cancel: "Cancelar".into(),
        danger: false,
    }
}

/// A chave de quem transmite mudou, ou a versão dele não prova quem é. O que não tem pergunta é recusado.
fn identity_dialog(check: &HostIdentityCheck) -> Option<Dialog> {
    let (host, address) = (&check.host_name, &check.address);
    let (title, body, confirm) = match check.decision {
        HostTrustDecision::Changed => {
            let (new, old) = (check.fingerprint.as_deref().unwrap_or("?"), check.previous_fingerprint.as_deref().unwrap_or("?"));
            let body = format!(
                "Da outra vez, {address} mostrou a chave {old}; agora mostra {new}. Isso acontece quando a pessoa reinstalou o Windows ou trocou de PC, mas também quando alguém está no meio do caminho se passando por ela. A conexão parou antes do PIN. Só aceite se a pessoa confirmar, por outro meio, que a chave nova dela é {new} (no Perfil dela)."
            );
            (format!("A chave de {host} mudou"), body, "Aceitar a chave nova")
        }
        HostTrustDecision::Legacy => {
            let risk = if check.pin_required {
                "Se alguém estiver no meio do caminho, o PIN que você digitar pode vazar e a tela pode não ser a dessa pessoa. "
            } else {
                "Se alguém estiver no meio do caminho, a tela pode não ser a dessa pessoa. "
            };
            let body = format!(
                "{address} usa uma versão antiga do ScreenFlow, que não prova a identidade de quem transmite. {risk}O melhor é pedir para atualizar. Quer conectar mesmo assim?"
            );
            (format!("{host} não prova quem é"), body, "Conectar mesmo assim")
        }
        _ => return None,
    };
    Some(Dialog::confirm(title, body, confirm, true))
}
