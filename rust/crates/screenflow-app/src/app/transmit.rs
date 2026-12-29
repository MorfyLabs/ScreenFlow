//! A transmissão deste PC na janela: o que mandar, começar, encerrar, trocar de modo e quem assiste. O que demora
//! (procurar os encoders, abrir as portas, despedir de quem assiste) roda em threads; a sessão avisa por [`HostEvent`], e
//! cada aviso leva o número da transmissão para um atrasado não mexer na seguinte.

mod badge;
mod control;
mod fill;
mod go_live;
mod sound;

use super::{App, Command};
use crate::model::Page;
use crate::pages::transmit::{Asking, Badge, TransmitAction, TransmitView};
use crate::room::service::OnAir;
use crate::sounds::AppSound;
use crate::studio::{AreaRequest, Camera, Studio};
use crate::theme::Theme;
use crate::ui::dialog::Dialog;
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::app_audio::{CaptureKind, StreamSound};
use screenflow_media::display::{self, CaptureTarget, DisplayMonitor};
use screenflow_media::layout::MAX_MASKS;
use screenflow_media::quality::{FRAME_RATES, Resolution, VideoCodec};
use screenflow_media::stream_mode::StreamMode;
use screenflow_net::local_networks::{self, LocalNetworkAddress, NetworkKind};
use screenflow_net::preference;
use screenflow_net::radmin::HOME_PAGE;
use screenflow_protocol::control::{Bye, StreamMode as WireMode};
use screenflow_room::governance::permission;
use screenflow_room::log;
use screenflow_security::session::is_valid_pin;
use screenflow_security::signer::SpaceSigner;
use screenflow_session::host::{
    ApprovalHandler, EventSink, HostEvent, HostOptions, HostSession, HostStatistics, ServerLinkState, ServerPublish, ViewerState,
};
use screenflow_session::media::CameraOverlay;
use screenflow_session::system_audio::SystemAudioOptions;
use screenflow_settings::settings::ServerRole;
use screenflow_update::radmin;
use screenflow_update::vendor::{Step, VendorError};
use std::sync::atomic::AtomicBool;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// As qualidades oferecidas para a câmera.
pub(super) fn camera_qualities() -> [(Resolution, i32, &'static str); 5] {
    [
        (Resolution::p720(), 30, "720p · 30 FPS"),
        (Resolution::p1080(), 30, "1080p · 30 FPS"),
        (Resolution::p1080(), 60, "1080p · 60 FPS"),
        (Resolution::p1440(), 30, "1440p · 30 FPS"),
        (Resolution::p2160(), 30, "4K · 30 FPS"),
    ]
}

/// Os fundos da câmera, na ordem da lista.
const EFFECTS: [(&str, &str); 3] = [("none", "Sem efeito"), ("blur", "Desfocar o fundo"), ("image", "Trocar o fundo por uma imagem")];
/// Quanto esperar a despedida ao fechar o programa.
const GOODBYE: Duration = Duration::from_secs(3);

/// Os dois `StreamMode`: o das configurações e o que vai na rede.
pub(super) fn wire(mode: StreamMode) -> WireMode {
    match mode {
        StreamMode::Screen => WireMode::Screen,
        StreamMode::Camera => WireMode::Camera,
        StreamMode::AudioOnly => WireMode::AudioOnly,
    }
}

/// Como a transmissão acaba, para a despedida que vai para quem assiste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// O botão Encerrar: quem assiste espera alguns minutos e entra sozinho se começar outra.
    Ended,
    /// Trocando de modo: volta em segundos.
    Switching(StreamMode),
}

/// O servidor de quem é a transmissão.
struct Scope {
    id: Uuid,
    access: String,
    check: crate::room::space::ViewerCheck,
}

/// A transmissão no ar.
struct Live {
    serial: u64,
    session: Arc<HostSession>,
    mode: StreamMode,
    target: CaptureTarget,
    address: Ipv4Addr,
    /// Vai também pelo servidor: o nome dele na tela.
    server: Option<String>,
    /// Só para quem está neste servidor.
    only_for: Option<Uuid>,
    window_exe: Option<String>,
    statistics: Option<HostStatistics>,
    testing: HashSet<Uuid>,
    known_viewers: HashSet<Uuid>,
    sound: sound::LiveMedia,
    control: Option<control::LiveControl>,
    badge: badge::Overlay,
    pub(super) preview: super::live_preview::Preview,
}

/// Quem estava assistindo e pode voltar sem pedir aprovação de novo: o endereço e até quando.
type Returning = Arc<Mutex<HashMap<String, Instant>>>;

pub(super) struct Transmit {
    studio: Option<Arc<dyn Studio>>,
    pub(super) view: TransmitView,
    /// A tela estava aberta no último quadro.
    shown: bool,
    monitors: Vec<DisplayMonitor>,
    sources: Vec<CaptureTarget>,
    source: Option<String>,
    cameras: Vec<Camera>,
    /// Procurando as câmeras; ou já procurou.
    cameras_loading: bool,
    cameras_known: bool,
    /// As opções da festa: tocando agora, só aberto, ou fechado (nada).
    party: Vec<(StreamSound, Option<bool>)>,
    networks: Vec<LocalNetworkAddress>,
    network: Option<Ipv4Addr>,
    pub(super) vpn_installed: bool,
    /// Instalando o Radmin VPN: em que passo está.
    pub(super) vpn_status: Option<Step>,
    pub(super) vpn_cancel: Arc<AtomicBool>,
    badge: Badge,
    state: String,
    starting: bool,
    /// A pessoa saiu da chamada enquanto a transmissão ainda abria: ela não fica no ar.
    abandoned: bool,
    serial: u64,
    live: Option<Live>,
    returning: Returning,
    approvals: Vec<(Asking, Sender<bool>)>,
    picker: Option<go_live::Picker>,
    /// A próxima transmissão é para o app todo, mesmo estando num servidor.
    public_next: bool,
    control: control::Control,
    /// Só na memória: com ela, quem transmite vê a própria tela sem contar como quem assiste.
    self_view: String,
}

const IDLE: &str = "Escolha o que compartilhar e clique em Iniciar.";

