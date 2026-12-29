//! O player (`PlayerView.xaml`): a imagem, a festa de música, a câmera num quadrinho, o cartão do estado da conexão, as
//! estatísticas e a barra de controles. O mesmo desenho serve para o quadro da chamada, a janela separada e a tela cheia.
//! O vídeo é uma textura da própria janela, então os controles são desenhados por cima dele sem janelas sobrepostas.

mod bar;
mod feed;
mod party;
mod popups;
mod stats;

pub use feed::Feed;
pub use stats::{decimal, scope as scope_text, thousands};

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::platform::Spot;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::{Gradients, color};
use crate::ui::spectrum::Spectrum;
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Color32, Context, CursorIcon, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, UiBuilder, pos2, vec2};
use screenflow_control::area::ScreenRect;
use screenflow_control::gate::RemoteControlScope;
use screenflow_media::layout;
use crate::desk::{MediaButton, NowPlaying};
use screenflow_protocol::control::{AudioApps, ControlGrant, MediaCommand, MediaState, RemoteState, StreamConfig, StreamMode};
use screenflow_protocol::seek::{self, SeekPhase, SeekRange, SeekTracker};
use screenflow_session::viewer::{ConnectionState, VideoStall, ViewerEvent, ViewerSession, ViewerStatistics};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// A barra some depois deste tempo sem mexer o mouse.
const HIDE_AFTER: f64 = 2.5;
/// Controlando o PC do host: quanto o menu fica depois de chamado sem o mouse perto dele, e o aviso de como chamar.
const MENU_STAYS: f64 = 6.0;
/// Sem quadros da câmera por este tempo, o quadrinho some.
const CAMERA_STALE: Duration = Duration::from_secs(3);
/// Entre uma música e outra o app some por um instante: o que mostra a música espera antes de sair.
const MEDIA_HOLD: Duration = Duration::from_secs(4);
/// O mínimo entre um pedido de controle remoto e outro (o mesmo do host).
const ASK_EVERY: Duration = Duration::from_millis(screenflow_control::requests::RENOTIFY_INTERVAL_MS as u64);

/// Onde o player está sendo desenhado.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    /// Num quadro da chamada.
    pub embedded: bool,
    pub fullscreen: bool,
    /// As teclas do player valem agora.
    pub keys: bool,
    /// A câmera que vem junto da tela é desenhada à parte (modo teatro).
    pub detached_camera: bool,
    /// Uma área com botões de fora por cima do player: o mouse ali não vai para o PC controlado.
    pub reserved: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerAction {
    Close,
    Fullscreen,
    PopOut,
    /// Clicaram na imagem.
    Clicked,
    /// Mexeram no som de um player que está em silêncio: ele passa a ser o que toca.
    TakeSound,
    Volume(f64),
    Stats(bool),
    Camera(CameraPlace),
    /// O botão do controle remoto: começa, larga ou pede.
    Control,
}

/// Onde fica o quadrinho da câmera (frações da imagem; negativo: no canto).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPlace {
    pub corner: i32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
}

#[derive(Clone, Copy)]
struct PipDrag {
    resize: bool,
    from: Pos2,
    x: f64,
    y: f64,
    width: f64,
}

#[derive(Default)]
enum Popup {
    #[default]
    None,
    Quality(popups::Quality),
    Apps(popups::Apps),
}

/// O que se sabe do pedido de controle remoto.
#[derive(Default)]
struct Control {
    asked: bool,
    asked_at: Option<Instant>,
    note: Option<String>,
    cut: bool,
    last: RemoteControlScope,
    /// Um aviso curto no lugar do estado ("Espere 3 s…").
    hint: Option<(String, Instant)>,
}

pub struct Player {
    pub key: String,
    pub label: String,
    pub person: Option<Uuid>,
    pub is_self: bool,
    pub session: Arc<ViewerSession>,
    feed: Arc<Feed>,
    pub state: ConnectionState,
    pub message: String,
    config: Option<StreamConfig>,
    pub mode: StreamMode,
    pub stats: Option<ViewerStatistics>,
    screen: Option<TextureHandle>,
    camera: Option<TextureHandle>,
    camera_at: Option<Instant>,
    /// Os quadros desenhados neste segundo, desde quando, e a conta do segundo anterior.
    drawn: (u32, Instant, f64),
    pub volume: f64,
    before_mute: f64,
    /// Outra transmissão é a que toca agora.
    pub silent: bool,
    pub stats_shown: bool,
    /// Os controles foram escondidos pela pessoa.
    minimized: bool,
    camera_hidden: bool,
    place: CameraPlace,
    pip_drag: Option<PipDrag>,
    last_move: f64,
    popup: Popup,
    popup_pass: u64,
    remote_on: bool,
    remote: RemoteState,
    media: MediaState,
    apps: AudioApps,
    media_seen: Option<Instant>,
    bar_media: bool,
    seek: SeekTracker,
    seeking: Option<f64>,
    changing_quality: bool,
    cover: Option<(String, Option<TextureHandle>)>,
    spectrum: Spectrum,
    control: Control,
    /// Mouse e teclado deste PC estão indo para o host.
    pub controlling: bool,
    /// Desligados no menu enquanto controla (o host continua deixando: é só não mandar daqui).
    pub pc_mouse_off: bool,
    pub pc_keys_off: bool,
    /// (2.0.3) Controlando no modo de jogo: o ponteiro fica parado e escondido.
    pub game_mode: bool,
    /// Controlando, o menu flutuante só aparece quando pedido (o botãozinho vermelho ou o atalho).
    control_menu: bool,
    /// Quando o menu pedido foi visto pela última vez com o mouse perto (nada: acabou de ser pedido).
    menu_seen: Option<f64>,
    stall: Option<VideoStall>,
    /// Só o controle de jogo está indo.
    pub gamepad_on: bool,
    /// O que é do player (a barra, a câmera, as caixas abertas), onde o clique não vai para o PC do host.
    pub own_areas: Vec<Rect>,
    /// Onde a imagem ficou no último quadro.
    pub view: Rect,
    /// Onde o player está na tela do PC, em pixels (só quando ele foi desenhado nesta volta).
    pub spot: Option<Spot>,
}