impl Transmit {
    /// Desenha a tela "Transmissão".
    pub(super) fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, gradients: &mut Gradients) -> Vec<TransmitAction> {
        crate::pages::transmit::show(ui, theme, gradients, &mut self.view)
    }

    pub(super) fn new(studio: Option<Arc<dyn Studio>>) -> Self {
        Transmit {
            studio,
            view: TransmitView::default(),
            public_next: false,
            shown: false,
            monitors: Vec::new(),
            sources: Vec::new(),
            source: None,
            cameras: Vec::new(),
            cameras_loading: false,
            cameras_known: false,
            party: Vec::new(),
            networks: Vec::new(),
            network: None,
            vpn_installed: false,
            vpn_status: None,
            vpn_cancel: Default::default(),
            badge: Badge::Stopped,
            state: IDLE.into(),
            starting: false,
            abandoned: false,
            serial: 0,
            live: None,
            returning: Returning::default(),
            approvals: Vec::new(),
            picker: None,
            control: Default::default(),
            self_view: Uuid::new_v4().simple().to_string().to_uppercase(),
        }
    }

    pub(super) fn studio(&self) -> Option<Arc<dyn Studio>> {
        self.studio.clone()
    }

    /// Os números da transmissão no ar e a sessão dela.
    pub(super) fn numbers(&self) -> Option<(Option<HostStatistics>, &HostSession)> {
        self.live.as_ref().map(|live| (live.statistics.clone(), &*live.session))
    }

    /// Os nomes das câmeras e qual é a salva.
    pub(super) fn camera_names(&self, saved: Option<&str>) -> (Vec<String>, usize) {
        let chosen = self.cameras.iter().position(|c| Some(c.id.as_str()) == saved).unwrap_or(0);
        (self.cameras.iter().map(|c| c.name.clone()).collect(), chosen)
    }

    pub(super) fn camera_id(&self, index: usize) -> Option<String> {
        self.cameras.get(index).map(|c| c.id.clone())
    }

    /// Desiste da transmissão que ainda está abrindo. `false`: não tem nenhuma.
    pub(super) fn abandon(&mut self) -> bool {
        self.abandoned = self.starting;
        self.starting
    }

    pub(super) fn seal(&self) -> Option<screenflow_security::frame_seal::FrameSeal> {
        self.live.as_ref().and_then(|live| live.session.options().seal.clone())
    }

    /// Está no ar para um público diferente de `wanted`.
    fn changes_audience(&self, wanted: Option<Uuid>) -> bool {
        self.live.as_ref().is_some_and(|live| live.only_for != wanted)
    }

    pub(super) fn is_live(&self) -> bool {
        self.live.is_some()
    }

    fn is(&self, serial: u64) -> bool {
        self.live.as_ref().is_some_and(|live| live.serial == serial)
    }

    fn chosen(&self) -> Option<&CaptureTarget> {
        self.sources.iter().find(|s| Some(&s.id) == self.source.as_ref())
    }

    /// O que está indo na tela, para a prévia (nada: câmera, festa, ou só entra quem tem o PIN ou a sua aprovação).
    pub(super) fn preview_source(&self) -> Option<(u64, CaptureTarget, Option<DisplayMonitor>)> {
        let live = self.live.as_ref().filter(|live| live.mode == StreamMode::Screen)?;
        let options = live.session.options();
        // A miniatura de uma janela inclui as bordas invisíveis dela, e a captura não: uma área tapada sairia do lugar.
        let area = live.session.capture_area();
        let cut = live.target.kind == CaptureKind::Window && (area.region.is_some() || !area.masks.is_empty());
        (options.pin.is_none() && !options.approve_each_viewer && !cut).then(|| (live.serial, live.target.clone(), self.monitor_of(&live.target)))
    }

    pub(super) fn preview(&mut self) -> Option<&mut super::live_preview::Preview> {
        self.live.as_mut().map(|live| &mut live.preview)
    }

    pub(super) fn is_serial(&self, serial: u64) -> bool {
        self.is(serial)
    }

    /// O monitor de uma fonte (a de todos os monitores vira um só, do tamanho da soma).
    fn monitor_of(&self, target: &CaptureTarget) -> Option<DisplayMonitor> {
        (target.kind == CaptureKind::Monitor).then(|| display::find(&self.monitors, Some(&target.id))).flatten()
    }

    fn adapter(&self) -> Option<&LocalNetworkAddress> {
        self.networks.iter().find(|n| Some(n.address) == self.network)
    }
}

impl App {
    // ───────────────────────── O que o resto do app pergunta ─────────────────────────

    /// O que está no ar e quantas pessoas assistem (nada: não está transmitindo).
    pub(super) fn live_summary(&self) -> Option<(String, usize)> {
        let live = self.transmit.live.as_ref()?;
        Some((live.session.summary(), live.session.watching_count().max(0) as usize))
    }

    /// Ver a sua própria transmissão, no seu quadro da chamada.
    pub(super) fn watch_self(&mut self, ctx: &Context) {
        let Some(live) = &self.transmit.live else { return };
        if live.mode == StreamMode::AudioOnly {
            return self.toasts.push(ToastKind::Info, "Na festa de música não há imagem para ver: quem entra ouve o som do seu PC.");
        }
        let request = super::watch::WatchRequest {
            host: live.address.to_string(),
            port: self.store.current.control_port,
            name: Some("Sua transmissão".into()),
            mode: Some(wire(live.mode)),
            person: Some(self.rooms.self_id()),
            self_view_token: Some(self.transmit.self_view.clone()),
            ..Default::default()
        };
        self.connect(ctx, request, false);
    }

    pub(super) fn open_transmit(&mut self, _ctx: &Context) {
        self.model.page = Some(Page::Transmit);
        self.model.settings.open = false;
    }

    pub(super) fn stop_broadcast(&mut self, ctx: &Context) {
        self.end_broadcast(ctx, End::Ended);
    }

    /// O atalho global da transmissão.
    pub(super) fn toggle_broadcast(&mut self, ctx: &Context) {
        if self.transmit.is_live() {
            self.end_broadcast(ctx, End::Ended);
            return self.toasts.push(ToastKind::Info, "Transmissão encerrada.");
        }
        // Só começa sozinho se a tela já foi aberta: antes disso ninguém escolheu o que vai.
        let ready = !self.transmit.sources.is_empty() || !self.transmit.networks.is_empty();
        self.show_window(ctx);
        self.open_transmit(ctx);
        if ready {
            self.start_broadcast(ctx);
        } else {
            self.toasts.push(ToastKind::Info, "Escolha o que transmitir e clique em Iniciar.");
        }
    }

    /// Os botões Tela, Câmera e Festa do painel da voz: ligar, desligar ou trocar.
    pub(super) fn quick_broadcast(&mut self, ctx: &Context, mode: StreamMode) {
        if self.transmit.starting {
            return;
        }
        match self.transmit.live.as_ref().map(|live| live.mode) {
            Some(current) if current == mode => self.stop_broadcast(ctx),
            // Com a tela no ar, a câmera entra (ou sai) junto dela.
            Some(StreamMode::Screen) if mode == StreamMode::Camera => {
                let with = !self.store.current.camera_with_screen;
                self.store.current.camera_with_screen = with;
                self.save("a câmera junto com a tela");
                self.switch_broadcast(ctx, StreamMode::Screen);
            }
            _ => self.open_picker(ctx, mode),
        }
    }

    // ───────────────────────── As listas ─────────────────────────

    fn refresh_sources(&mut self) {
        let Some(studio) = self.transmit.studio.clone() else { return };
        let monitors = studio.monitors();
        let mut sources: Vec<CaptureTarget> = monitors.iter().map(CaptureTarget::from_monitor).collect();
        if display::can_combine(&monitors) {
            sources.push(CaptureTarget::all_monitors(&monitors));
        }
        sources.extend(studio.windows());
        let t = &mut self.transmit;
        if !sources.iter().any(|s| Some(&s.id) == t.source.as_ref()) {
            t.source = sources.first().map(|s| s.id.clone());
        }
        (t.monitors, t.sources) = (monitors, sources);
    }