/// O que um player novo precisa saber.
pub struct Opening {
    pub key: String,
    pub label: String,
    pub person: Option<Uuid>,
    pub is_self: bool,
    pub session: Arc<ViewerSession>,
    pub feed: Arc<Feed>,
    /// O tipo da transmissão, se já se sabe (muda sozinho quando ela chega).
    pub mode: StreamMode,
    pub volume: f64,
    pub stats: bool,
    pub camera: CameraPlace,
}

fn now_ms() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

impl Player {
    pub fn new(open: Opening) -> Self {
        Player {
            message: format!("Conectando em {}…", open.label),
            key: open.key,
            label: open.label,
            person: open.person,
            is_self: open.is_self,
            session: open.session,
            feed: open.feed,
            state: ConnectionState::Connecting,
            config: None,
            mode: open.mode,
            stats: None,
            screen: None,
            camera: None,
            camera_at: None,
            drawn: (0, Instant::now(), 0.0),
            volume: open.volume,
            before_mute: 0.8,
            silent: false,
            stats_shown: open.stats,
            minimized: false,
            camera_hidden: false,
            place: open.camera,
            pip_drag: None,
            last_move: 0.0,
            popup: Popup::None,
            popup_pass: 0,
            remote_on: false,
            remote: RemoteState::default(),
            media: MediaState::default(),
            apps: AudioApps::default(),
            media_seen: None,
            bar_media: false,
            seek: SeekTracker::default(),
            seeking: None,
            changing_quality: false,
            cover: None,
            spectrum: Spectrum::default(),
            control: Control::default(),
            controlling: false,
            pc_mouse_off: false,
            pc_keys_off: false,
            game_mode: false,
            control_menu: false,
            menu_seen: None,
            stall: None,
            gamepad_on: false,
            own_areas: Vec::new(),
            view: Rect::NOTHING,
            spot: None,
        }
    }

    pub fn connected(&self) -> bool {
        self.state == ConnectionState::Connected
    }

    pub fn is_party(&self) -> bool {
        self.mode == StreamMode::AudioOnly
    }

    /// O tamanho da imagem do host, para o controle remoto saber onde está o mouse.
    pub fn video_size(&self) -> (i32, i32) {
        self.config.as_ref().map_or((0, 0), |c| (c.width, c.height))
    }

    /// Quantos quadros por segundo desenhar no máximo (0: todos).
    pub fn limit(&self, fps: u32) {
        self.feed.set_limit(fps);
    }

    /// Este player é (ou deixa de ser) o que toca.
    pub fn set_silent(&mut self, silent: bool) {
        self.silent = silent;
        self.session.set_receive_audio(!silent && !self.is_self);
        self.session.set_volume(if silent { 0.0 } else { self.volume as f32 });
    }