    pub(super) fn refresh_networks(&mut self) {
        let settings = &self.store.current;
        let networks: Vec<LocalNetworkAddress> = self.platform.networks().into_iter().filter(|n| n.is_up).collect();
        let of = |kind: NetworkKind| networks.iter().find(|n| n.kind == kind);
        let previous = networks.iter().find(|n| Some(n.address) == self.transmit.network);
        let preferred = preference::kind_of(settings.preferred_network.as_deref()).and_then(of);
        // A rede que chega no servidor em uso vem antes da ordem de sempre.
        let to_server = (settings.server_role == ServerRole::Join)
            .then(|| settings.server_endpoint())
            .flatten()
            .and_then(|(host, _)| host.parse::<IpAddr>().ok())
            .and_then(local_networks::route_to)
            .and_then(|route| networks.iter().find(|n| IpAddr::V4(n.address) == route));
        let chosen = previous.or(preferred).or(to_server).or_else(|| of(NetworkKind::Tailscale)).or_else(|| of(NetworkKind::Radmin)).or(networks.first());
        self.transmit.network = chosen.map(|n| n.address);
        self.transmit.networks = networks;
        self.transmit.vpn_installed = radmin::installed().is_some();
    }

    pub(super) fn load_cameras(&mut self) {
        let Some(studio) = self.transmit.studio.clone().filter(|_| !self.transmit.cameras_loading) else { return };
        self.transmit.cameras_loading = true;
        self.jobs.run("procurar as câmeras", move || studio.cameras(), |app, _, cameras| app.cameras_found(cameras));
    }

    fn cameras_found(&mut self, cameras: Vec<Camera>) {
        self.transmit.cameras_loading = false;
        self.transmit.cameras_known = true;
        self.transmit.cameras = cameras;
        self.picker_cameras();
    }

    /// A câmera escolhida: a salva, se ainda está ligada; senão a primeira.
    fn camera(&self) -> Option<&Camera> {
        let saved = self.store.current.camera_id.as_deref();
        self.transmit.cameras.iter().find(|c| Some(c.id.as_str()) == saved).or(self.transmit.cameras.first())
    }

    /// Ao abrir a tela: o que mudou neste PC desde a última vez.
    fn transmit_opened(&mut self) {
        self.refresh_networks();
        self.transmit.pin_from(&self.store.current.pin);
        if !self.transmit.is_live() {
            self.refresh_sources();
        }
        self.mode_shown();
    }

    /// O que cada modo precisa procurar.
    fn mode_shown(&mut self) {
        match self.store.current.mode {
            StreamMode::Camera => self.load_cameras(),
            StreamMode::Screen if self.store.current.camera_with_screen => self.load_cameras(),
            StreamMode::AudioOnly => self.load_party_apps(),
            StreamMode::Screen => {}
        }
    }

    // ───────────────────────── Começar ─────────────────────────

    fn transmit_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.transmit.badge = Badge::Error;
        self.transmit.state = text.clone();
        log::error(&format!("A transmissão não começou: {text}"));
        // Numa janela que fica até a pessoa fechar: o aviso no canto some sozinho e o motivo passava batido.
        let copy = format!("ScreenFlow {}: a transmissão não começou.\n{text}", screenflow_session::DISPLAY_VERSION);
        let dialog = Dialog::confirm("A transmissão não começou", text, "Copiar o erro", false);
        self.confirm(dialog, move |app, ctx| {
            ctx.copy_text(copy);
            app.toasts.push(ToastKind::Success, "Erro copiado. Cole na conversa com quem está ajudando.");
        });
    }

    /// Como sai o som desta transmissão.
    fn sound_options(&self, mode: StreamMode) -> SystemAudioOptions {
        let settings = &self.store.current;
        SystemAudioOptions {
            separate_apps: settings.separate_app_audio,
            muted_apps: settings.muted_apps.clone(),
            only_app: self.only_app(mode).cloned(),
            // O volume que vai é fixo: só quem assiste muda o que ouve (a opção da 1.8.5 não vale mais).
            keep_volume: true,
        }
    }

    /// A chave com que este PC assina (a dos servidores e a da identidade de quem transmite).
    pub(super) fn signer(&self) -> Arc<SpaceSigner> {
        self.rooms.signer()
    }

    /// A cópia pelo servidor ScreenFlow, se ligada: para onde vai e o nome do servidor. `Err`: falta o endereço.
    fn publish_target(&self) -> Result<Option<(ServerPublish, String)>, &'static str> {
        let settings = &self.store.current;
        if !settings.transmit_via_server {
            return Ok(None);
        }
        let stream_id = self.rooms.self_id();
        let text = |value: &Option<String>| value.clone().filter(|v| !v.is_empty());
        match settings.server_role {
            ServerRole::None => Ok(None),
            ServerRole::Host => Ok(Some((
                ServerPublish { host: "127.0.0.1".into(), port: 47810, password: text(&settings.hosted_server_password), stream_id },
                self.server_label(),
            ))),
            ServerRole::Join => {
                let (host, port) = settings
                    .server_endpoint()
                    .ok_or("Coloque o endereço do servidor em Configurações › Servidor, ou desligue “Transmitir também pelo servidor”.")?;
                let publish = ServerPublish { host, port: port.clamp(1, 65535) as u16, password: text(&settings.server_password), stream_id };
                Ok(Some((publish, self.server_label())))
            }
        }
    }

    fn server_label(&self) -> String {
        match self.store.current.server_role {
            ServerRole::Host => "deste PC".into(),
            _ => self.store.current.server_endpoint().map_or_else(|| "do ScreenFlow".into(), |(host, _)| host),
        }
    }

    /// Começa com o que está escolhido na tela (e nas configurações).
    pub(super) fn start_broadcast(&mut self, _ctx: &Context) {
        if self.transmit.is_live() || self.transmit.starting {
            return;
        }
        let Some(studio) = self.transmit.studio.clone() else {
            return self.transmit_error("Transmitir só funciona no Windows.");
        };
        if self.transmit.networks.is_empty() {
            self.refresh_networks();
        }
        let Some(adapter) = self.transmit.adapter().cloned() else {
            return self.transmit_error("Nenhuma rede ativa. Conecte o Radmin VPN ou o Tailscale e tente de novo.");
        };
        // Só para quem está num servidor: precisa estar conectado nele, e os cargos precisam deixar transmitir.
        // Na voz de um servidor, a transmissão é dele, sem precisar escolher nada.
        let in_server = self.rooms.voice_server().filter(|server| server.space().is_some()).and_then(|server| server.id());
        let public = std::mem::take(&mut self.transmit.public_next);
        let scope = match in_server.filter(|_| !public).map(|id| self.rooms.scopes().find(|server| server.id() == Some(id))) {
            None => None,
            Some(server) => match server.filter(|server| server.space().is_some_and(|space| space.info.connected)) {
                None => {
                    return self.transmit_error("O servidor da sua call não está conectado. Conecte ele no chat e tente de novo.");
                }
                Some(server) if !server.can(permission::STREAM) => {
                    let problem = format!("Os cargos de {} não deixam você transmitir nele. Peça para o dono ou para quem cuida dos cargos.", server.title());
                    return self.transmit_error(problem);
                }
                Some(server) => match (server.id(), server.stream_access(self.rooms.self_id()), server.viewer_check()) {
                    (Some(id), Some(access), Some(check)) => Some(Scope { id, access, check }),
                    _ => return self.transmit_error("O servidor da sua call não está conectado. Conecte ele no chat e tente de novo."),
                },
            },
        };
        // Dentro de um servidor não há senha nem aprovação, e a cópia vai cifrada com a chave dele. Fora, o servidor
        // ScreenFlow não confere a senha nem a aprovação de quem transmite: com uma delas, vai só direto.
        let guarded = scope.is_none() && self.store.current.approve_each_viewer;
        let publish = match if guarded { Ok(None) } else { self.publish_target() } {
            Ok(publish) => publish,
            Err(problem) => return self.transmit_error(problem),
        };
        let mode = self.store.current.mode;
        let settings = &self.store.current;
        let mut resolution = Resolution::from_label(Some(&settings.resolution));
        let mut fps = settings.fps;
        let mut overlay = None;
        let mut monitor = None;
        let target = match mode {
            StreamMode::AudioOnly => {
                (resolution, fps) = (Resolution::p720(), 30);
                CaptureTarget { kind: CaptureKind::Monitor, id: String::new(), label: "Festa de música".into(), width: 0, height: 0, refresh_rate_hz: 0, handle: 0 }
            }
            StreamMode::Camera => {
                let Some(camera) = self.camera().cloned() else {
                    return self.transmit_error("Nenhuma câmera encontrada. Conecte uma webcam e clique em atualizar.");
                };
                (resolution, fps) = (Resolution::from_label(Some(&settings.camera_resolution)), settings.camera_fps);
                self.store.current.camera_id = Some(camera.id.clone());
                CaptureTarget::from_camera(&camera.id, &camera.name, resolution.width, resolution.height, fps)
            }
            StreamMode::Screen => {
                if self.transmit.sources.is_empty() {
                    self.refresh_sources();
                }
                let Some(target) = self.transmit.chosen().cloned() else {
                    return self.transmit_error("Escolha um monitor ou uma janela.");
                };
                monitor = self.transmit.monitor_of(&target);
                if self.store.current.camera_with_screen {
                    if let Some(camera) = self.camera().cloned() {
                        self.store.current.camera_id = Some(camera.id.clone());
                        // A câmera vai num quadrinho: 720p a 30 FPS sobra (e pesa pouco no upload).
                        overlay = Some(CameraOverlay { device_id: camera.id, name: camera.name, width: 1280, height: 720, fps: 30 });
                    } else {
                        self.toasts.push(crate::ui::toast::ToastKind::Warning, "Nenhuma câmera encontrada: transmitindo só a tela.");
                    }
                }
                target
            }
        };
        if scope.is_none() && !is_valid_pin(self.store.current.pin.as_deref()) {
            return self.transmit_error("O PIN precisa ter pelo menos 4 caracteres.");
        }
        self.save("as escolhas da transmissão");

        self.transmit.starting = true;
        self.transmit.abandoned = false;
        self.transmit.badge = if mode == StreamMode::Camera { Badge::Camera } else { Badge::Starting };
        self.transmit.state = if mode == StreamMode::AudioOnly { "Preparando o som do PC…" } else { "Preparando captura e encoder…" }.into();
        studio.set_sound(self.sound_options(mode));
        studio.set_monitor(monitor.clone());
        self.apply_camera_effect();

        let networks = local_networks::ipv4_networks();
        let mask = networks.iter().find(|(address, _)| *address == adapter.address).map_or(Ipv4Addr::new(255, 255, 255, 0), |(_, mask)| *mask);
        let port = |value: i32| value.clamp(1, 65535) as u16;
        let settings = &self.store.current;
        let (publish, server) = publish.unzip();
        let mut options = HostOptions::new(&settings.device_name, IpAddr::V4(adapter.address), target.clone(), Vec::new());
        options.broadcast_address = IpAddr::V4(adapter.address | !mask);
        options.media_port = port(settings.media_port);
        options.control_port = port(settings.control_port);
        options.discovery_port = port(settings.discovery_port);
        options.pin = settings.pin.clone().filter(|pin| !pin.is_empty());
        options.approve_each_viewer = settings.approve_each_viewer;
        options.max_viewers = settings.max_viewers;
        options.monitor = monitor;
        options.resolution = resolution;
        options.fps = fps;
        options.bitrate_kbps = if mode == StreamMode::Screen { settings.bitrate_kbps } else { 0 };
        options.preferred_codec = settings.preferred_codec.and_then(|codec| VideoCodec::from_i64(i64::from(codec)));
        options.preferred_encoder = settings.preferred_encoder.clone();
        options.audio_enabled = mode == StreamMode::AudioOnly || settings.audio_enabled;
        options.audio_bitrate_kbps = settings.audio_bitrate_kbps;
        options.adaptive = settings.adaptive_quality;
        options.fec_group_size = settings.fec_group_size;
        options.upload_mbps = settings.upload_mbps;
        options.mode = wire(mode);
        options.music_bitrate_kbps = settings.music_bitrate_kbps;
        options.overlay_camera = overlay;
        options.area = (mode == StreamMode::Screen).then(|| settings.capture_area_now());
        options.server = publish;
        // Atende também nas outras redes deste PC: quem assiste conecta pela que tiver.
        // Servidor marcado como "só pelo servidor ScreenFlow": nenhuma outra rede deste PC atende.
        let relay_only = scope.as_ref().is_some_and(|scope| {
            self.rooms.server(Some(scope.id)).and_then(|server| server.space()).is_some_and(|space| space.info.adapter.as_deref() == Some(local_networks::RELAY_ONLY))
        });
        options.extra_bind_addresses = self
            .transmit
            .networks
            .iter()
            .filter(|_| !relay_only)
            // A rede local só quando a transmissão é só para membros: aí ninguém de fora entra.
            .filter(|n| n.address != adapter.address && (matches!(n.kind, NetworkKind::Radmin | NetworkKind::Tailscale) || (scope.is_some() && n.kind == NetworkKind::Local)))
            .map(|n| IpAddr::V4(n.address))
            .take(screenflow_room::packet::MAX_LIVE_ADDRESSES - 1)
            .collect();
        // O Tailscale não repassa broadcast: o anúncio da transmissão vai direto para quem está na sala.
        let rooms: Vec<_> = self.rooms.servers().filter_map(|server| server.room()).map(Arc::downgrade).collect();
        options.announce_to = Some(Arc::new(move || {
            let mut all = Vec::new();
            for address in rooms.iter().filter_map(std::sync::Weak::upgrade).flat_map(|room| room.peer_addresses()) {
                if !all.contains(&address) {
                    all.push(address);
                }
            }
            all
        }));
        let only_for = scope.as_ref().map(|scope| scope.id);
        // Aberta para o app todo com senha: a cópia pelo servidor vai cifrada com ela.
        if scope.is_none() && options.server.is_some() {
            options.seal = options.pin.as_deref().map(screenflow_security::frame_seal::FrameSeal::from_password);
        }
        if let Some(Scope { access, check, .. }) = scope {
            (options.pin, options.approve_each_viewer) = (None, false);
            options.seal = options.server.is_some().then(|| screenflow_security::frame_seal::FrameSeal::new(&access));
            options.server_access = Some(access);
            options.member_gate = Some(Arc::new(move |member, key| check(member, key).err()));
        }

        let people = self.rooms.known_people();
        options.remote_identity = Some(Arc::new(move |key| people.owner(key)));

        self.transmit.serial += 1;
        let serial = self.transmit.serial;
        let (events, approval) = (self.host_events(serial), self.approvals(serial));
        let (signer, token) = (self.signer(), self.transmit.self_view.clone());
        let (ports, exe_of) = ((settings_ports(&options)), target.clone());
        self.jobs.run(
            "começar a transmitir",
            move || {
                let window_exe = (exe_of.kind == CaptureKind::Window).then(|| studio.window_exe(exe_of.handle)).flatten();
                options.encoders = studio.hardware(false).encoders;
                if mode != StreamMode::AudioOnly && options.encoders.is_empty() {
                    return Err("Nenhum encoder de vídeo foi encontrado. Confira se a pasta 'ffmpeg' está junto do ScreenFlow.exe (veja Configurações › Diagnóstico).".to_owned());
                }
                let session = Arc::new(HostSession::new(options, studio.backend(), events, Some(signer), Some(token)));
                session.set_approval_handler(Some(approval));
                match session.start() {
                    Ok(()) => Ok((session, window_exe)),
                    Err(error) => {
                        log::error(&format!("Falha ao iniciar transmissão: {error}"));
                        session.stop();
                        Err(if error.kind() == std::io::ErrorKind::AddrInUse {
                            format!("As portas {ports} já estão em uso. Feche outra cópia do ScreenFlow (veja perto do relógio) e tente de novo.")
                        } else {
                            error.to_string()
                        })
                    }
                }
            },
            move |app, ctx, started| {
                app.transmit.starting = false;
                match started {
                    Ok((session, window_exe)) => {
                        let live = Live {
                            serial,
                            session,
                            mode,
                            target,
                            address: adapter.address,
                            server,
                            only_for,
                            window_exe,
                            statistics: None,
                            testing: HashSet::new(),
                            known_viewers: HashSet::new(),
                            sound: Default::default(),
                            control: None,
                            badge: Default::default(),
                            preview: Default::default(),
                        };
                        app.on_air(ctx, live);
                    }
                    Err(problem) => app.transmit_error(problem),
                }
            },
        );
    }

    fn on_air(&mut self, ctx: &Context, live: Live) {
        let (mode, address) = (live.mode, live.address);
        let via = live.server.as_ref().map(|label| format!(" Quem está no servidor {label} {} por lá.", if mode == StreamMode::AudioOnly { "ouve" } else { "assiste" }));
        self.transmit.state = if mode == StreamMode::AudioOnly {
            format!("Festa no ar em {address}. Quem quiser ouvir só precisa digitar esse IP.")
        } else {
            format!("Transmitindo {} em {address}. Quem quiser assistir só precisa digitar esse IP.", live.session.summary())
        } + via.as_deref().unwrap_or_default();
        self.transmit.badge = Badge::Live;
        self.transmit.live = Some(live);
        self.attach_control();
        self.publish_remote_state();
        self.publish_audio_apps();
        self.start_media();
        self.push_on_air();
        if std::mem::take(&mut self.transmit.abandoned) {
            return self.stop_broadcast(ctx);
        }
        let text = if mode == StreamMode::AudioOnly { "A festa começou. Toque uma música no PC!" } else { "Transmissão no ar." };
        self.toasts.push(ToastKind::Success, text);
        ctx.request_repaint();
    }

    fn host_events(&self, serial: u64) -> EventSink {
        let post = self.jobs.post();
        Arc::new(move |event| post.send(move |app, ctx| app.host_event(ctx, serial, event)))
    }

    /// Alguém quer entrar com a aprovação ligada: quem estava antes de encerrar ou trocar volta sem pedir de novo.
    fn approvals(&self, serial: u64) -> ApprovalHandler {
        let (post, returning) = (self.jobs.post(), self.transmit.returning.clone());
        Arc::new(move |request, answer| {
            let now = Instant::now();
            let back = {
                let mut returning = returning.lock().unwrap_or_else(PoisonError::into_inner);
                returning.retain(|_, until| *until > now);
                returning.contains_key(&request.address)
            };
            if back {
                log::info(&format!("{} ({}) voltou depois da troca: entrou sem pedir aprovação de novo.", request.name, request.address));
                let _ = answer.send(true);
                return;
            }
            post.send(move |app, _| {
                // Sem ninguém para responder, a resposta é "não" (o canal fecha).
                if !app.transmit.is(serial) && !app.transmit.starting {
                    return;
                }
                app.toasts.push_with(ToastKind::Info, format!("{} ({}) quer entrar.", request.name, request.address), "Ver pedido", Command::Transmit);
                app.sounds.play(AppSound::Alert);
                app.transmit.approvals.push((Asking { id: request.id, name: request.name, address: request.address }, answer));
            });
        })
    }

    fn host_event(&mut self, ctx: &Context, serial: u64, event: HostEvent) {
        if !self.transmit.is(serial) {
            return;
        }
        match event {
            HostEvent::Status(text) => self.transmit.state = text,
            // A janela ou o monitor sumiu: encerra de verdade, sem ficar "ao vivo" com a captura parada.
            HostEvent::CaptureLost(text) => {
                self.toasts.push(ToastKind::Warning, text);
                self.end_broadcast(ctx, End::Ended);
            }
            HostEvent::ViewersChanged => self.viewers_changed(),
            HostEvent::Statistics(statistics) => {
                if let Some(live) = &mut self.transmit.live {
                    live.statistics = Some(statistics);
                }
            }
            HostEvent::BandwidthMeasured { name, mbps } => {
                self.toasts.push(
                    ToastKind::Success,
                    format!("Banda até {name}: {mbps:.0} Mbps. Esse valor fica salvo como o seu upload, para dividir a qualidade entre quem assiste."),
                );
                self.store.current.upload_mbps = mbps.max(self.store.current.upload_mbps * 0.5);
                self.save("o upload medido");
            }
            HostEvent::RemoteRequested(request) => self.remote_requested(request),
            HostEvent::ControlRequested(request) => self.control_requested(ctx, request),
            HostEvent::ServerChanged => self.push_on_air(),
        }
        ctx.request_repaint();
    }

    fn viewers_changed(&mut self) {
        let Some(live) = &mut self.transmit.live else { return };
        let now: HashSet<Uuid> = live.session.viewers().iter().map(|v| v.id).collect();
        let joined = now.iter().any(|id| !live.known_viewers.contains(id));
        live.known_viewers = now;
        live.testing.retain(|id| live.known_viewers.contains(id));
        self.control_viewers_changed();
        if joined {
            // Quem entrou já recebeu a lista de apps guardada; uma lida agora vai logo em seguida.
            self.publish_audio_apps();
        }
        self.push_on_air();
    }

    /// O que a sala mostra do que você transmite e assiste.
    pub(super) fn push_on_air(&mut self) {
        let mut on_air = OnAir { watching: !self.watching.is_empty(), ..Default::default() };
        if let Some(live) = &self.transmit.live {
            let session = &live.session;
            on_air.live = true;
            on_air.only_for = live.only_for;
            on_air.mode = wire(live.mode);
            on_air.summary = session.summary();
            on_air.preview = live.preview.shown();
            on_air.audio = session.audio_enabled();
            on_air.camera = session.has_camera_overlay();
            on_air.viewers = session.watching_count();
            // Pelo servidor só depois que a transmissão chegou lá: antes disso, quem assiste entra direto neste PC.
            on_air.via_server = session.server_state() == ServerLinkState::Live;
            on_air.pin_required = !on_air.via_server && session.options().pin.is_some();
            on_air.address = Some(IpAddr::V4(live.address));
            for address in session.listening_addresses() {
                if !on_air.addresses.contains(&address.ip()) {
                    on_air.addresses.push(address.ip());
                }
            }
        }
        self.rooms.set_on_air(&self.store.current, on_air);
    }

    // ───────────────────────── Encerrar e trocar ─────────────────────────

    /// O servidor para o qual uma transmissão começada agora vai (nada: para todo mundo).
    fn wanted_server(&self) -> Option<Uuid> {
        let in_server = self.rooms.voice_server().filter(|server| server.space().is_some()).and_then(|server| server.id());
        in_server.filter(|_| !self.transmit.public_next)
    }

    fn end_broadcast(&mut self, ctx: &Context, end: End) {
        let Some(live) = self.transmit.live.take() else { return };
        // Trocar de modo não muda quem assiste.
        let public = live.only_for.is_none();
        let session = self.take_down(ctx, live, end);
        self.jobs.run("encerrar a transmissão", move || session.stop(), move |app, ctx, ()| {
            if let End::Switching(mode) = end {
                app.transmit.starting = false;
                app.store.current.mode = mode;
                if std::mem::take(&mut app.transmit.abandoned) {
                    app.close_self_view(ctx);
                    app.transmit.badge = Badge::Stopped;
                    app.transmit.state = "Transmissão encerrada.".into();
                    return;
                }
                app.transmit.public_next = public;
                app.start_broadcast(ctx);
                if !app.transmit.starting {
                    app.toasts.push(
                        ToastKind::Warning,
                        "Não deu para começar no outro modo. Quem estava assistindo espera alguns segundos; confira as opções e clique em Iniciar.",
                    );
                }
            }
        });
        if let End::Switching(_) = end {
            self.transmit.starting = true;
            self.transmit.badge = Badge::Starting;
            self.transmit.state = "Trocando de modo…".into();
        } else {
            self.transmit.badge = Badge::Stopped;
            self.transmit.state = "Transmissão encerrada.".into();
            self.show_after_session(ctx);
        }
    }

    /// Solta tudo o que é da transmissão neste PC; sobra a sessão, para despedir e fechar.
    fn take_down(&mut self, ctx: &Context, mut live: Live, end: End) -> Arc<HostSession> {
        self.detach_control(&mut live);
        if let Some(preview) = live.preview.shown() {
            self.forget_preview(&preview);
        }
        self.transmit.approvals.clear();
        self.transmit.view.apps = None;
        let device = &self.store.current.device_name;
        let (farewell, resume) = match end {
            End::Switching(next) => {
                let seconds = Bye::SWITCH_RESUME_SECONDS;
                let reason = format!("{device} está trocando de modo.");
                (Bye { reason, code: Some(Bye::SWITCHING.into()), resume_seconds: seconds, next_mode: Some(wire(next)) }, seconds)
            }
            End::Ended => {
                self.close_self_view(ctx);
                let seconds = Bye::ENDED_RESUME_SECONDS;
                (Bye { reason: "O host encerrou a transmissão.".into(), code: Some(Bye::ENDED.into()), resume_seconds: seconds, next_mode: None }, seconds)
            }
        };
        let until = Instant::now() + Duration::from_secs(resume.max(0) as u64);
        let mut returning = self.transmit.returning.lock().unwrap_or_else(PoisonError::into_inner);
        for viewer in live.session.viewers().into_iter().filter(|v| v.state == ViewerState::Streaming && !v.is_server) {
            returning.insert(viewer.address, until);
        }
        drop(returning);
        live.session.set_farewell(farewell);
        let session = live.session.clone();
        drop(live);
        self.push_on_air();
        session
    }

    /// Troca de modo sem derrubar quem assiste. A câmera é procurada antes, com a transmissão de agora ainda no ar.
    pub(super) fn switch_broadcast(&mut self, ctx: &Context, mode: StreamMode) {
        if !self.transmit.is_live() || self.transmit.starting {
            return;
        }
        let needs_camera = mode == StreamMode::Camera || (mode == StreamMode::Screen && self.store.current.camera_with_screen);
        let Some(studio) = self.transmit.studio.clone() else { return };
        if !needs_camera || self.transmit.cameras_known {
            return self.end_broadcast(ctx, End::Switching(mode));
        }
        self.jobs.run("procurar as câmeras", move || studio.cameras(), move |app, ctx, cameras| {
            app.cameras_found(cameras);
            app.end_broadcast(ctx, End::Switching(mode));
        });
    }

    /// Fechando o programa: a despedida é de vez, e espera pouco.
    pub(super) fn close_broadcast(&mut self) {
        let Some(mut live) = self.transmit.live.take() else { return };
        self.detach_control(&mut live);
        self.transmit.approvals.clear();
        let session = live.session.clone();
        drop(live);
        session.set_farewell(Bye { reason: "O host encerrou a transmissão.".into(), code: None, resume_seconds: 0, next_mode: None });
        let (sender, receiver) = channel::<()>();
        let _ = std::thread::Builder::new().name("ScreenFlow encerrar a transmissão".into()).spawn(move || {
            session.stop();
            drop(sender);
        });
        let _ = receiver.recv_timeout(GOODBYE);
    }

    /// Fecha o quadro da sua própria transmissão.
    fn close_self_view(&mut self, ctx: &Context) {
        self.close_self_player(ctx);
    }

    // ───────────────────────── A cada volta ─────────────────────────

    /// O que a transmissão precisa mesmo com a janela minimizada: a música que toca, os prazos do controle remoto, o aviso
    /// por cima da tela e a lista de apps.
    /// A tela "Transmissão" saiu da frente: ao voltar, tudo é procurado de novo.
    pub(super) fn transmit_hidden(&mut self) {
        if std::mem::take(&mut self.transmit.shown) {
            self.close_apps();
        }
    }

    pub(super) fn sync_transmit(&mut self, ctx: &Context) {
        if self.rooms.on_air().watching == self.watching.is_empty() {
            self.push_on_air();
        }
        if !self.transmit.is_live() {
            return;
        }
        self.sync_media();
        self.sync_control_grants();
        self.sync_badge(self.in_background(ctx));
        self.sync_live_preview();
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    // ───────────────────────── O que foi pedido na tela ─────────────────────────

    pub(super) fn transmit_action(&mut self, ctx: &Context, action: TransmitAction) {
        use TransmitAction as Do;
        let settings = &mut self.store.current;
        match action {
            Do::Start => {
                let mode = settings.mode;
                return self.open_picker(ctx, mode);
            }
            Do::Stop => return self.stop_broadcast(ctx),
            Do::Switch(mode) => return self.switch_broadcast(ctx, mode),
            Do::Mode(mode) => {
                settings.mode = mode;
                self.mode_shown();
            }
            Do::Source(i) => {
                self.transmit.source = self.transmit.sources.get(i).map(|s| s.id.clone());
                return;
            }
            Do::RefreshSources => return self.refresh_sources(),
            Do::Resolution(i) => {
                settings.resolution = Resolution::all()[i.min(3)].label.clone();
                return self.quality_changed(None);
            }
            Do::FrameRate(i) => {
                settings.fps = FRAME_RATES[i.min(FRAME_RATES.len() - 1)];
                return self.quality_changed(None);
            }
            Do::CameraQuality(i) => {
                let [.., last] = camera_qualities();
                let (resolution, fps, _) = camera_qualities().into_iter().nth(i).unwrap_or(last);
                (settings.camera_resolution, settings.camera_fps) = (resolution.label, fps);
                return self.quality_changed(None);
            }
            Do::Fixed(on) => {
                settings.adaptive_quality = !on;
                return self.quality_changed(None);
            }
            Do::PickArea => return self.pick_area(false),
            Do::PickMask => return self.pick_area(true),
            Do::ShowAll => {
                settings.capture_region = None;
                settings.capture_masks.clear();
                return self.area_changed();
            }
            Do::Cursor(on) => {
                settings.capture_show_cursor = on;
                return self.area_changed();
            }
            Do::HideNotifications(on) => {
                settings.mask_notifications = on;
                return self.area_changed();
            }
            Do::CameraWith(on) => {
                settings.camera_with_screen = on;
                self.mode_shown();
            }
            Do::Camera(i) => match self.transmit.cameras.get(i) {
                Some(camera) => settings.camera_id = Some(camera.id.clone()),
                None => return,
            },
            Do::RefreshCameras => return self.load_cameras(),
            Do::Effect(i) => return self.choose_effect(EFFECTS[i.min(2)].0),
            Do::PickBackground => return self.pick_background(),
            Do::PartyApp(i) => return self.choose_party_app(i),
            Do::RefreshParty => return self.load_party_apps(),
            Do::Music(i) => settings.music_bitrate_kbps = screenflow_media::audio::MUSIC_BITRATES[i.min(3)],
            Do::Sound(on) => settings.audio_enabled = on,
            Do::CopyIp => {
                if let Some(address) = self.transmit.network {
                    ctx.copy_text(address.to_string());
                    self.toasts.push(ToastKind::Success, format!("IP {address} copiado. É só mandar para quem vai assistir."));
                }
                return;
            }
            Do::Vpn => return self.open_radmin(),
            Do::RefreshNetworks => return self.refresh_networks(),
            Do::Network(i) => {
                self.transmit.network = self.transmit.networks.get(i).map(|n| n.address);
                return;
            }
            Do::ViaServer(on) => settings.transmit_via_server = on,
            Do::Approve(on) => settings.approve_each_viewer = on,
            Do::Pin => {
                let pin = self.transmit.view.pin.trim().to_owned();
                settings.pin = (!pin.is_empty()).then_some(pin);
                return self.save_soon();
            }
            Do::ViewerControls(on) => return self.viewer_controls_changed(on),
            Do::MediaSession(i) => return self.choose_media(i),
            Do::MediaPrevious => return self.media_key(screenflow_media::media_apps::MediaKey::Previous),
            Do::MediaPlayPause => return self.media_key(screenflow_media::media_apps::MediaKey::PlayPause),
            Do::MediaNext => return self.media_key(screenflow_media::media_apps::MediaKey::Next),
            Do::MediaSkip(seconds) => return self.media_skip(seconds),
            Do::MediaSeek(position) => return self.media_seek(position),
            Do::OpenApps => return self.open_apps(ctx),
            Do::RefreshApps => return self.load_apps(),
            Do::CloseApps => return self.close_apps(),
            Do::Answer(id, yes) => {
                if let Some(index) = self.transmit.approvals.iter().position(|(who, _)| who.id == id) {
                    let _ = self.transmit.approvals.remove(index).1.send(yes);
                }
                return;
            }
            Do::Kick(id) => {
                if let Some(live) = &self.transmit.live {
                    live.session.kick(id);
                }
                return;
            }
            Do::TestBandwidth(id) => return self.test_bandwidth(id),
            Do::RemoteControl => return self.open_remote_control(ctx),
        }
        self.save("as escolhas da transmissão");
    }

    fn test_bandwidth(&mut self, id: Uuid) {
        let Some(live) = &mut self.transmit.live else { return };
        if !live.testing.insert(id) {
            return;
        }
        let (session, serial) = (live.session.clone(), live.serial);
        self.jobs.run("testar a banda", move || session.run_bandwidth_test(id, 3, 200), move |app, _, ()| {
            if let Some(live) = app.transmit.live.as_mut().filter(|live| live.serial == serial) {
                live.testing.remove(&id);
            }
        });
    }

    /// A qualidade mudou aqui (`by`: ou pelo player de alguém): no ar, vale na hora. Devolve pelo toast o que ficou.
    pub(super) fn quality_changed(&mut self, by: Option<&str>) {
        self.save("a qualidade");
        let Some(live) = &self.transmit.live else { return };
        let settings = &self.store.current;
        let (resolution, fps) = match live.mode {
            StreamMode::Camera => (Resolution::from_label(Some(&settings.camera_resolution)), settings.camera_fps),
            StreamMode::Screen => (Resolution::from_label(Some(&settings.resolution)), settings.fps),
            StreamMode::AudioOnly => return,
        };
        let (label, adaptive) = (resolution.label.clone(), settings.adaptive_quality);
        let changed = live.session.change_quality(resolution, fps, adaptive);
        // Sem mudança, quem pediu recebe o estado de novo e o player volta a mostrar a de agora.
        self.publish_remote_state();
        if !changed {
            return;
        }
        let (kind, text) = match (by, adaptive) {
            (Some(who), true) => (ToastKind::Info, format!("{who} trocou a qualidade para {label} a {fps} FPS. Vale para todo mundo que está assistindo.")),
            (Some(who), false) => (ToastKind::Info, format!("{who} deixou a qualidade fixa em {label} a {fps} FPS. Vale para todo mundo que está assistindo.")),
            (None, true) => (ToastKind::Success, format!("Qualidade agora: {label} a {fps} FPS. Quem está assistindo já recebe assim.")),
            (None, false) => (ToastKind::Success, format!("Qualidade fixa em {label} a {fps} FPS. Quem está assistindo já recebe assim.")),
        };
        self.toasts.push(kind, text);
    }

    // ───────────────────────── A parte da tela ─────────────────────────

    fn pick_area(&mut self, mask: bool) {
        let limit = MAX_MASKS - 1;
        if mask && self.store.current.capture_masks.len() >= limit {
            return self.toasts.push(ToastKind::Warning, format!("Dá para tapar até {limit} áreas. Use “Mostrar tudo de novo” para recomeçar."));
        }
        let target = self.transmit.live.as_ref().map(|live| &live.target).or(self.transmit.chosen()).filter(|t| t.kind != CaptureKind::Camera).cloned();
        let place = target.zip(self.transmit.studio.clone()).and_then(|(target, studio)| {
            let bounds = studio.bounds(&target, self.transmit.monitor_of(&target).as_ref())?;
            Some((studio, bounds))
        });
        let Some((studio, bounds)) = place else {
            return self.toasts.push(ToastKind::Warning, "Escolha um monitor ou uma janela primeiro.");
        };
        let settings = &self.store.current;
        let existing = if mask { settings.capture_area_now().masks } else { settings.capture_region.into_iter().collect() };
        let post = self.jobs.post();
        studio.pick_area(
            AreaRequest { bounds, mask, existing },
            Box::new(move |picked| {
                let Some(area) = picked else { return };
                post.send(move |app, _| {
                    let settings = &mut app.store.current;
                    if mask {
                        settings.capture_masks.push(area);
                    } else {
                        // As áreas tapadas são da tela inteira: continuam valendo dentro da parte nova.
                        settings.capture_region = Some(area);
                    }
                    app.area_changed();
                });
            }),
        );
    }

    /// Guarda e, no ar, troca a captura na hora (o que ficou embaixo de uma área nova para de ir no próximo quadro).
    fn area_changed(&mut self) {
        self.store.current.normalize();
        self.save("a parte da tela");
        if let Some(live) = self.transmit.live.as_ref().filter(|live| live.mode == StreamMode::Screen) {
            live.session.set_capture_area(self.store.current.capture_area_now());
        }
    }

    // ───────────────────────── O fundo da câmera ─────────────────────────

    /// Passa o efeito escolhido para a câmera que estiver ligada.
    fn apply_camera_effect(&self) {
        let settings = &self.store.current;
        if let Some(studio) = &self.transmit.studio {
            studio.set_camera_effect(&settings.camera_effect, settings.camera_background_image.as_deref());
        }
    }

    pub(super) fn choose_effect(&mut self, effect: &str) {
        self.store.current.camera_effect = effect.into();
        self.save("o fundo da câmera");
        self.apply_camera_effect();
        if effect == "image" && self.store.current.camera_background_image.is_none() {
            self.pick_background();
        }
    }

    pub(super) fn pick_background(&mut self) {
        let patterns = ["*.png", "*.jpg", "*.jpeg", "*.bmp", "*.gif"].join(";");
        let filters = vec![crate::desk::Filter { name: "Imagens".into(), patterns }];
        let dialog = crate::desk::FileDialog::Open { title: "Escolha a imagem do fundo da câmera".into(), filters, many: false };
        self.pick(dialog, |app, _, paths| {
            let (Some(path), Some(studio)) = (paths.into_iter().next(), app.transmit.studio.clone()) else { return };
            let path = path.to_string_lossy().into_owned();
            app.jobs.run(
                "fundo da câmera",
                move || (studio.is_background(&path), path),
                |app, _, (good, path)| {
                    if !good {
                        return app.toasts.push(ToastKind::Warning, "Esta imagem não serve como fundo (use PNG, JPG, BMP ou GIF de até 25 MB).");
                    }
                    app.store.current.camera_background_image = Some(path);
                    app.store.current.camera_effect = "image".into();
                    app.save("o fundo da câmera");
                    app.apply_camera_effect();
                },
            );
        });
    }

    // ───────────────────────── Radmin VPN ─────────────────────────

    /// Abre o Radmin VPN (para entrar numa rede) ou, sem ele neste PC, baixa do site oficial e instala.
    pub(super) fn open_radmin(&mut self) {
        if self.transmit.vpn_status.is_some() {
            return;
        }
        if let Some(program) = radmin::installed() {
            if self.platform.open(&program.to_string_lossy()).is_err() {
                self.toasts.push(ToastKind::Info, "Abra o Radmin VPN pelo menu Iniciar e entre na mesma rede que os outros.");
            }
            return;
        }
        self.transmit.vpn_status = Some(Step::text("Procurando a versão mais nova do Radmin VPN…"));
        let cancel = Arc::new(AtomicBool::new(false));
        self.transmit.vpn_cancel = cancel.clone();
        let post = self.jobs.post();
        let version = super::current_version();
        self.jobs.run(
            "instalar o Radmin VPN",
            move || {
                radmin::install(version, &cancel, &mut |step| {
                    post.send(move |app, _| {
                        if app.transmit.vpn_status.is_some() {
                            app.transmit.vpn_status = Some(step);
                        }
                    });
                })
            },
            |app, _, result| {
                app.transmit.vpn_status = None;
                match result {
                    Ok(()) => {
                        let opened = radmin::installed().is_some_and(|program| app.platform.open(&program.to_string_lossy()).is_ok());
                        let text = if opened {
                            "Radmin VPN instalado. Na janela dele, entre na mesma rede dos seus amigos (nome e senha da rede)."
                        } else {
                            "Radmin VPN instalado. Abra o Radmin VPN pelo menu Iniciar e entre na mesma rede dos seus amigos."
                        };
                        app.toasts.push(ToastKind::Success, text);
                    }
                    Err(VendorError::Cancelled) => app.toasts.push(ToastKind::Info, "Instalação do Radmin VPN cancelada."),
                    Err(VendorError::Failed(problem)) => app.toasts.push_with(ToastKind::Warning, problem, "Abrir o site", Command::Open(HOME_PAGE)),
                }
                app.refresh_networks();
            },
        );
    }
}

fn settings_ports(options: &HostOptions) -> String {
    format!("{}/{}", options.control_port, options.media_port)
}

impl Transmit {
    fn pin_from(&mut self, pin: &Option<String>) {
        self.view.pin = pin.clone().unwrap_or_default();
    }
}