    /// Traz o que chegou da sessão. Chame uma vez por quadro, antes de desenhar.
    pub fn update(&mut self, ctx: &Context) {
        for event in self.feed.take_events() {
            self.event(event);
        }
        let upload = |texture: &mut Option<TextureHandle>, name: &str, image: Arc<egui::ColorImage>| match texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => *texture = Some(ctx.load_texture(name, image, TextureOptions::LINEAR)),
        };
        if let Some(image) = self.feed.screen.take() {
            upload(&mut self.screen, "video", image);
            self.drawn.0 += 1;
        }
        if let Some(image) = self.feed.camera.take() {
            upload(&mut self.camera, "camera", image);
            self.camera_at = Some(Instant::now());
        }
        let elapsed = self.drawn.1.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            self.drawn = (0, Instant::now(), f64::from(self.drawn.0) / elapsed);
        }
        self.seek.tick(now_ms());
        if self.control.hint.as_ref().is_some_and(|(_, at)| at.elapsed() > ASK_EVERY) {
            self.control.hint = None;
        }
        if self.is_party() && self.connected() {
            let meter = self.session.meter();
            self.spectrum.step(meter.as_deref());
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.media.playing || self.seek.phase != SeekPhase::Idle || self.control.hint.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn event(&mut self, event: ViewerEvent) {
        match event {
            ViewerEvent::State(state, message) => {
                self.state = state;
                self.message = message;
                if state != ConnectionState::Connected {
                    self.control.asked = false;
                    self.popup = Popup::None;
                }
            }
            ViewerEvent::Config(config) => {
                self.mode = if config.video_enabled { config.mode } else { StreamMode::AudioOnly };
                self.changing_quality = false;
                self.config = Some(config);
            }
            ViewerEvent::Statistics(stats) => self.stats = Some(stats),
            ViewerEvent::VideoStall(stall) => self.stall = stall,
            ViewerEvent::RemoteChanged => self.remote_changed(),
            ViewerEvent::MediaResult(result) => {
                self.seek.resolve(&result, now_ms());
            }
            ViewerEvent::ControlChanged(_, note) => self.control_changed(note),
            ViewerEvent::RenderPath(_) | ViewerEvent::Frame(_) | ViewerEvent::CameraFrame(_) => {}
        }
    }

    fn remote_changed(&mut self) {
        self.remote_on = self.session.remote_available();
        let remote = self.session.remote_state();
        if remote != self.remote {
            self.changing_quality = false;
        }
        self.remote = remote;
        let media = self.session.media();
        // Outro app ou outra sessão no host: a busca em andamento era para o vídeo antigo.
        if media.session_key != self.media.session_key {
            self.seek.fail(seek::OUTCOME_STALE, now_ms());
        }
        self.media = media;
        self.apps = self.session.audio_apps();
        // Hosts sem resposta (1.3.0 ou mais antigo): a posição que chega confirma a busca.
        if !self.session.host_confirms_seek() {
            self.seek.observe(self.session.media_position(), now_ms());
        }
    }

    // ───────────────────────── Controle remoto do PC ─────────────────────────

    /// Mouse e teclado liberados pelo host.
    pub fn pc_scope(&self) -> RemoteControlScope {
        self.session.control_scope() & RemoteControlScope::POINTER_OR_KEYS
    }

    /// Dá para pedir, usar ou largar o controle remoto nesta transmissão.
    pub fn can_control(&self) -> bool {
        self.connected() && self.mode == StreamMode::Screen && (self.session.control_available() || self.session.control_needs_update())
    }

    fn control_changed(&mut self, note: Option<String>) {
        let scope = self.pc_scope();
        // Quem transmite cortou: fica escrito, para não parecer que travou.
        self.control.cut = scope.is_none() && !self.control.last.is_none();
        self.control.last = scope;
        if !scope.is_none() || matches!(note.as_deref(), Some(ControlGrant::NOTE_NOT_ALLOWED | ControlGrant::NOTE_DENIED | ControlGrant::NOTE_KEY_CHANGED)) {
            self.control.asked = false;
        }
        // Só a resposta mais nova vale (um "não pode" antigo some quando o host libera).
        if note.is_some() || scope.is_none() {
            self.control.note = note;
        }
    }

    /// Pede o controle ao host. Pedir de novo tem intervalo, para não encher a tela dele de avisos.
    /// O host já vê se há um controle de jogo ligado (aí ele vem marcado na janela dele).
    pub fn ask_control(&mut self, gamepad: bool) {
        if !self.session.control_available() {
            self.control.hint = Some(("Para controlar pelo servidor, ele e o PC de quem transmite precisam ser da versão 2.0.3".into(), Instant::now()));
            return;
        }
        if let Some(since) = self.control.asked_at.map(|at| at.elapsed()).filter(|since| *since < ASK_EVERY) {
            let left = (ASK_EVERY - since).as_secs_f64().ceil();
            self.control.hint = Some((format!("Espere {left:.0} s para pedir de novo"), Instant::now()));
            return;
        }
        self.control.asked_at = Some(Instant::now());
        self.control.note = None;
        self.control.cut = false;
        let scope = if gamepad { RemoteControlScope::ALL } else { RemoteControlScope::POINTER_OR_KEYS };
        self.control.asked = self.session.request_control(scope);
        if !self.control.asked {
            self.control.hint = Some(("Não deu para mandar o pedido. Tente de novo.".into(), Instant::now()));
        }
    }

    /// Mostra ou esconde o menu flutuante enquanto controla o PC do host.
    pub fn toggle_control_menu(&mut self) {
        self.control_menu = !self.control_menu && self.controlling;
        self.menu_seen = None;
    }

    /// O texto ao lado do botão do controle remoto e a dica dele.
    fn control_text(&self) -> (Option<String>, &'static str) {
        let scope = self.pc_scope();
        let note = self.control.note.as_deref();
        let keys = screenflow_control::shortcut::current();
        let text = if let Some((hint, _)) = &self.control.hint {
            Some(hint.clone())
        } else if self.controlling {
            let game = match (self.game_mode, scope.has(RemoteControlScope::MOUSE) && self.session.relative_mouse_available()) {
                (true, _) => format!(" · Modo de jogo ({} sai)", keys.game.text()),
                (false, true) => format!(" · {}: modo de jogo", keys.game.text()),
                (false, false) => String::new(),
            };
            Some(format!("Controlando ({}){game} · {} para sair · {} esconde", stats::scope(scope), keys.exit.text(), keys.menu.text()))
        } else if !scope.is_none() {
            Some(format!("Liberado: {}. Clique no botão para controlar", stats::scope(scope)))
        } else if note == Some(ControlGrant::NOTE_NOT_ALLOWED) {
            Some("Seu cargo neste servidor não deixa pedir controle remoto".into())
        } else if note == Some(ControlGrant::NOTE_DENIED) {
            Some("Quem transmite recusou o pedido. Dá para pedir de novo em alguns segundos".into())
        } else if note == Some(ControlGrant::NOTE_KEY_CHANGED) {
            Some("A chave de quem transmite mudou: nada foi enviado. Confira com a pessoa e aceite a chave nova no perfil dela, no servidor".into())
        } else if self.control.asked {
            Some(match self.session.control_code() {
                Some(code) => format!("Pedido enviado: quem transmite decide. Seu código: {code}"),
                None => "Pedido enviado: quem transmite decide".into(),
            })
        } else if self.control.cut {
            Some("Quem transmite cortou o controle".into())
        } else if self.gamepad_on {
            Some("Controle de jogo ligado (mouse e teclado: peça ao host)".into())
        } else {
            None
        };
        let tip = if self.controlling {
            "Parar de controlar"
        } else if !scope.is_none() {
            "Controlar o PC de quem transmite"
        } else if self.control.asked {
            "Pedir de novo para controlar o PC de quem transmite"
        } else {
            "Pedir para controlar o PC de quem transmite (só ele pode liberar)"
        };
        (text, tip)
    }

    // ───────────────────────── A música ou o vídeo do host ─────────────────────────

    fn seek_range(&self) -> SeekRange {
        if self.remote_on && self.remote.can_control_media { seek::range(&self.media) } else { SeekRange::EMPTY }
    }

    fn position(&self) -> f64 {
        if self.seek.phase == SeekPhase::Pending { self.seek.target } else { self.session.media_position() }
    }

    fn seek_to(&mut self, seconds: f64) {
        let range = self.seek_range();
        if range.is_empty() {
            return;
        }
        let target = range.clamp(seconds);
        let Some(request) = self.seek.begin(target, now_ms()) else { return };
        if !self.session.send_media_command(MediaCommand::SEEK, target, request, 0.0) {
            self.seek.fail(seek::OUTCOME_UNAVAILABLE, now_ms());
        }
    }

    /// Avança ou volta alguns segundos. Com um host 1.4.0 ou mais novo, conta a partir da posição de lá.
    fn skip(&mut self, delta: f64) {
        let range = self.seek_range();
        if range.is_empty() || self.seek.phase == SeekPhase::Pending {
            return;
        }
        let target = self.session.media_position() + delta;
        if !self.session.host_confirms_seek() {
            return self.seek_to(target);
        }
        let Some(request) = self.seek.begin(range.clamp(target), now_ms()) else { return };
        if !self.session.send_media_command(MediaCommand::SKIP_BY, 0.0, request, delta) {
            self.seek.fail(seek::OUTCOME_UNAVAILABLE, now_ms());
        }
    }

    fn media_command(&mut self, command: &str) {
        if self.session.send_media_command(command, 0.0, 0, 0.0) && command == MediaCommand::PLAY_PAUSE {
            // O ícone troca na hora; o estado de verdade chega do host logo depois.
            self.media.playing = !self.media.playing;
        }
    }

    /// A música está à vista: tocando agora, ou esperando uns segundos a próxima.
    fn media_shown(&mut self) -> (bool, bool) {
        let playing = self.remote_on && self.media.available();
        if playing {
            self.media_seen = Some(Instant::now());
        }
        let hold = !playing && self.remote_on && self.media_seen.is_some_and(|at| at.elapsed() < MEDIA_HOLD);
        (playing, hold)
    }

    // ───────────────────────── Som ─────────────────────────

    fn change_volume(&mut self, volume: f64, actions: &mut Vec<PlayerAction>) {
        self.volume = volume.clamp(0.0, 1.0);
        if self.silent {
            actions.push(PlayerAction::TakeSound);
        } else {
            self.session.set_volume(self.volume as f32);
        }
        actions.push(PlayerAction::Volume(self.volume));
    }

    fn toggle_mute(&mut self, actions: &mut Vec<PlayerAction>) {
        if self.silent {
            actions.push(PlayerAction::TakeSound);
        } else if self.volume > 0.001 {
            self.before_mute = self.volume;
            self.change_volume(0.0, actions);
        } else {
            self.change_volume(self.before_mute, actions);
        }
    }

    // ───────────────────────── Controles de mídia do sistema ─────────────────────────

    fn controls_host_media(&self) -> bool {
        self.remote_on && self.remote.can_control_media && self.media.available()
    }

    /// O que o Windows mostra: a música de quem transmite (com a capa) ou a própria transmissão.
    pub fn now_playing(&self, label: &str) -> NowPlaying {
        let name = self.session.host_name();
        let host = if name.is_empty() { label.to_owned() } else { name };
        let connecting = !self.connected();
        let here = !self.silent && self.volume > 0.001;
        if !(self.remote_on && self.media.available()) {
            let title = if self.is_party() { format!("Festa de música de {host}") } else { format!("Transmissão de {host}") };
            let artist = "ScreenFlow · ao vivo".into();
            return NowPlaying { title, artist, album: host, connecting, playing: here, can_play_pause: true, ..Default::default() };
        }
        let (media, remote) = (&self.media, self.controls_host_media());
        let or_app = |text: &String| if text.is_empty() { media.app_name.clone() } else { text.clone() };
        NowPlaying {
            title: or_app(&media.title),
            artist: or_app(&media.artist),
            album: format!("{host} · ScreenFlow"),
            cover: media.cover.clone(),
            connecting,
            playing: if remote { media.playing } else { here },
            can_play_pause: !remote || media.can_play_pause,
            can_previous: remote && media.can_previous,
            can_next: remote && media.can_next,
            can_seek: remote && !self.seek_range().is_empty(),
            position: self.session.media_position().round(),
            duration: media.duration_seconds.round(),
        }
    }

    /// Os botões mexem na música de quem transmite quando a pessoa deixa; senão, tocar e pausar ligam e desligam o som aqui.
    pub fn media_button(&mut self, button: MediaButton) -> Vec<PlayerAction> {
        let mut actions = Vec::new();
        if self.controls_host_media() {
            match button {
                MediaButton::Play if !self.media.playing => self.media_command(MediaCommand::PLAY_PAUSE),
                MediaButton::Pause if self.media.playing => self.media_command(MediaCommand::PLAY_PAUSE),
                MediaButton::Next if self.media.can_next => self.media_command(MediaCommand::NEXT),
                MediaButton::Previous if self.media.can_previous => self.media_command(MediaCommand::PREVIOUS),
                MediaButton::Seek(seconds) => self.seek_to(seconds),
                _ => {}
            }
            return actions;
        }
        let muted = self.silent || self.volume <= 0.001;
        if (button == MediaButton::Play && muted) || (button == MediaButton::Pause && !muted) {
            self.toggle_mute(&mut actions);
        }
        actions
    }

    // ───────────────────────── Desenho ─────────────────────────

    /// Desenha o player na caixa. O tema é o escuro, com os degradês dele.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, place: Place) -> Vec<PlayerAction> {
        let mut actions = Vec::new();
        self.view = rect;
        self.own_areas.clear();
        self.own_areas.extend(place.reserved);
        ui.scope_builder(UiBuilder::new().id_salt(("player", &self.key)).max_rect(rect), |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            let back = ui.interact(rect, ui.scope_id().with("imagem"), Sense::click());
            if back.double_clicked() {
                actions.push(PlayerAction::Fullscreen);
            } else if back.clicked() {
                actions.push(PlayerAction::Clicked);
            }
            ui.painter().rect_filled(rect, if place.embedded { 10.0 } else { 0.0 }, solid(theme, "VideoBackground"));
            if self.is_party() {
                self.party(ui, theme, gradients, rect, place);
            } else {
                self.picture(ui, rect);
            }
            if self.connected() {
                if !self.is_party() && !place.detached_camera {
                    self.camera_picture(ui, theme, rect, &mut actions);
                }
                self.labels(ui, theme, rect, place);
                // Conectado mas sem imagem: dizer o que está acontecendo, em vez de uma tela preta.
                if !self.is_party() && (self.screen.is_none() || self.stall.is_some()) {
                    self.state_card(ui, theme, gradients, rect, &mut actions);
                }
            } else {
                self.state_card(ui, theme, gradients, rect, &mut actions);
            }
            self.control_bar(ui, theme, gradients, rect, place, &mut actions);
            if place.keys && ui.memory(|m| m.focused().is_none()) {
                self.keys(ui, place, &mut actions);
            }
        });
        self.spot = self.find_spot(ui.ctx(), place);
        actions
    }

    /// Onde o player ficou na tela do PC, para o controle remoto.
    fn find_spot(&self, ctx: &Context, place: Place) -> Option<Spot> {
        let (window, focused) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().focused));
        let window = window.filter(|_| focused != Some(false))?;
        let scale = ctx.pixels_per_point();
        let pixels = |rect: &Rect| {
            let rect = rect.translate(window.min.to_vec2());
            let (min, size) = (rect.min.to_vec2() * scale, rect.size() * scale);
            ScreenRect::new(min.x.round() as i32, min.y.round() as i32, size.x.round() as i32, size.y.round() as i32)
        };
        let keys_to_host = place.keys && !self.pc_keys_off && ctx.memory(|m| m.focused().is_none());
        Some(Spot {
            view: pixels(&self.view),
            video: self.video_size(),
            pass_through: self.own_areas.iter().map(pixels).collect(),
            keys_to_host,
            mouse_to_host: !self.pc_mouse_off,
        })
    }

    fn picture(&self, ui: &Ui, rect: Rect) {
        let Some(texture) = &self.screen else { return };
        let size = texture.resolution_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let target = Rect::from_center_size(rect.center(), size * scale);
        ui.painter().image(texture.id(), target, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }

    fn keys(&mut self, ui: &Ui, place: Place, actions: &mut Vec<PlayerAction>) {
        // Controlando o PC do host, as teclas são de lá.
        if self.controlling && !self.pc_keys_off && self.pc_scope().has(RemoteControlScope::KEYBOARD) {
            return;
        }
        let pressed = |keys: &[Key]| ui.input(|i| !i.modifiers.ctrl && !i.modifiers.alt && keys.iter().any(|key| i.key_pressed(*key)));
        if pressed(&[Key::F, Key::F11]) || (place.fullscreen && pressed(&[Key::Escape])) {
            actions.push(PlayerAction::Fullscreen);
        }
        if pressed(&[Key::F3, Key::I]) {
            self.toggle_stats(actions);
        }
        if pressed(&[Key::M]) {
            self.toggle_mute(actions);
        }
        if pressed(&[Key::C]) && self.camera_expected() {
            self.camera_hidden = !self.camera_hidden;
        }
        if pressed(&[Key::ArrowLeft, Key::J]) {
            self.skip(-seek::SKIP_SECONDS);
        }
        if pressed(&[Key::ArrowRight, Key::L]) {
            self.skip(seek::SKIP_SECONDS);
        }
        if pressed(&[Key::ArrowUp]) {
            self.change_volume(self.volume + 0.05, actions);
        }
        if pressed(&[Key::ArrowDown]) {
            self.change_volume(self.volume - 0.05, actions);
        }
    }

    fn toggle_stats(&mut self, actions: &mut Vec<PlayerAction>) {
        self.stats_shown = !self.stats_shown;
        actions.push(PlayerAction::Stats(self.stats_shown));
    }

    // ───────────────────────── A câmera junto da tela ─────────────────────────

    fn camera_expected(&self) -> bool {
        self.mode == StreamMode::Screen && self.config.as_ref().is_some_and(|c| c.video_enabled && c.camera_overlay)
    }

    pub fn is_screen(&self) -> bool {
        self.config.is_some() && self.mode == StreamMode::Screen
    }

    /// A câmera que vem junto da tela num quadro só dela, cortada para preencher.
    pub fn camera_tile(&self, ui: &mut Ui, theme: &Theme, rect: Rect) {
        let Some(texture) = &self.camera else { return };
        ui.ctx().request_repaint_after(CAMERA_STALE);
        let size = texture.resolution_vec2();
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let cut = vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale));
        let uv = Rect::from_center_size(pos2(0.5, 0.5), cut);
        ui.painter().rect_filled(rect, 10.0, solid(theme, "VideoBackground"));
        ui.painter().image(texture.id(), rect.shrink(1.0), uv, Color32::WHITE);
        let text = format!("{} · câmera", self.label);
        let badge = Rect::from_min_size(pos2(rect.min.x + 8.0, rect.max.y - 30.0), vec2((rect.width() - 16.0).min(200.0), 22.0));
        widgets::text_trimmed(ui, badge.min + vec2(4.0, 3.0), &text, font(12.0, Weight::SemiBold), Color32::WHITE, badge.width() - 8.0);
    }

    pub fn camera_visible(&self) -> bool {
        self.camera_expected() && !self.camera_hidden && self.camera.is_some() && self.camera_at.is_some_and(|at| at.elapsed() < CAMERA_STALE)
    }

    fn camera_picture(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect, actions: &mut Vec<PlayerAction>) {
        if !self.camera_visible() {
            return;
        }
        let Some(texture) = self.camera.as_ref().map(|t| (t.id(), t.resolution_vec2())) else { return };
        // Sem quadros novos, o quadrinho some sozinho.
        ui.ctx().request_repaint_after(CAMERA_STALE);
        let (area_w, area_h) = (f64::from(rect.width()), f64::from(rect.height()));
        let aspect = f64::from(texture.1.y / texture.1.x).clamp(0.4, 1.4);
        let width = layout::pip_width(area_w, area_h, aspect, self.place.width);
        let height = (width * aspect).round();
        let (x, y) = layout::pip_place(area_w, area_h, width, height, self.place.x, self.place.y, self.place.corner);
        let pip = Rect::from_min_size(rect.min + vec2(x as f32, y as f32), vec2(width as f32, height as f32));
        self.own_areas.push(pip);
        let body = ui
            .interact(pip, ui.scope_id().with("quadrinho"), Sense::click_and_drag())
            .hint("Câmera de quem está transmitindo. Arraste para onde quiser, puxe o canto de baixo (ou use a rodinha do mouse) para mudar o tamanho, clique duas vezes para trocar de canto; C esconde e mostra.");
        let corner = Rect::from_min_size(pip.max - vec2(26.0, 26.0), vec2(26.0, 26.0));
        let grip = ui.interact(corner, ui.scope_id().with("canto da câmera"), Sense::drag()).hint("Puxe para mudar o tamanho");
        if grip.hovered() || grip.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
        } else if body.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Move);
        }
        let mut saved = false;
        if body.double_clicked() {
            (self.place.corner, self.place.x, self.place.y) = ((self.place.corner + 1) % 3, -1.0, -1.0);
            saved = true;
        }
        for (response, resize) in [(&grip, true), (&body, false)] {
            if response.drag_started()
                && let Some(from) = ui.input(|i| i.pointer.press_origin())
            {
                self.pip_drag = Some(PipDrag { resize, from, x, y, width });
            }
            saved |= response.drag_stopped();
        }
        if let (Some(drag), Some(pointer)) = (self.pip_drag, ui.input(|i| i.pointer.interact_pos())) {
            let moved = pointer - drag.from;
            if drag.resize {
                self.resize_camera(area_w, area_h, aspect, drag.width + f64::from(moved.x), drag.x, drag.y);
            } else {
                (self.place.x, self.place.y) = layout::pip_fractions(area_w, area_h, width, height, drag.x + f64::from(moved.x), drag.y + f64::from(moved.y));
            }
        }
        if !ui.input(|i| i.pointer.any_down()) {
            self.pip_drag = None;
        }
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        if body.hovered() && wheel.abs() > 0.5 {
            self.resize_camera(area_w, area_h, aspect, width * if wheel > 0.0 { 1.02 } else { 1.0 / 1.02 }, x, y);
            saved = true;
        }
        if saved {
            actions.push(PlayerAction::Camera(self.place));
        }

        let painter = ui.painter();
        painter.rect_filled(pip, 16.0, color(0xFF0B1224));
        // A imagem enche o quadrinho, cortando o que sobra.
        let (image, frame) = (texture.1.x / texture.1.y, pip.width() / pip.height());
        let (u, v) = if image > frame { (frame / image, 1.0) } else { (1.0, image / frame) };
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(u, v));
        painter.add(egui::epaint::RectShape::filled(pip.shrink(1.0), 15.0, Color32::WHITE).with_texture(texture.0, uv));
        painter.rect_stroke(pip, 16.0, Stroke::new(1.0, color(0x4DFFFFFF)), StrokeKind::Inside);
        let label = format!("Câmera · {}", self.label);
        let f = font(11.5, Weight::SemiBold);
        let text_w = widgets::text_width(ui, &label, f.clone()).min(200.0).min(pip.width() - 50.0);
        if text_w > 20.0 {
            let chip = Rect::from_min_size(pos2(pip.min.x + 10.0, pip.max.y - 10.0 - 22.0), vec2(text_w + 13.0 + 16.0, 22.0));
            painter.rect_filled(chip, 9.0, color(0xB30B1224));
            painter.circle_filled(pos2(chip.min.x + 11.0, chip.center().y), 3.0, solid(theme, "Pink"));
            widgets::text_trimmed(ui, pos2(chip.min.x + 21.0, chip.min.y + 4.0), &label, f, solid(theme, "Text"), text_w);
        }
        let stroke = Stroke::new(1.8, color(0xE6FFFFFF));
        let end = pip.max - vec2(5.0, 5.0);
        painter.line_segment([end - vec2(0.0, 10.0), end - vec2(10.0, 0.0)], stroke);
        painter.line_segment([end - vec2(0.0, 5.0), end - vec2(5.0, 0.0)], stroke);
    }

    /// Muda a largura mantendo o canto de cima à esquerda onde está (o quadrinho não pula).
    fn resize_camera(&mut self, area_w: f64, area_h: f64, aspect: f64, width: f64, x: f64, y: f64) {
        self.place.width = layout::pip_fraction_of(width, area_w);
        let real = layout::pip_width(area_w, area_h, aspect, self.place.width);
        (self.place.x, self.place.y) = layout::pip_fractions(area_w, area_h, real, (real * aspect).round(), x, y);
    }

    // ───────────────────────── Etiquetas, estatísticas e estado ─────────────────────────

    fn labels(&self, ui: &mut Ui, theme: &Theme, rect: Rect, place: Place) {
        let tiny = rect.width() < 190.0 || rect.height() < 110.0;
        let painter = ui.painter().clone();
        if place.embedded && !tiny {
            let mut right = rect.max.x - 10.0;
            let mut chip = |text: &str, f: egui::FontId, fill: Color32, pad: f32, radius: f32| {
                let width = widgets::text_width(ui, text, f.clone()) + pad * 2.0;
                let r = Rect::from_min_size(pos2(right - width, rect.min.y + 10.0), vec2(width, 19.0));
                painter.rect_filled(r, radius, fill);
                painter.label(r.center(), Align2::CENTER_CENTER, text, f, Color32::WHITE);
                right = r.min.x - 6.0;
            };
            if self.stats_shown
                && let Some(stats) = &self.stats
            {
                let (quality, rate) = stats::tile_labels(stats);
                for text in [rate, quality].into_iter().flatten() {
                    chip(&text, font(11.5, Weight::Regular), color(0x99000000), 8.0, 6.0);
                }
            }
            chip("AO VIVO", font(10.0, Weight::Bold), solid(theme, "Live"), 6.0, 4.0);
            let what = match self.mode {
                StreamMode::AudioOnly => "festa de música",
                StreamMode::Camera => "câmera",
                StreamMode::Screen => "tela",
            };
            let name = format!("{} · {what}", self.label);
            let f = font(12.5, Weight::SemiBold);
            let width = widgets::text_width(ui, &name, f.clone()).min(260.0).min(rect.width() - 40.0);
            let r = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.max.y - 10.0 - 24.0), vec2(width + 16.0, 24.0));
            painter.rect_filled(r, 6.0, color(0x99000000));
            widgets::text_trimmed(ui, pos2(r.min.x + 8.0, r.min.y + 4.0), &name, f, Color32::WHITE, width);
        }
        if self.stats_shown
            && rect.width() >= 300.0
            && rect.height() >= 200.0
            && let Some(stats) = &self.stats
        {
            let text = stats::panel(stats, self.drawn.2, self.camera_expected());
            let lines: Vec<_> = text.lines().map(|line| ui.fonts_mut(|f| f.layout_no_wrap(line.into(), egui::FontId::monospace(12.0), color(0xFFE6ECFF)))).collect();
            let width = lines.iter().map(|line| line.size().x).fold(0.0, f32::max);
            let panel = Rect::from_min_size(rect.min + vec2(18.0, 18.0), vec2(width + 34.0, 24.0 + 22.0 + 18.0 * lines.len() as f32));
            painter.rect(panel, 14.0, color(0xE60B1224), Stroke::new(1.0, color(0x26FFFFFF)), StrokeKind::Inside);
            painter.label(panel.min + vec2(17.0, 13.0), Align2::LEFT_TOP, "ESTATÍSTICAS", font(11.0, Weight::Bold), solid(theme, "AccentText"));
            for (i, line) in lines.into_iter().enumerate() {
                painter.galley(panel.min + vec2(17.0, 35.0 + 18.0 * i as f32), line, Color32::WHITE);
            }
        }
    }

    /// Conectando, esperando a aprovação, reconectando, erro ou fim.
    fn state_card(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, actions: &mut Vec<PlayerAction>) {
        let waiting = self.state == ConnectionState::Reconnecting && self.session.waiting_for_host();
        let stall = self.stall.filter(|_| self.connected());
        let (title, glyph, fill, ink, busy) = match self.state {
            ConnectionState::Connected if stall.is_some() => ("O vídeo não está chegando", "\u{E783}", "AmberSoft", "Amber", true),
            ConnectionState::Connected => ("Esperando o vídeo…", "\u{E71B}", "AccentSoft", "AccentText", true),
            ConnectionState::WaitingApproval => ("Esperando aprovação", "\u{E823}", "VioletSoft", "Violet", true),
            ConnectionState::Reconnecting if waiting => ("Esperando a próxima transmissão", "\u{E823}", "VioletSoft", "Violet", true),
            ConnectionState::Reconnecting => ("Reconectando…", "\u{E72C}", "AmberSoft", "Amber", true),
            ConnectionState::Error => ("Não deu para assistir", "\u{E783}", "DangerSoft", "Danger", false),
            ConnectionState::Closed => ("A transmissão terminou", "\u{E7E8}", "SurfaceRaised", "TextMuted", false),
            _ => ("Conectando…", "\u{E71B}", "AccentSoft", "AccentText", true),
        };
        let painter = ui.painter().clone();
        let icon_tile = |r: Rect, radius: f32, size: f32| {
            painter.rect_filled(r, radius, solid(theme, fill));
            painter.label(r.center(), Align2::CENTER_CENTER, glyph, icon(size), solid(theme, ink));
        };
        // Num quadro pequeno, só o símbolo e o título.
        if rect.width() < 380.0 || rect.height() < 330.0 {
            let tile = Rect::from_center_size(rect.center() - vec2(0.0, 14.0), vec2(40.0, 40.0));
            icon_tile(tile, 12.0, 17.0);
            painter.label(pos2(rect.center().x, tile.max.y + 8.0), Align2::CENTER_TOP, title, font(13.0, Weight::SemiBold), solid(theme, "Text"));
            return;
        }
        let close = matches!(self.state, ConnectionState::Error | ConnectionState::Closed) || waiting || stall.is_some();
        let explanation = match stall {
            Some(VideoStall::NoPackets) => Some(
                "A conexão está de pé, mas nenhum pacote de vídeo chega aqui. Pode ser o firewall ou o roteador barrando o UDP, ou o servidor numa versão antiga (atualize para a 2.0.1).",
            ),
            Some(VideoStall::NoVideo) => Some("A conexão funciona, mas a imagem não está vindo. Peça para quem transmite parar e começar de novo."),
            Some(VideoStall::Incomplete) => Some("Chegam pedaços do vídeo, mas nenhum quadro fecha: a rede está perdendo pacotes demais. Tente uma qualidade menor."),
            Some(VideoStall::NoImage) => Some("O vídeo chega, mas este PC não consegue mostrar. Atualize o driver de vídeo ou peça para quem transmite usar H.264."),
            None if self.connected() => Some("Conectado. O primeiro quadro está a caminho."),
            None => None,
        };
        let width = (rect.width() - 48.0).min(540.0);
        let wrap = Wrap { width: width - 82.0, font: font(14.5, Weight::Regular), fill: solid(theme, "TextMuted"), center: true, line_height: Some(22.0) };
        let message = Lines::new(ui, explanation.unwrap_or(&self.message), wrap);
        let height = 70.0 + 68.0 + 20.0 + 32.0 + 8.0 + message.height() + if busy { 26.0 } else { 0.0 } + if close { 24.0 + 42.0 } else { 0.0 };
        let card = Rect::from_center_size(rect.center(), vec2(width, height));
        painter.rect(card, 22.0, color(0xF20B1224), Stroke::new(1.0, color(0x26FFFFFF)), StrokeKind::Inside);
        let center = card.center().x;
        let tile = Rect::from_min_size(pos2(center - 34.0, card.min.y + 35.0), vec2(68.0, 68.0));
        icon_tile(tile, 20.0, 28.0);
        painter.label(pos2(center, tile.max.y + 20.0), Align2::CENTER_TOP, title, font(24.0, Weight::DisplayBold), solid(theme, "Text"));
        let mut y = tile.max.y + 60.0;
        let message_h = message.height();
        message.paint(&painter, pos2(card.min.x + 41.0, y));
        y += message_h;
        if busy {
            // Uma faixa que vai e volta: não se sabe quanto falta.
            let track = Rect::from_min_size(pos2(card.min.x + 81.0, y + 22.0), vec2(width - 162.0, 4.0));
            painter.rect_filled(track, 2.0, solid(theme, "SurfaceHover"));
            let t = (ui.input(|i| i.time) % 1.8 / 1.8) as f32;
            let x = track.min.x - track.width() * 0.35 + track.width() * 1.35 * t;
            let part = Rect::from_min_size(pos2(x, track.min.y), vec2(track.width() * 0.35, 4.0)).intersect(track);
            if part.width() > 1.0 {
                gradients.fill(&painter, theme, "AccentGradient", part, 2.0);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(33));
            y += 26.0;
        }
        if close {
            let button = Rect::from_center_size(pos2(center, y + 24.0 + 21.0), vec2(170.0, 42.0));
            self.own_areas.push(button);
            let label = if stall.is_some() { "Tentar de novo" } else { "Fechar o player" };
            if widgets::primary_button(ui, theme, gradients, button, label, 14.0).clicked() {
                if stall.is_some() {
                    self.stall = None;
                    self.session.reconnect();
                } else {
                    actions.push(PlayerAction::Close);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Mode;
    use egui::{Event, PointerButton, RawInput};
    use screenflow_session::viewer::{ViewerHooks, ViewerOptions};

    struct Screen {
        ctx: Context,
        theme: Theme,
        gradients: Gradients,
        player: Player,
        time: f64,
    }

    impl Screen {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.set_fonts(crate::ui::fonts::definitions(None));
            let session = Arc::new(ViewerSession::new(ViewerOptions::new("127.0.0.1", "teste"), ViewerHooks::default()));
            let camera = CameraPlace { corner: Default::default(), x: 0.0, y: 0.0, width: 0.2 };
            let feed = Arc::new(Feed::new(&ctx));
            let mut player = Player::new(Opening {
                key: "k".into(),
                label: "Ana".into(),
                person: None,
                is_self: false,
                session,
                feed,
                mode: StreamMode::default(),
                volume: 0.8,
                stats: false,
                camera,
            });
            player.state = ConnectionState::Connected;
            Screen { ctx, theme: Theme::new(Mode::Dark, None), gradients: Gradients::default(), player, time: 0.0 }
        }

        /// Um quadro `after` segundos depois do anterior.
        fn frame(&mut self, after: f64, events: Vec<Event>) {
            self.time += after;
            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0));
            let input = RawInput { screen_rect: Some(area), time: Some(self.time), events, ..Default::default() };
            let (player, theme, gradients) = (&mut self.player, &self.theme, &mut self.gradients);
            let mut output = self.ctx.run_ui(input, |ui| {
                player.show(ui, theme, gradients, area, Place { embedded: false, fullscreen: false, keys: true, ..Default::default() });
            });
            output.textures_delta.clear();
        }

        /// A barra está na tela e clicável.
        fn menu(&self) -> bool {
            self.player.own_areas.iter().any(|area| area.width() > 100.0)
        }

        fn mouse_to(&mut self, at: Pos2) {
            self.frame(0.1, vec![Event::PointerMoved(at)]);
            self.frame(0.1, vec![]);
        }
    }

    #[test]
    fn the_floating_menu_hides_while_controlling_until_asked() {
        let mut screen = Screen::new();
        screen.mouse_to(pos2(640.0, 700.0));
        assert!(screen.menu(), "assistindo, a barra aparece com o mouse");
        screen.player.controlling = true;
        screen.frame(0.1, vec![]);
        assert!(!screen.menu(), "ao começar a controlar ela some");
        screen.mouse_to(pos2(600.0, 710.0));
        assert!(!screen.menu(), "nem o mouse na borda de baixo a traz de volta");

        screen.player.toggle_control_menu();
        screen.mouse_to(pos2(640.0, 100.0));
        assert!(screen.menu(), "com o comando ela volta");
        screen.player.toggle_control_menu();
        screen.frame(0.1, vec![]);
        assert!(!screen.menu(), "o mesmo comando esconde");

        screen.player.toggle_control_menu();
        screen.frame(0.1, vec![]);
        screen.frame(MENU_STAYS + 1.0, vec![]);
        assert!(!screen.menu(), "sem o mouse perto, some sozinha");

        screen.player.toggle_control_menu();
        screen.player.controlling = false;
        screen.frame(0.1, vec![]);
        screen.player.controlling = true;
        screen.frame(0.1, vec![]);
        assert!(!screen.menu(), "outro controle começa escondido");
    }

    #[test]
    fn the_red_dot_opens_and_closes_the_menu() {
        let mut screen = Screen::new();
        screen.frame(0.1, vec![]);
        assert!(screen.player.own_areas.iter().all(|area| area.width() > 100.0), "só assistindo, não há botãozinho");
        screen.player.controlling = true;
        screen.frame(0.1, vec![]);
        let at = screen.player.own_areas[0].center();
        assert!(!screen.menu());
        for open in [true, false] {
            screen.mouse_to(at);
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            screen.frame(0.1, vec![button(true)]);
            screen.frame(0.1, vec![button(false)]);
            screen.frame(0.1, vec![]);
            assert_eq!(screen.menu(), open);
        }
    }

    #[test]
    fn the_hide_button_works_on_the_called_menu() {
        let mut screen = Screen::new();
        screen.player.controlling = true;
        screen.frame(0.1, vec![]);
        screen.player.toggle_control_menu();
        screen.mouse_to(pos2(640.0, 690.0));
        let bar = *screen.player.own_areas.iter().find(|area| area.width() > 100.0).unwrap();
        // O botão de esconder é o penúltimo da barra: 38 de largura, antes do de sair.
        let at = pos2(bar.max.x - 11.0 - 38.0 - 19.0, bar.center().y);
        screen.mouse_to(at);
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        screen.frame(0.1, vec![button(true)]);
        screen.frame(0.1, vec![button(false)]);
        screen.frame(0.1, vec![]);
        assert!(!screen.menu());
    }
}
