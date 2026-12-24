//! As Configurações numa janela por cima de tudo (`SettingsOverlay` de `MainWindow.xaml` + `SettingsPage.xaml`): a lista
//! da esquerda escolhe o assunto e a direita mostra os cartões dele. As escolhas ficam num rascunho até "Salvar
//! alterações"; o tema e a cor valem na hora, como na 1.8.5.

use screenflow_control::shortcut::{self, Shortcut, Shortcuts};
use crate::i18n::tr;
use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::monitor::{self, MonitorView};
use super::overview::{self, OverviewAction, OverviewView};
use super::updates::{self, UpdatesAction, UpdatesView};
use crate::theme::{Theme, tokens};
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::logo::Logos;
use crate::ui::form::{self, Pair, Tile};
use crate::ui::paint::{Gradients, color};
use crate::ui::widgets::{self, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, TextureHandle, Ui, UiBuilder, pos2, vec2};
use screenflow_media::audio::MUSIC_BITRATES;
use screenflow_media::quality::{FRAME_RATES, Resolution};
use screenflow_settings::color_themes;
use screenflow_net::local_networks::{self, LocalNetworkAddress};
use screenflow_net::preference;
use screenflow_room::server::DEFAULT_SERVER_CONTROL_PORT;
use crate::room::private::PrivateRoomView;
use uuid::Uuid;
use screenflow_settings::settings::{AppSettings, AudioMixerSettings, SAME_AS_VOICE, ServerRole};

/// Os itens da lista da esquerda (as `Tag` do XAML).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Nav {
    #[default]
    Profile,
    Voice,
    Stream,
    Network,
    Themes,
    Updates,
    Shortcuts,
    Notifications,
    Privacy,
    Player,
    Server,
    Transmit,
    Monitor,
    Overview,
}

const NAV_MAIN: [(Nav, &str); 9] = [
    (Nav::Profile, "Perfil"),
    (Nav::Voice, "Voz e áudio"),
    (Nav::Stream, "Vídeo e transmissão"),
    (Nav::Network, "Rede (Tailscale / Radmin)"),
    (Nav::Themes, "Temas"),
    (Nav::Updates, "Atualizações"),
    (Nav::Shortcuts, "Atalhos"),
    (Nav::Notifications, "Notificações"),
    (Nav::Privacy, "Privacidade e status"),
];
const NAV_MORE: [(Nav, &str); 5] = [
    (Nav::Player, "Assistir e player"),
    (Nav::Server, "Servidor ScreenFlow"),
    (Nav::Transmit, "Transmitir"),
    (Nav::Monitor, "Monitoramento"),
    (Nav::Overview, "Visão geral"),
];

/// As abas da página de Configurações (`SettingsTab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    General,
    Stream,
    Player,
    Voice,
    Server,
    Network,
}

impl Nav {
    /// A aba que o item abre (`SettingsNav_Click`); `None` para as telas que não são a página de Configurações.
    pub fn tab(self) -> Option<Tab> {
        Some(match self {
            Nav::Profile | Nav::Themes => Tab::General,
            Nav::Voice => Tab::Voice,
            Nav::Stream => Tab::Stream,
            Nav::Network => Tab::Network,
            Nav::Player | Nav::Shortcuts => Tab::Player,
            Nav::Server => Tab::Server,
            _ => return None,
        })
    }
}

/// O que foi pedido nas Configurações.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsAction {
    Close,
    /// Gravar o rascunho (já conferido) no `settings.json`.
    Save(Box<AppSettings>),
    /// O aviso de um problema ao salvar (o PIN curto).
    Warning(String),
    AutoConfigure,
    ChoosePhoto,
    RemovePhoto,
    /// O tema (escuro/claro) ou a cor mudou: vale na hora.
    Appearance { light: bool, color: Option<String> },
    /// (2.1.1) Inglês ou português, vale na hora.
    Language(bool),
    /// Telas que abrem fora da página de Configurações (presença, transmitir).
    OpenPresence,
    OpenTransmit,
    OpenWatch,
    /// O que foi pedido na tela "Visão geral".
    Overview(OverviewAction),
    RefreshMicrophones,
    RefreshSpeakers,
    MicTest,
    MicMonitor,
    /// Um volume do mixer mudou e a pessoa soltou: vale e grava na hora, sem "Salvar".
    Mixer(AudioMixerSettings),
    /// Liga ou desliga guardar o chat numa pasta (vale na hora, como na 1.8.5).
    Archive(bool),
    ArchiveChoose,
    ArchiveDrive,
    ArchiveOpen,
    /// Um botão da sala privada (vale na hora).
    Private(PrivateAction),
    Tailscale(VpnButton),
    Radmin(VpnButton),
    RefreshServer,
    /// Copiar um endereço deste PC.
    CopyAddress(String),
    OpenFirewall,
    RefreshDiagnostics,
    CopyDiagnostics,
    OpenLogs,
    /// O que foi pedido na tela "Atualizações".
    Updates(UpdatesAction),
}

/// O que foi pedido no cartão da sala privada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrivateAction {
    Create { approved_only: bool },
    Join(String),
    Copy,
    Rotate,
    Leave,
    ApprovedOnly(bool),
    Approve(Uuid),
    Remove(Uuid),
    Unblock(Uuid),
}

/// Um botão do cartão do Tailscale ou do Radmin VPN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpnButton {
    /// Instalar, entrar na conta, ligar ou abrir (o texto diz qual).
    Main,
    Cancel,
    Open,
    Guide,
}

/// O cartão do Tailscale ou do Radmin VPN.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VpnCard {
    pub text: String,
    /// O botão principal (nada: já está ligado).
    pub main: Option<&'static str>,
    pub busy: bool,
    pub progress: Option<f64>,
    /// Mostra "Abrir o Tailscale".
    pub open: bool,
}

/// O teste do microfone e o retorno.
#[derive(Clone, Debug, PartialEq)]
pub struct MicView {
    /// O volume na barra (0 a 1).
    pub level: f32,
    pub testing: bool,
    pub test_text: (String, &'static str),
    pub monitoring: bool,
    pub monitor_text: (String, &'static str),
}

impl Default for MicView {
    fn default() -> Self {
        let subtle = |text: &str| (text.to_owned(), "TextSubtle");
        Self {
            level: 0.0,
            testing: false,
            test_text: subtle(MIC_TEST_TEXT),
            monitoring: false,
            monitor_text: subtle(MIC_MONITOR_TEXT),
        }
    }
}

pub const MIC_TEST_TEXT: &str = "Fale normalmente: a barra precisa passar da marca para a sua voz ir. Se não passar, puxe a sensibilidade para a direita.";
pub const MIC_MONITOR_TEXT: &str = "Toca o seu microfone no fone, para você ouvir como a sua voz está saindo.";

/// Um microfone ou saída de som da lista (o id do Windows e o nome).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Um encoder da lista (o nome no FFmpeg e o texto).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderChoice {
    pub ffmpeg_name: Option<String>,
    pub label: String,
}

/// O estado da janela de Configurações: o que está aberto e o rascunho.
#[derive(Clone, Debug, Default)]
pub struct SettingsView {
    pub open: bool,
    pub nav: Nav,
    pub draft: AppSettings,
    pub name: String,
    pub pin: String,
    pub bitrate: String,
    pub saved_text: String,
    pub encoders: Vec<EncoderChoice>,
    /// "Feita em …" da configuração automática.
    pub auto_result: String,
    /// A detecção está rodando.
    pub auto_busy: bool,
    pub mic: MicView,
    /// O nome do PC, usado quando o nome fica vazio.
    pub machine_name: String,
    /// "Abrir o ScreenFlow junto com o Windows": vem do registro, não do `settings.json`.
    pub start_with_windows: bool,
    pub microphones: Vec<Device>,
    pub speakers: Vec<Device>,
    /// O botão da tecla de apertar para falar está esperando a tecla.
    pub capturing_key: bool,
    /// (2.1.2) Qual atalho do controle está esperando as teclas (0 menu, 1 sair, 2 jogo).
    pub capturing_shortcut: Option<usize>,
    pub archive_on: bool,
    /// O texto e a cor da bolinha.
    pub archive_status: (String, &'static str),
    pub archive_path: Option<String>,
    /// A pasta foi escolhida (não é a do Google Drive).
    pub archive_custom: bool,
    pub private_room: PrivateRoomView,
    /// "Só participa quem eu aprovar" para a sala que ainda vai ser criada.
    pub private_approved_only: bool,
    pub private_invite: String,
    // A aba Servidor: os campos de texto e o que se sabe agora.
    pub server_address: String,
    pub server_password: String,
    pub hosted_name: String,
    pub hosted_password: String,
    /// "Como está": o texto e a cor da bolinha.
    pub server_status: (String, &'static str),
    /// As redes deste PC (o nome da rede e o endereço).
    pub addresses: Vec<(String, String)>,
    /// O que passa pelo servidor deste PC agora (nada: ele não está rodando aqui).
    pub hosted: Option<String>,
    pub tailscale: VpnCard,
    pub radmin: VpnCard,
    // A aba Rede: as portas e os números como texto (o que a pessoa digitou).
    pub ports: [String; 4],
    pub upload: String,
    pub max_viewers: String,
    pub network_note: String,
    /// O firewall: `None` enquanto não foi conferido.
    pub firewall_ok: Option<bool>,
    pub firewall_busy: bool,
    pub diagnostics: String,
    /// A tela "Atualizações" (o app preenche a cada quadro com ela aberta).
    pub updates: UpdatesView,
    pub monitor: MonitorView,
    pub overview: OverviewView,
}

impl SettingsView {
    /// Abre com uma cópia das configurações atuais (`LoadAsync`).
    pub fn open_with(&mut self, current: &AppSettings, nav: Nav, machine_name: &str) {
        self.open = true;
        self.nav = nav;
        self.draft = current.clone();
        self.name = current.device_name.clone();
        self.pin = current.pin.clone().unwrap_or_default();
        self.bitrate = bitrate_text(current.bitrate_kbps);
        self.saved_text.clear();
        self.machine_name = machine_name.to_string();
        if self.encoders.is_empty() {
            self.encoders.push(EncoderChoice { ffmpeg_name: None, label: "Automático (o melhor disponível)".into() });
        }
        self.auto_result = auto_result(current);
        self.server_address = current.server_address.clone().unwrap_or_default();
        self.server_password = current.server_password.clone().unwrap_or_default();
        self.hosted_name = current.hosted_server_name.clone().unwrap_or_default();
        self.hosted_password = current.hosted_server_password.clone().unwrap_or_default();
        self.ports = [current.media_port, current.control_port, current.discovery_port, current.file_port].map(|p| p.to_string());
        self.upload = if current.upload_mbps > 0.0 { format!("{:.0}", current.upload_mbps) } else { String::new() };
        self.max_viewers = current.max_viewers.to_string();
        self.draft.preferred_network = Some(preference::clean(current.preferred_network.as_deref()).to_string());
        self.server_status = ("Sem servidor: a sala e as transmissões vão direto de um PC para o outro.".into(), "TextSubtle");
        self.diagnostics = "Carregando…".into();
        self.firewall_ok = None;
        self.set_networks(&[]);
        self.capturing_key = false;
        self.capturing_shortcut = None;
        self.archive_status = ("Desligado. As conversas ficam só enquanto o ScreenFlow está aberto.".into(), "TextSubtle");
    }

    /// As redes ligadas deste PC: a lista de "Como está", a nota da rede preferida e o Radmin VPN ligado.
    pub fn set_networks(&mut self, up: &[LocalNetworkAddress]) {
        self.addresses = up.iter().map(|a| (a.label().to_string(), a.address.to_string())).collect();
        self.network_note = network_note(self.draft.preferred_network.as_deref(), up);
    }

    /// Confere e monta as configurações a gravar (`SaveAsync`): o PIN precisa de 4 caracteres ou ficar vazio, a bitrate
    /// aceita vírgula ou ponto e vazio é automático, e o nome vazio volta a ser o nome do PC.
    pub fn build(&self) -> Result<AppSettings, String> {
        let pin = self.pin.trim();
        if (1..4).contains(&pin.chars().count()) {
            return Err("O PIN precisa ter pelo menos 4 caracteres (ou fique vazio).".into());
        }
        let mut s = self.draft.clone();
        s.bitrate_kbps = parse_number(&self.bitrate).map_or(0, |mbps| (mbps * 1000.0) as i32);
        let address = self.server_address.trim();
        if s.server_role == ServerRole::Join && local_networks::try_split_host_port(Some(address), DEFAULT_SERVER_CONTROL_PORT).is_none() {
            return Err(if address.is_empty() {
                "Coloque o endereço do servidor (o IP dele no Tailscale ou no Radmin VPN, ou o nome do PC no Tailscale).".into()
            } else {
                format!("O endereço \"{address}\" não parece um endereço de servidor. Use o IP (100.x do Tailscale ou 26.x do Radmin) ou o nome do PC no Tailscale.")
            });
        }
        s.server_address = (!address.is_empty()).then(|| address.to_string());
        s.server_password = (!self.server_password.is_empty()).then(|| self.server_password.clone());
        let hosted = self.hosted_name.trim();
        s.hosted_server_name = (!hosted.is_empty()).then(|| hosted.to_string());
        s.hosted_server_password = (!self.hosted_password.is_empty()).then(|| self.hosted_password.clone());
        let port = |text: &str, old: i32| text.trim().parse::<i32>().unwrap_or(old);
        s.media_port = port(&self.ports[0], s.media_port);
        s.control_port = port(&self.ports[1], s.control_port);
        s.discovery_port = port(&self.ports[2], s.discovery_port);
        s.file_port = port(&self.ports[3], s.file_port);
        s.upload_mbps = parse_number(&self.upload).unwrap_or(0.0);
        s.max_viewers = port(&self.max_viewers, s.max_viewers);
        s.preferred_network = Some(preference::clean(s.preferred_network.as_deref()).to_string());
        let name = self.name.trim();
        s.device_name = if name.is_empty() { self.machine_name.clone() } else { name.to_string() };
        s.pin = (!pin.is_empty()).then(|| pin.to_string());
        Ok(s)
    }
}

/// Passa para `settings` só o que esta página edita com "Salvar alterações": o que mudou por fora com ela aberta (a chave
/// da sala privada, os canais, o tema, o mixer…) continua como está.
pub fn merge(edited: AppSettings, settings: &mut AppSettings) {
    macro_rules! copy {
        ($($field:ident),* $(,)?) => { $(settings.$field = edited.$field;)* };
    }
    copy!(
        adaptive_quality, approve_each_viewer, audio_bitrate_kbps, bitrate_kbps, camera_fps, camera_resolution, control_exit_shortcut,
        control_game_shortcut, control_menu_shortcut, control_port, device_name,
        discovery_port, fec_group_size, file_port, fps, gpu_video_renderer, hosted_server_name, hosted_server_password, keep_stream_volume,
        live_overlay, max_viewers, media_port, message_sounds, mic_gain_db, microphone_id, minimize_to_tray, run_as_admin, music_bitrate_kbps,
        notification_speaker_id, pin, player_in_own_window, preferred_encoder, preferred_network, push_to_talk, push_to_talk_key, resolution,
        separate_app_audio, server_address, server_password, server_role, show_stats_overlay, show_window_when_session_ends, speaker_id,
        sticker_animate, sticker_auto_play_sound, sticker_max_audio_seconds, sticker_max_kb, sticker_max_seconds, stream_speaker_id,
        system_media_controls, transmit_via_server, upload_mbps, voice_auto_gain, voice_leveler, voice_noise_suppression, voice_sensitivity,
        voice_sounds,
    );
}

/// O texto da configuração automática (`AutoResult`).
pub fn auto_result(s: &AppSettings) -> String {
    match &s.last_auto_config {
        Some(when) => {
            let Some(local) = chrono::DateTime::from_timestamp_millis(when.to_unix_ms()).map(|d| d.with_timezone(&chrono::Local)) else {
                return "Detecta a GPU, os codecs, o monitor e a rede e escolhe a melhor qualidade para este PC.".into();
            };
            format!(
                "Feita em {}: {} a {} FPS, encoder {}.",
                local.format("%d/%m/%Y às %H:%M"),
                s.resolution,
                s.fps,
                s.preferred_encoder.as_deref().unwrap_or("automático")
            )
        }
        None => "Detecta a GPU, os codecs, o monitor e a rede e escolhe a melhor qualidade para este PC.".into(),
    }
}

/// A nota embaixo da rede preferida (`UpdateNetworkPreferenceNote`), com as redes ligadas deste PC.
pub fn network_note(preference_value: Option<&str>, up: &[LocalNetworkAddress]) -> String {
    let Some(chosen) = preference::pick(preference_value, up, |a| a.kind) else {
        return "Nenhuma rede ligada foi encontrada agora. Ligue o Radmin VPN ou o Tailscale (ou conecte na rede local).".into();
    };
    let found = up.iter().take(4).map(|a| format!("{} ({})", a.label(), a.address)).collect::<Vec<_>>().join(", ");
    match preference::kind_of(preference_value) {
        Some(kind) if chosen.kind != kind => format!(
            "{} não está ligada agora, então vale a automática: {} ({}). Ligadas: {found}.",
            preference::label(preference_value),
            chosen.label(),
            chosen.address
        ),
        _ => format!("Em uso: {} ({}). Ligadas neste PC: {found}. Quem assiste tenta todas as suas redes e fica com a primeira que conectar.", chosen.label(), chosen.address),
    }
}

/// O texto da sensibilidade do microfone (`UpdateVoiceLabels`).
pub fn sensitivity_text(value: f64) -> &'static str {
    match value {
        v if v < 0.25 => "Só voz alta",
        v if v < 0.5 => "Baixa",
        v if v < 0.75 => "Média",
        v if v < 0.9 => "Alta",
        _ => "Capta tudo",
    }
}

/// O texto do volume do microfone em dB.
pub fn gain_text(db: f64) -> String {
    if db.abs() < 0.5 {
        "Normal (0 dB)".into()
    } else if db > 0.0 {
        format!("+{db:.0} dB")
    } else {
        format!("{db:.0} dB")
    }
}

/// Onde fica a marca do medidor (0 a 1): a voz vai quando passa de -30 dB menos até 30 dB pela sensibilidade.
pub fn threshold_fraction(sensitivity: f64) -> f64 {
    let threshold = -30.0 - sensitivity.clamp(0.0, 1.0) * 30.0;
    ((threshold + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// O nome da tecla como aparece no botão (`PushToTalkKeyWatcher.Describe`).
pub fn describe_key(key: &str) -> String {
    match key {
        "XButton1" => "Botão lateral 1 do mouse".into(),
        "XButton2" => "Botão lateral 2 do mouse".into(),
        other => other.into(),
    }
}

/// A tecla do egui com o nome do enum `Key` do WPF que a 1.8.5 guarda (`F8`, `A`, `D1`, `Space`…). Só as que o egui
/// reconhece; as outras ficam como estavam.
pub fn wpf_key_name(key: egui::Key) -> Option<String> {
    use egui::Key as K;
    let name = key.name();
    Some(match key {
        K::Space => "Space".into(),
        K::Tab => "Tab".into(),
        K::Insert => "Insert".into(),
        K::Delete => "Delete".into(),
        K::Home => "Home".into(),
        K::End => "End".into(),
        K::PageUp => "PageUp".into(),
        K::PageDown => "Next".into(),
        K::Backspace => "Back".into(),
        K::Enter => "Return".into(),
        K::ArrowUp => "Up".into(),
        K::ArrowDown => "Down".into(),
        K::ArrowLeft => "Left".into(),
        K::ArrowRight => "Right".into(),
        _ if name.len() == 1 && name.chars().all(|c| c.is_ascii_uppercase()) => name.into(),
        _ if name.len() == 1 && name.chars().all(|c| c.is_ascii_digit()) => format!("D{name}"),
        _ if name.starts_with('F') && name[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => name.into(),
        _ => return None,
    })
}

/// A bitrate em Mbps como aparece no campo ("0.#" na cultura do PC: vírgula em pt-BR); vazio no automático.
pub fn bitrate_text(kbps: i32) -> String {
    if kbps <= 0 {
        return String::new();
    }
    let mbps = kbps as f64 / 1000.0;
    let rounded = (mbps * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{}", rounded as i64) } else { format!("{rounded:.1}").replace('.', ",") }
}

/// O número digitado (vírgula ou ponto), só se for maior que zero (`TryNumber`).
pub fn parse_number(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// O texto da qualidade da festa de música (`OverviewPage.MusicLabel`).
pub fn music_label(kbps: i32) -> String {
    match kbps {
        k if k >= 320 => "320 kbps · máxima".into(),
        k if k >= 256 => "256 kbps · excelente".into(),
        k if k >= 192 => "192 kbps · muito boa".into(),
        k => format!("{k} kbps · boa"),
    }
}

/// As qualidades da câmera (`OverviewPage.CameraQualities`).
pub const CAMERA_QUALITIES: [(&str, i32, &str); 5] =
    [("720p", 30, "720p · 30 FPS"), ("1080p", 30, "1080p · 30 FPS"), ("1080p", 60, "1080p · 60 FPS"), ("1440p", 30, "1440p · 30 FPS"), ("2160p", 30, "4K · 30 FPS")];

const FEC_GROUPS: [i32; 6] = [0, 4, 6, 8, 10, 16];
const AUDIO_BITRATES: [i32; 5] = [96, 128, 160, 192, 256];

/// As imagens da página (a aurora dos cartões do topo e a logo).
#[derive(Default)]
pub struct Images {
    aurora: Option<TextureHandle>,
    logos: Logos,
}

impl Images {
    fn aurora(&mut self, ctx: &egui::Context) -> &TextureHandle {
        self.aurora.get_or_insert_with(|| {
            let decoded = image::load_from_memory(include_bytes!("../../assets/aurora.jpg")).map(|i| i.to_rgba8());
            let image = match decoded {
                Ok(rgba) => egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()),
                Err(_) => egui::ColorImage::filled([1, 1], Color32::from_rgb(0x09, 0x11, 0x27)),
            };
            ctx.load_texture("aurora", image, egui::TextureOptions::LINEAR)
        })
    }

    /// O fundo de um cartão de destaque: a aurora (`UniformToFill`, presa à direita e em cima ou no meio), o degradê da
    /// festa por cima com a opacidade `tint`, o véu escuro e a borda clara.
    pub fn hero(&mut self, ui: &Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, tint: f32, top: bool) {
        let texture = self.aurora(ui.ctx());
        let [iw, ih] = texture.resolution();
        let scale = (rect.width() / iw as f32).max(rect.height() / ih as f32);
        let (vw, vh) = (rect.width() / scale / iw as f32, rect.height() / scale / ih as f32);
        let v = if top { 0.0 } else { 0.5 - vh / 2.0 };
        let uv = Rect::from_min_max(pos2(1.0 - vw, v), pos2(1.0, v + vh));
        ui.painter().add(Shape::Rect(RectShape::filled(rect, tokens::RADIUS_XL, Color32::WHITE).with_texture(texture.id(), uv)));
        if tint > 0.0 {
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(tint);
            gradients.fill(&painter, theme, "PartyGradient", rect, tokens::RADIUS_XL);
        }
        gradients.fill(ui.painter(), theme, "HeroScrim", rect, tokens::RADIUS_XL);
        ui.painter().rect_stroke(rect, tokens::RADIUS_XL, Stroke::new(1.0, Color32::from_white_alpha(0x26)), egui::StrokeKind::Inside);
    }

    /// A logo do ScreenFlow (`BrandLogo`) na caixa.
    pub fn logo(&mut self, painter: &egui::Painter, rect: Rect, body: Color32, play: Color32) {
        self.logos.paint(painter, rect, body, play);
    }
}

/// Desenha a janela por cima de tudo, na caixa da janela inteira.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &mut SettingsView) -> Vec<SettingsAction> {
    let screen = ui.max_rect();
    let style = ui.style().clone();
    // Uma área própria: só assim o egui sabe que o ponteiro está nela, e a roda do mouse rola o que está aqui dentro (e
    // não a página de trás).
    let area = egui::Area::new(egui::Id::unique("configuracoes")).order(egui::Order::Middle).fade_in(false).fixed_pos(screen.min).default_size(screen.size());
    area.show(ui.ctx(), |ui| {
        ui.set_style(style);
        ui.set_clip_rect(screen);
        ui.expand_to_include_rect(screen);
        let mut inner = ui.new_child(UiBuilder::new().max_rect(screen));
        window(&mut inner, screen, theme, gradients, images, view)
    })
    .inner
}

fn window(ui: &mut Ui, screen: Rect, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &mut SettingsView) -> Vec<SettingsAction> {
    let mut actions = Vec::new();
    // O fundo escurecido: clicar nele fecha.
    ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(0xA6));
    let backdrop = ui.interact(screen, ui.scope_id().with("fundo"), Sense::click());

    // O cartão: 48/56/48/40 de margem, no máximo 1120 × 820, centralizado.
    let area = Rect::from_min_max(screen.min + vec2(48.0, 56.0), screen.max - vec2(48.0, 40.0));
    let size = vec2(area.width().min(1120.0), area.height().min(820.0));
    let card = Rect::from_center_size(area.center(), size);
    ui.painter().add(Shape::Rect(RectShape::filled(card.translate(vec2(0.0, 10.0)), 12.0, Color32::from_black_alpha(128)).with_blur_width(40.0)));
    ui.painter().rect_filled(card, 12.0, solid(theme, "Background"));
    let blocker = ui.interact(card, ui.scope_id().with("cartao"), Sense::click());
    if backdrop.clicked() && !blocker.contains_pointer() {
        actions.push(SettingsAction::Close);
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        actions.push(SettingsAction::Close);
    }

    // O que vai dentro começa depois da borda de 1.
    let inside = card.shrink(1.0);
    let nav = Rect::from_min_size(inside.min, vec2(210.0, inside.height()));
    ui.painter().rect_filled(nav, egui::CornerRadius { nw: 11, sw: 11, ne: 0, se: 0 }, solid(theme, "PanelGlass"));
    ui.painter().rect_filled(Rect::from_min_max(pos2(nav.max.x - 1.0, nav.min.y), nav.max), 0.0, solid(theme, "Divider"));
    ui.scope_builder(UiBuilder::new().max_rect(nav), |ui| {
        ui.set_clip_rect(nav);
        widgets::scroll(ui, "itens").show(ui, |ui| nav_list(ui, theme, nav, view, &mut actions));
    });

    let content = Rect::from_min_max(pos2(nav.max.x, inside.min.y), inside.max);
    ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
        ui.set_clip_rect(content);
        widgets::scroll(ui, ("pagina", view.nav as u8)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let width = (content.width() - 80.0).min(tokens::CONTENT_MAX_WIDTH);
            let left = content.min.x + (content.width() - width) / 2.0;
            ui.add_space(8.0);
            let (row, _) = ui.allocate_exact_size(vec2(content.width(), 0.0), Sense::hover());
            let mut page = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(left, row.min.y), vec2(width, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)));
            page.spacing_mut().item_spacing = egui::Vec2::ZERO;
            page.set_width(width);
            match view.nav.tab() {
                Some(tab) => settings_page(&mut page, theme, gradients, images, view, tab, &mut actions),
                None if view.nav == Nav::Updates => actions.extend(updates::page(&mut page, theme, gradients, images, &view.updates).into_iter().map(SettingsAction::Updates)),
                None if view.nav == Nav::Monitor => actions.extend(monitor::page(&mut page, theme, gradients, &mut view.monitor)),
                None if view.nav == Nav::Overview => actions.extend(overview::page(&mut page, theme, gradients, images, &mut view.overview)),
                None => {}
            }
            page.add_space(40.0);
            let used = page.min_rect().height();
            ui.allocate_exact_size(vec2(content.width(), used), Sense::hover());
        });
    });
    // A borda por cima do conteúdo.
    ui.painter().rect_stroke(card, 12.0, Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
    actions
}

/// A lista da esquerda: os itens, "MAIS" e o botão de fechar (rola quando a janela é baixa).
fn nav_list(ui: &mut Ui, theme: &Theme, rect: Rect, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    let count = (NAV_MAIN.len() + NAV_MORE.len()) as f32;
    let height = 14.0 + count * 32.0 + 14.0 + 14.0 + 4.0 + 16.0 + 34.0 + 14.0;
    let (area, _) = ui.allocate_exact_size(vec2(rect.width(), height), Sense::hover());
    let left = rect.min.x + 10.0;
    let width = rect.width() - 20.0 - 1.0;
    let mut y = area.min.y + 14.0;
    let mut item = |ui: &mut Ui, y: &mut f32, nav: Nav, label: &str| {
        let r = Rect::from_min_size(pos2(left, *y + 1.0), vec2(width, 30.0));
        let response = widgets::hit(ui, r);
        let checked = view.nav == nav;
        if checked {
            ui.painter().rect_filled(r, 6.0, solid(theme, "SurfaceRaised"));
        } else if response.hovered() {
            ui.painter().rect_filled(r, 6.0, solid(theme, "SurfaceHover"));
        }
        let ink = if checked || response.hovered() { "Text" } else { "TextMuted" };
        widgets::text(ui, pos2(r.min.x + 10.0, r.center().y), Align2::LEFT_CENTER, label, font(13.5, Weight::Regular), solid(theme, ink));
        if response.clicked() {
            match nav {
                Nav::Notifications | Nav::Privacy => actions.push(SettingsAction::OpenPresence),
                Nav::Transmit => actions.push(SettingsAction::OpenTransmit),
                _ => view.nav = nav,
            }
        }
        *y += 32.0;
    };
    for (nav, label) in NAV_MAIN {
        item(ui, &mut y, nav, label);
    }
    y += 14.0;
    widgets::text(ui, pos2(left + 10.0, y), Align2::LEFT_TOP, "MAIS", font(11.0, Weight::SemiBold), solid(theme, "TextSubtle"));
    y += 14.0 + 4.0;
    for (nav, label) in NAV_MORE {
        item(ui, &mut y, nav, label);
    }
    y += 16.0;
    let close = Rect::from_min_size(pos2(left, y), vec2(width, 34.0));
    if widgets::button(ui, theme, close, "Fechar", 14.0).hint("Fechar (Esc)").clicked() {
        actions.push(SettingsAction::Close);
    }
}

/// As telas da lista que ainda não foram passadas para a versão em Rust (a Rede privada): dizem isso em vez de fingir que funcionam.
fn settings_page(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &mut SettingsView, tab: Tab, actions: &mut Vec<SettingsAction>) {
    // O título e o botão de salvar (`Margin="0,22,0,6"`).
    ui.add_space(22.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    widgets::text(ui, pos2(row.min.x, row.center().y), Align2::LEFT_CENTER, "Configurações", font(tokens::FONT_SIZE_PAGE, Weight::Display), solid(theme, "Text"));
    let label = "Salvar alterações";
    let w = widgets::text_width(ui, label, font(14.0, Weight::SemiBold)) + 14.0 + 10.0 + 22.0 * 2.0;
    let save = Rect::from_min_size(pos2(row.max.x - w, row.min.y), vec2(w, 44.0));
    if widgets::primary_button(ui, theme, gradients, save, "", 14.0).clicked() {
        match view.build() {
            Ok(settings) => {
                view.saved_text = String::new();
                actions.push(SettingsAction::Save(Box::new(settings)));
            }
            Err(problem) => {
                // O endereço do servidor errado leva para a aba dele, como na 1.8.5.
                if !problem.starts_with("O PIN") {
                    view.nav = Nav::Server;
                }
                actions.push(SettingsAction::Warning(problem));
            }
        }
    }
    let ink = solid(theme, "OnAccent");
    ui.painter().label(pos2(save.min.x + 22.0, save.center().y), Align2::LEFT_CENTER, "\u{E74E}", icon(14.0), ink);
    ui.painter().label(pos2(save.min.x + 22.0 + 14.0 + 10.0, save.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::SemiBold), ink);
    if !view.saved_text.is_empty() {
        widgets::text(ui, pos2(save.min.x - 14.0, save.center().y), Align2::RIGHT_CENTER, &view.saved_text, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
    }
    ui.add_space(6.0);

    let stacked = ui.available_width() + 80.0 < 1000.0;
    match tab {
        Tab::General => {
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    profile_card(ui, theme, gradients, view, actions)
                } else {
                    appearance_card(ui, theme, gradients, view, actions)
                }
            });
        }
        Tab::Stream => {
            auto_card(ui, theme, gradients, images, view, actions);
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    video_card(ui, theme, gradients, view);
                } else {
                    camera_card(ui, theme, gradients, view);
                    access_card(ui, theme, gradients, view);
                }
            });
        }
        Tab::Player => {
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    player_card(ui, theme, gradients, view);
                } else {
                    shortcuts_card(ui, theme);
                    control_shortcuts_card(ui, theme, view);
                }
            });
        }
        Tab::Voice => {
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    voice_card(ui, theme, gradients, view, actions);
                    sticker_card(ui, theme, gradients, view);
                } else {
                    mixer_card(ui, theme, gradients, view, actions);
                    archive_card(ui, theme, gradients, view, actions);
                    private_room_card(ui, theme, gradients, view, actions);
                }
            });
        }
        Tab::Server => {
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    server_card(ui, theme, gradients, view);
                } else {
                    server_status_card(ui, theme, view, actions);
                    network_app_card(ui, theme, gradients, (Tile::Violet, "\u{E968}", "Tailscale", "Junta os PCs numa rede só, até pela internet, sem abrir portas no roteador. Cada pessoa entra na própria conta."), &view.tailscale, true, actions);
                    network_app_card(ui, theme, gradients, (Tile::Amber, "\u{E701}", "Radmin VPN", "A reserva: o chat e as transmissões vão pelo Tailscale e só usam o Radmin VPN quando o Tailscale não está ligado."), &view.radmin, false, actions);
                }
            });
        }
        Tab::Network => {
            columns(ui, stacked, |ui, column| {
                if column == 0 {
                    network_card(ui, theme, view, actions);
                } else {
                    diagnostics_card(ui, theme, view, actions);
                }
            });
        }
    }
}

/// Duas colunas com 22 entre elas, ou uma embaixo da outra quando a página é estreita (`ResponsiveGrid`, abaixo de 1000).
/// `body` recebe o número da coluna (0 ou 1).
fn columns(ui: &mut Ui, stacked: bool, mut body: impl FnMut(&mut Ui, usize)) {
    let width = ui.available_width();
    if stacked {
        body(ui, 0);
        body(ui, 1);
        return;
    }
    let column = (width - 22.0) / 2.0;
    let top = ui.cursor().min;
    let mut heights = [0.0_f32; 2];
    for (i, height) in heights.iter_mut().enumerate() {
        let x = top.x + i as f32 * (column + 22.0);
        let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, top.y), vec2(column, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)));
        child.spacing_mut().item_spacing = egui::Vec2::ZERO;
        child.set_width(column);
        body(&mut child, i);
        *height = child.min_rect().height();
    }
    ui.allocate_exact_size(vec2(width, heights[0].max(heights[1])), Sense::hover());
}

// ───────────────────────── Geral ─────────────────────────

fn profile_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Cyan, "\u{E77B}", "Seu perfil", "Como você aparece na sala, na voz e para quem assiste.");
        let top = ui.cursor().min;
        let width = ui.available_width();
        let face = Rect::from_min_size(top + vec2(0.0, 2.0), vec2(84.0, 84.0));
        let photo = gradients.photo("eu");
        avatar::paint(ui.painter(), gradients, face, &Avatar { name: &view.name, palette: 0, photo, font_size: 32.0 });
        let x = face.max.x + 18.0;
        let mut column = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, top.y), vec2(width - 102.0, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)));
        column.spacing_mut().item_spacing = egui::Vec2::ZERO;
        form::label(&mut column, theme, "Seu nome");
        let mut name = view.name.chars().take(40).collect::<String>();
        form::text_field(&mut column, theme, &mut name, "Como quer ser chamado", 6.0);
        view.name = name;
        form::caption(&mut column, theme, "Aparece para todo mundo da rede no lugar do nome do PC. Vale quando você salvar.", 12.0);
        let (row, _) = column.allocate_exact_size(vec2(column.available_width(), 34.0), Sense::hover());
        let choose_w = widgets::text_width(&column, "Escolher foto", font(14.0, Weight::SemiBold)) + 14.0 + 8.0 + 28.0;
        let choose = Rect::from_min_size(row.min, vec2(choose_w, 34.0));
        if widgets::button(&mut column, theme, choose, "", 14.0).clicked() {
            actions.push(SettingsAction::ChoosePhoto);
        }
        let ink = solid(theme, "Text");
        column.painter().label(pos2(choose.min.x + 14.0, choose.center().y), Align2::LEFT_CENTER, "\u{EB9F}", icon(14.0), ink);
        column.painter().label(pos2(choose.min.x + 14.0 + 14.0 + 8.0, choose.center().y), Align2::LEFT_CENTER, "Escolher foto", font(14.0, Weight::SemiBold), ink);
        let remove_w = widgets::button_width(&column, "Tirar a foto", 14.0, 12.0);
        let remove = Rect::from_min_size(pos2(choose.max.x + 8.0, row.min.y), vec2(remove_w, 34.0));
        if widgets::ghost_button(&mut column, theme, remove, "Tirar a foto", 14.0).clicked() {
            actions.push(SettingsAction::RemovePhoto);
        }
        let used = column.min_rect().height().max(86.0);
        ui.allocate_exact_size(vec2(width, used), Sense::hover());
    });
}

fn color_english(name: &str) -> &str {
    match name {
        "Menta" => "Mint",
        "Ciano" => "Cyan",
        "Azul" => "Blue",
        "Violeta" => "Violet",
        "Roxo" => "Purple",
        "Rosa" => "Pink",
        "Vermelho" => "Red",
        "Laranja" => "Orange",
        "Amarelo" => "Yellow",
        "Verde" => "Green",
        other => other,
    }
}

fn appearance_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Violet, "\u{E790}", "Aparência e janela", "O tema, a cor e o que acontece ao fechar a janela.");
        form::label(ui, theme, "Idioma / Language");
        let languages = ["Português (Brasil)".to_string(), "English".to_string()];
        if let Some(picked) = form::combo(ui, theme, "idioma", usize::from(view.draft.english), &languages) {
            view.draft.english = picked == 1;
            actions.push(SettingsAction::Language(picked == 1));
        }
        ui.add_space(form::FIELD_GAP);
        form::label(ui, theme, "Tema");
        let modes = ["Escuro".to_string(), "Claro".to_string()];
        let current = if view.draft.theme == 1 { 1 } else { 0 };
        if let Some(picked) = form::combo(ui, theme, "tema", current, &modes) {
            view.draft.theme = picked as i32;
            actions.push(SettingsAction::Appearance { light: picked == 1, color: view.draft.color_theme.clone() });
        }
        ui.add_space(form::FIELD_GAP);
        // "Cor" e o nome da cor escolhida à direita.
        let chosen = color_themes::resolve(view.draft.color_theme.as_deref());
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
        widgets::text(ui, row.min, Align2::LEFT_TOP, "Cor", font(13.0, Weight::SemiBold), solid(theme, "Text"));
        // Só aqui: fora desta tela, "Rosa" ou "Azul" podem ser o nome de alguém.
        let name = if crate::i18n::english() { color_english(chosen.name) } else { chosen.name };
        let color_name = if chosen.id == color_themes::DEFAULT.id { format!("{name} (a de sempre)") } else { name.to_string() };
        widgets::text(ui, pos2(row.max.x, row.max.y), Align2::RIGHT_BOTTOM, &color_name, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"));
        ui.add_space(7.0);
        // Duas fileiras de 5 bolinhas de 40 (6 entre elas), com o ✓ na escolhida.
        let (grid, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0 * 46.0 + 4.0), Sense::hover());
        for (i, option) in color_themes::ALL.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(grid.min.x - 5.0 + (i % 5) as f32 * 46.0, grid.min.y + (i / 5) as f32 * 46.0), vec2(40.0, 40.0));
            let tip = if option.id == color_themes::DEFAULT.id { format!("{} (a de sempre)", option.name) } else { option.name.to_string() };
            let response = widgets::hit(ui, cell).hint(tip);
            let checked = option.id == chosen.id;
            let ring = if checked {
                1.0
            } else if response.hovered() {
                0.35
            } else {
                0.0
            };
            if ring > 0.0 {
                ui.painter().circle_stroke(cell.center(), 19.0, Stroke::new(2.0, solid(theme, "Text").gamma_multiply(ring)));
            }
            ui.painter().circle_filled(cell.center(), 15.0, color(option.accent));
            if checked {
                let dark = color_themes::contrast(option.accent, 0xFF0B1224) >= color_themes::contrast(option.accent, 0xFFFFFFFF);
                let ink = if dark { Color32::from_rgb(0x0B, 0x12, 0x24) } else { Color32::WHITE };
                ui.painter().label(cell.center(), Align2::CENTER_CENTER, widgets::glyph::CHECK, icon(13.0), ink);
            }
            if response.clicked() && !checked {
                view.draft.color_theme = (option.id != color_themes::DEFAULT.id).then(|| option.id.to_string());
                actions.push(SettingsAction::Appearance { light: view.draft.theme == 1, color: view.draft.color_theme.clone() });
            }
        }
        form::caption(ui, theme, "O tema e a cor valem na hora e só neste PC: cada pessoa escolhe os seus.", 16.0);
        form::switch(ui, theme, gradients, &mut view.start_with_windows, "Abrir o ScreenFlow junto com o Windows quando ligar o PC (ele começa escondido na bandeja, perto do relógio)", 14.0);
        let d = &mut view.draft;
        form::switch(ui, theme, gradients, &mut d.run_as_admin, "Abrir sempre como administrador: o controle remoto alcança também as janelas de administrador. O Windows pede permissão a cada abertura e arrastar arquivos para o chat deixa de funcionar (o botão de anexar continua). Vale na próxima vez que abrir", 14.0);
        form::switch(ui, theme, gradients, &mut d.minimize_to_tray, "Fechar (X) leva o ScreenFlow para a bandeja, perto do relógio (a transmissão, a voz e o chat continuam). Minimizar deixa na barra de tarefas", 14.0);
        form::switch(ui, theme, gradients, &mut d.show_window_when_session_ends, "Abrir o ScreenFlow de novo quando a transmissão acabar ou o player fechar (se ele estiver na bandeja)", 14.0);
        form::switch(ui, theme, gradients, &mut d.player_in_own_window, "Abrir as transmissões numa janela separada. Desligado, elas aparecem dentro da chamada, no quadro de quem transmite (o botão do player também abre numa janela)", 14.0);
        form::switch(ui, theme, gradients, &mut d.live_overlay, "Mostrar \"AO VIVO\" e as fotos de quem assiste, quase transparentes, por cima da tela que eu transmito (não aparece na transmissão)", 0.0);
    });
}

// ───────────────────────── Transmissão ─────────────────────────

fn auto_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &SettingsView, actions: &mut Vec<SettingsAction>) {
    let width = ui.available_width();
    let label = "Detectar e configurar de novo";
    let button_w = widgets::text_width(ui, label, font(14.0, Weight::SemiBold)) + 14.0 + 10.0 + 44.0;
    let title = "Configuração automática";
    let beside = width - 56.0 - 44.0 - 18.0 - 20.0 - button_w;
    // Janela estreita: o botão vai para baixo do texto, para o título não sair cortado.
    let stacked = beside < widgets::text_width(ui, title, font(20.0, Weight::DisplayBold));
    let text_w = if stacked { width - 56.0 - 44.0 - 18.0 } else { beside };
    let below = if stacked { 46.0 + 14.0 } else { 0.0 };
    let result = widgets::Lines::new(ui, &view.auto_result, widgets::Wrap::left(text_w.max(40.0), font(13.5, Weight::Regular), Color32::from_rgb(0xC8, 0xD3, 0xEC), 20.0));
    let text_h = 25.0 + 4.0 + result.height();
    let height = text_h.max(46.0) + 44.0 + below;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    images.hero(ui, theme, gradients, rect, 0.0, false);
    let inner = rect.shrink2(vec2(28.0, 22.0));
    let middle = inner.center().y - below / 2.0;
    let tile = Rect::from_min_size(pos2(inner.min.x, middle - 22.0), vec2(44.0, 44.0));
    ui.painter().rect(tile, 12.0, Color32::from_rgba_unmultiplied(0x2E, 0xE6, 0xA6, 0x26), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x2E, 0xE6, 0xA6, 0x55)), egui::StrokeKind::Inside);
    ui.painter().label(tile.center(), Align2::CENTER_CENTER, "\u{E9F5}", icon(19.0), Color32::from_rgb(0x5D, 0xF5, 0xC2));
    let x = tile.max.x + 18.0;
    let top = middle - text_h / 2.0;
    widgets::text_trimmed(ui, pos2(x, top), title, font(20.0, Weight::DisplayBold), Color32::WHITE, text_w.max(40.0));
    result.paint(ui.painter(), pos2(x, top + 25.0 + 4.0));
    let corner = if stacked { pos2(x, inner.max.y - 46.0) } else { pos2(inner.max.x - button_w, inner.center().y - 23.0) };
    let button = Rect::from_min_size(corner, vec2(button_w, 46.0));
    let clicked = ui.add_enabled_ui(!view.auto_busy, |ui| widgets::primary_button(ui, theme, gradients, button, "", 14.0).clicked()).inner;
    if clicked {
        actions.push(SettingsAction::AutoConfigure);
    }
    let ink = solid(theme, "OnAccent");
    ui.painter().label(pos2(button.min.x + 22.0, button.center().y), Align2::LEFT_CENTER, "\u{E945}", icon(14.0), ink);
    ui.painter().label(pos2(button.min.x + 22.0 + 14.0 + 10.0, button.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::SemiBold), ink);
    ui.add_space(form::STACK_GAP);
}

fn video_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Accent, "\u{E7F4}", "Transmissão de tela", "Valores iniciais; dá para mudar na hora de transmitir.");
        let d = &mut view.draft;
        let resolutions = Resolution::all();
        let resolution_text: Vec<String> = resolutions.iter().map(|r| format!("{} · {} × {}", r.label, r.width, r.height)).collect();
        let current = Resolution::from_label(Some(&d.resolution));
        let resolution_index = resolutions.iter().position(|r| r.label == current.label).unwrap_or(1);
        let fps_text: Vec<String> = FRAME_RATES.iter().map(|f| format!("{f} FPS")).collect();
        let fps_index = FRAME_RATES.iter().position(|&f| f == d.fps).unwrap_or(1);
        let (a, b) = form::combo_pair(ui, theme, Pair { ratio: 0.6, left: ("Resolução", "resolucao", resolution_index, &resolution_text), right: ("FPS", "fps", fps_index, &fps_text) });
        if let Some(i) = a {
            d.resolution = resolutions[i].label.clone();
        }
        if let Some(i) = b {
            d.fps = FRAME_RATES[i];
        }
        form::label(ui, theme, "Encoder");
        let encoder_text: Vec<String> = view.encoders.iter().map(|e| e.label.clone()).collect();
        let encoder_index = view.encoders.iter().position(|e| e.ffmpeg_name == d.preferred_encoder).unwrap_or(0);
        if let Some(i) = form::combo(ui, theme, "encoder", encoder_index, &encoder_text) {
            d.preferred_encoder = view.encoders[i].ffmpeg_name.clone();
        }
        ui.add_space(form::FIELD_GAP);
        // Bitrate (campo) e FEC (lista), lado a lado.
        let width = ui.available_width();
        let half = (width - 12.0) / 2.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, 23.0 + tokens::CONTROL_HEIGHT), Sense::hover());
        form::labeled_field_at(ui, theme, Rect::from_min_size(row.min, vec2(half, row.height())), "Bitrate por pessoa (Mbps)", &mut view.bitrate, "Automático");
        let fec_text: Vec<String> = FEC_GROUPS.iter().map(|&n| if n == 0 { "Desligada".to_string() } else { format!("1 extra a cada {n}") }).collect();
        let fec_index = FEC_GROUPS.iter().position(|&n| n == d.fec_group_size).unwrap_or(4);
        if let Some(i) = form::labeled_combo_at(ui, theme, Rect::from_min_size(pos2(row.min.x + half + 12.0, row.min.y), vec2(half, row.height())), "Correção de perdas (FEC)", "fec", fec_index, &fec_text) {
            d.fec_group_size = FEC_GROUPS[i];
        }
        ui.add_space(form::FIELD_GAP);
        form::switch(ui, theme, gradients, &mut d.adaptive_quality, "Qualidade adaptativa: baixa a bitrate, depois o FPS e por último a resolução quando a rede não aguenta", form::FIELD_GAP);
    });
}

fn camera_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Pink, "\u{E8D6}", "Câmera, som e festa de música", "Qualidade da webcam e do áudio.");
        let d = &mut view.draft;
        form::label(ui, theme, "Qualidade da câmera");
        let camera_text: Vec<String> = CAMERA_QUALITIES.iter().map(|c| c.2.to_string()).collect();
        let camera_label = Resolution::from_label(Some(&d.camera_resolution)).label;
        let camera_index = CAMERA_QUALITIES.iter().position(|c| c.0 == camera_label && c.1 == d.camera_fps).unwrap_or(1);
        if let Some(i) = form::combo(ui, theme, "camera", camera_index, &camera_text) {
            d.camera_resolution = CAMERA_QUALITIES[i].0.to_string();
            d.camera_fps = CAMERA_QUALITIES[i].1;
        }
        ui.add_space(form::FIELD_GAP);
        let audio_text: Vec<String> = AUDIO_BITRATES.iter().map(|k| format!("{k} kbps")).collect();
        let audio_index = AUDIO_BITRATES.iter().position(|&k| k == d.audio_bitrate_kbps).unwrap_or(1);
        let music_text: Vec<String> = MUSIC_BITRATES.iter().map(|&k| music_label(k)).collect();
        let music_index = MUSIC_BITRATES.iter().position(|&k| k == d.music_bitrate_kbps).unwrap_or(1);
        let (a, b) = form::combo_pair(ui, theme, Pair { ratio: 0.5, left: ("Som na tela e na câmera", "som", audio_index, &audio_text), right: ("Som na festa de música", "musica", music_index, &music_text) });
        if let Some(i) = a {
            d.audio_bitrate_kbps = AUDIO_BITRATES[i];
        }
        if let Some(i) = b {
            d.music_bitrate_kbps = MUSIC_BITRATES[i];
        }
        form::caption(ui, theme, "O som vai sempre no mesmo volume: mexer no volume do Windows só muda o que você ouve, e cada pessoa que assiste controla o próprio volume.", 16.0);
        form::switch(ui, theme, gradients, &mut d.separate_app_audio, "Separar o som por app: a voz da rede e os apps escolhidos ficam fora da transmissão", 6.0);
        form::caption(ui, theme, "Os apps são escolhidos no cartão Som do PC, na tela Transmissão. O som é Opus estéreo 48 kHz e, na festa de música, cada pacote vai duas vezes (cópia de segurança).", 0.0);
    });
}

fn access_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Amber, "\u{E72E}", "Quem pode entrar", "Já vem liberado para quem está na sua rede do Radmin entrar direto.");
        form::label(ui, theme, "PIN padrão (opcional)");
        let mut pin = view.pin.chars().take(32).collect::<String>();
        form::text_field(ui, theme, &mut pin, "Sem PIN", form::FIELD_GAP);
        view.pin = pin;
        form::switch(ui, theme, gradients, &mut view.draft.approve_each_viewer, "Aprovar cada pessoa antes de mostrar a tela", 6.0);
        form::caption(ui, theme, "Desligado, quem está na sua rede entra sem precisar de permissão. Ligue se quiser aceitar uma pessoa de cada vez.", 0.0);
    });
}

// ───────────────────────── Assistir ─────────────────────────

fn player_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Cyan, "\u{E768}", "Player", "Como as transmissões aparecem para você.");
        let d = &mut view.draft;
        form::switch(ui, theme, gradients, &mut d.gpu_video_renderer, "Desenhar o vídeo direto na GPU (mais leve e com menos atraso)", 14.0);
        form::switch(ui, theme, gradients, &mut d.show_stats_overlay, "Mostrar as estatísticas no player (F3)", 14.0);
        form::switch(ui, theme, gradients, &mut d.system_media_controls, "Aparecer como player de mídia do Windows: no painel do volume, na tela de bloqueio e nas teclas de mídia", 6.0);
        form::caption(ui, theme, "Mostra a música da festa (ou a transmissão), com a capa, e responde aos botões de tocar, pausar e pular do teclado e do fone. Apps que mostram o que está tocando também veem o ScreenFlow. Vale na próxima vez que o player abrir.", 0.0);
    });
}

const SHORTCUTS: [(&[&str], &str); 6] = [
    (&["F", "F11"], "Tela cheia (Esc sai)"),
    (&["M"], "Tirar e voltar o som"),
    (&["↑", "↓"], "Volume (só para você)"),
    (&["C"], "Mostrar ou esconder a câmera"),
    (&["F3"], "Estatísticas da conexão"),
    (&["⏯", "⏭"], "Teclas de mídia: tocar, pausar e pular a música (quando quem transmite deixa)"),
];

fn shortcuts_card(ui: &mut Ui, theme: &Theme) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Blue, "\u{E92E}", "Atalhos do player", "Funcionam com a janela do player na frente.");
        for (i, (keys, text)) in SHORTCUTS.iter().enumerate() {
            let width = ui.available_width();
            let galley = ui.fonts_mut(|f| f.layout(tr(text).into_owned(), font(13.5, Weight::Regular), solid(theme, "TextMuted"), width - 120.0));
            let height = galley.size().y.max(24.0);
            let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let mut x = row.min.x;
            for key in *keys {
                x += form::key_cap(ui, theme, pos2(x, row.center().y - 11.0), 22.0, key);
            }
            ui.painter().galley(pos2(row.min.x + 120.0, row.center().y - galley.size().y / 2.0), galley, solid(theme, "TextMuted"));
            if i + 1 < SHORTCUTS.len() {
                ui.add_space(10.0);
            }
        }
    });
}

/// (2.1.2) Os atalhos de quem controla outro PC, à escolha.
fn control_shortcuts_card(ui: &mut Ui, theme: &Theme, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Violet, "\u{E7FC}", "Atalhos do controle remoto", "Valem enquanto você controla outro PC.");
        let pressed = view.capturing_shortcut.and_then(|_| pressed_combination(ui));
        let d = &mut view.draft;
        let now = Shortcuts::from_saved(&d.control_menu_shortcut, &d.control_exit_shortcut, &d.control_game_shortcut);
        let rows = [
            (&mut d.control_menu_shortcut, now.menu, "Abrir o menu"),
            (&mut d.control_exit_shortcut, now.exit, "Parar de controlar"),
            (&mut d.control_game_shortcut, now.game, "Modo de jogo do mouse"),
        ];
        for (index, (saved, shortcut, what)) in rows.into_iter().enumerate() {
            let waiting = view.capturing_shortcut == Some(index);
            let label = if waiting { "Aperte as teclas…".to_string() } else { shortcut.text() };
            if form::caption_with_button(ui, theme, what, &label, None, 10.0).clicked() {
                view.capturing_shortcut = (!waiting).then_some(index);
            } else if waiting && let Some(chosen) = &pressed {
                // Um atalho já usado por outra ação não entra.
                if let Some(chosen) = chosen
                    && ![now.menu, now.exit, now.game].iter().enumerate().any(|(other, used)| other != index && used == chosen)
                {
                    *saved = chosen.text();
                }
                view.capturing_shortcut = None;
            }
        }
        form::caption(ui, theme, "Use Ctrl ou Alt com uma letra, número ou Home/End, ou uma tecla F sozinha. Esc cancela.", 0.0);
    });
}

/// `Some(None)`: Esc.
fn pressed_combination(ui: &Ui) -> Option<Option<Shortcut>> {
    ui.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } => Some(None),
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                let held = [(modifiers.ctrl, shortcut::CTRL), (modifiers.alt, shortcut::ALT), (modifiers.shift, shortcut::SHIFT)]
                    .iter()
                    .filter(|(on, _)| *on)
                    .fold(0, |all, (_, bit)| all | bit);
                let chosen = Shortcut { modifiers: held, key: shortcut::key_code(key.name())? };
                chosen.usable().then_some(Some(chosen))
            }
            _ => None,
        })
    })
}

// ───────────────────────── Voz e sala ─────────────────────────

/// As opções de uma lista de aparelhos: "Padrão do Windows", "Mesma da voz da chamada" (nas saídas que podem seguir a
/// voz), os aparelhos e o escolhido que não está mais ligado (`FillSpeakers`). Devolve os valores e os textos.
pub fn device_choices(devices: &[Device], selected: Option<&str>, follows_voice: bool, missing: &str) -> (Vec<Option<String>>, Vec<String>) {
    let mut values = vec![None];
    let mut labels = vec!["Padrão do Windows".to_string()];
    if follows_voice {
        values.push(Some(SAME_AS_VOICE.to_string()));
        labels.push("Mesma da voz da chamada".into());
    }
    for device in devices {
        values.push(Some(device.id.clone()));
        labels.push(device.name.clone());
    }
    if let Some(id) = selected
        && id != SAME_AS_VOICE
        && devices.iter().all(|d| d.id != id)
    {
        values.push(Some(id.to_string()));
        labels.push(missing.to_string());
    }
    (values, labels)
}

fn device_combo(ui: &mut Ui, theme: &Theme, id: &str, devices: &[Device], value: &mut Option<String>, (follows_voice, missing): (bool, &str), refresh: Option<&str>) -> bool {
    let (values, labels) = device_choices(devices, value.as_deref(), follows_voice, missing);
    let index = values.iter().position(|v| v == value).unwrap_or(0);
    let (picked, refreshed) = match refresh {
        Some(tooltip) => form::combo_with_refresh(ui, theme, id, index, &labels, tooltip),
        None => {
            let picked = form::combo(ui, theme, id, index, &labels);
            ui.add_space(form::FIELD_GAP);
            (picked, false)
        }
    };
    if let Some(i) = picked {
        *value = values[i].clone();
    }
    refreshed
}

fn voice_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Accent, "\u{E720}", "Voz da rede", "Microfone e som dos canais de voz da sala.");
        form::label(ui, theme, "Microfone");
        if device_combo(ui, theme, "microfone", &view.microphones, &mut view.draft.microphone_id, (false, "Microfone desconectado"), Some("Procurar microfones de novo")) {
            actions.push(SettingsAction::RefreshMicrophones);
        }
        let d = &mut view.draft;
        form::value_row(ui, theme, "Volume do microfone", &gain_text(d.mic_gain_db));
        form::slider(ui, theme, gradients, &mut d.mic_gain_db, (-12.0, 24.0, 1.0), 14.0);
        form::value_row(ui, theme, "Sensibilidade do microfone", sensitivity_text(d.voice_sensitivity));
        form::slider(ui, theme, gradients, &mut d.voice_sensitivity, (0.0, 1.0, 0.0), 0.0);
        // O medidor: o volume do microfone (só durante o teste) e a marca a partir da qual a voz vai.
        ui.add_space(10.0);
        let (meter, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
        ui.painter().rect(meter, 5.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
        let mark_x = meter.min.x + (threshold_fraction(d.voice_sensitivity) as f32 * meter.width() - 1.5).max(0.0);
        let mark = Rect::from_min_size(pos2(mark_x, meter.min.y - 4.0), vec2(3.0, 18.0));
        if view.mic.level > 0.0 {
            let inside = meter.shrink(1.0);
            let level = Rect::from_min_size(inside.min, vec2((inside.width() * view.mic.level).max(8.0), inside.height()));
            gradients.fill(ui.painter(), theme, "AccentGradient", level, 4.0);
        }
        ui.painter().rect_filled(mark, 1.5, solid(theme, "Text"));
        ui.interact(mark.expand(3.0), ui.scope_id().with("marca"), Sense::hover()).hint("A voz só vai pela rede quando passa desta marca.");
        ui.add_space(10.0);
        if form::caption_with_button_ink(ui, theme, (&view.mic.test_text.0, view.mic.test_text.1), if view.mic.testing { "Parar o teste" } else { "Testar microfone" }, None, form::FIELD_GAP).clicked() {
            actions.push(SettingsAction::MicTest);
        }
        if form::caption_with_button_ink(ui, theme, (&view.mic.monitor_text.0, view.mic.monitor_text.1), if view.mic.monitoring { "Parar de ouvir" } else { "Ouvir meu microfone" }, Some("\u{E7F6}"), form::FIELD_GAP).clicked() {
            actions.push(SettingsAction::MicMonitor);
        }
        form::switch(ui, theme, gradients, &mut d.voice_auto_gain, "Ajustar o volume do microfone sozinho (a sua voz chega no nível de uma chamada, sem estourar)", 8.0);
        form::switch(ui, theme, gradients, &mut d.voice_noise_suppression, "Cancelar ruído do microfone (teclado, ventilador, barulho de fundo; usa um pouco de CPU)", 8.0);
        form::switch(ui, theme, gradients, &mut d.voice_leveler, "Igualar o volume de quem fala (quem chega baixo, ou numa versão antiga, sobe um pouco)", 8.0);
        form::caption(ui, theme, "O volume da voz de todo mundo fica no Mixer, ao lado. Para mudar o volume de uma pessoa só, clique com o botão direito nela na lista de pessoas.", 14.0);
        form::label(ui, theme, "Saída do som da voz");
        if device_combo(ui, theme, "saida-voz", &view.speakers, &mut view.draft.speaker_id, (false, "Saída desconectada"), Some("Procurar saídas de som de novo")) {
            actions.push(SettingsAction::RefreshSpeakers);
        }
        form::label(ui, theme, "Saída dos avisos (campainha, notificações, fim de chamada)");
        device_combo(ui, theme, "saida-avisos", &view.speakers, &mut view.draft.notification_speaker_id, (true, "Saída desconectada"), None);
        form::label(ui, theme, "Saída do som das transmissões");
        device_combo(ui, theme, "saida-transmissoes", &view.speakers, &mut view.draft.stream_speaker_id, (true, "Saída desconectada"), None);
        form::caption(ui, theme, "São três saídas independentes: a voz da chamada num fone, os avisos na caixa e as transmissões onde você quiser. Se uma saída escolhida estiver desligada (fone desconectado), o som cai na padrão do Windows. A das transmissões vale na hora, mesmo para quem já está assistindo.", 14.0);
        let d = &mut view.draft;
        form::switch(ui, theme, gradients, &mut d.push_to_talk, "Apertar para falar (a voz só vai enquanto a tecla está apertada, em qualquer app)", 8.0);
        let label = if view.capturing_key { "Aperte a tecla…".to_string() } else { format!("Tecla: {}", describe_key(&d.push_to_talk_key)) };
        if form::caption_with_button(ui, theme, "Clique no botão e aperte a tecla (ou um botão lateral do mouse) que quer usar. Esc cancela.", &label, None, 14.0).clicked() {
            view.capturing_key = !view.capturing_key;
        } else if view.capturing_key {
            capture_key(ui, view);
        }
        let d = &mut view.draft;
        form::switch(ui, theme, gradients, &mut d.voice_sounds, "Sons ao entrar, sair e desligar o microfone (como no Discord)", 8.0);
        form::switch(ui, theme, gradients, &mut d.message_sounds, "Som quando chega mensagem no chat ou numa conversa privada", 0.0);
    });
}

/// Espera a tecla de apertar para falar: a primeira tecla (ou botão lateral do mouse) vira a nova; Esc cancela.
fn capture_key(ui: &Ui, view: &mut SettingsView) {
    let events = ui.input(|i| i.events.clone());
    for event in events {
        match event {
            egui::Event::Key { key, pressed: true, .. } => {
                view.capturing_key = false;
                if key != egui::Key::Escape
                    && let Some(name) = wpf_key_name(key)
                {
                    view.draft.push_to_talk_key = name;
                }
                return;
            }
            egui::Event::PointerButton { button: egui::PointerButton::Extra1, pressed: true, .. } => {
                view.capturing_key = false;
                view.draft.push_to_talk_key = "XButton1".into();
                return;
            }
            egui::Event::PointerButton { button: egui::PointerButton::Extra2, pressed: true, .. } => {
                view.capturing_key = false;
                view.draft.push_to_talk_key = "XButton2".into();
                return;
            }
            _ => {}
        }
    }
}

fn sticker_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, 22.0, |ui| {
        form::card_header(ui, theme, Tile::Violet, "\u{E76E}", "Figurinhas", "Como as figurinhas aparecem no chat e o limite das que você cria.");
        let d = &mut view.draft;
        form::switch(ui, theme, gradients, &mut d.sticker_animate, "Animar as figurinhas no chat (desligado: anima só com o mouse em cima ou com o som tocando)", 8.0);
        form::switch(ui, theme, gradients, &mut d.sticker_auto_play_sound, "Tocar sozinho o som das figurinhas que chegam (desligado: só quando você aperta o play)", 18.0);
        let mut kb = d.sticker_max_kb as f64;
        form::value_row(ui, theme, "Tamanho máximo de cada figurinha", &format!("{} KB", sticker_kb(kb)));
        form::slider(ui, theme, gradients, &mut kb, (128.0, 1900.0, 0.0), 14.0);
        d.sticker_max_kb = sticker_kb(kb);
        let mut seconds = d.sticker_max_seconds as f64;
        form::value_row(ui, theme, "Duração máxima da animação", &format!("{} s", d.sticker_max_seconds));
        form::slider(ui, theme, gradients, &mut seconds, (1.0, 10.0, 1.0), 14.0);
        d.sticker_max_seconds = seconds.round() as i32;
        let mut audio = d.sticker_max_audio_seconds as f64;
        form::value_row(ui, theme, "Duração máxima do som", &format!("{} s", d.sticker_max_audio_seconds));
        form::slider(ui, theme, gradients, &mut audio, (1.0, 30.0, 1.0), 14.0);
        d.sticker_max_audio_seconds = audio.round() as i32;
        form::caption(ui, theme, "Os limites valem para as figurinhas que você cria: para caber, o criador diminui o tamanho, os quadros por segundo ou a qualidade. As que chegam abrem como vieram (até 512 px). As figurinhas e os pacotes ficam na pasta de dados do ScreenFlow, em figurinhas.", 0.0);
    });
}

/// O tamanho máximo de 64 em 64 KB, entre 128 e 1900 (`StickerKb`).
pub fn sticker_kb(value: f64) -> i32 {
    (((value / 64.0).round() * 64.0) as i32).clamp(128, 1900)
}

fn mixer_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, 22.0, |ui| {
        form::card_header(ui, theme, Tile::Violet, "\u{E767}", "Mixer", "Três volumes separados, só do ScreenFlow: são os mesmos que aparecem no misturador do Windows, e mexer num lado muda o outro. Vale na hora.");
        if crate::ui::mixer::rows(ui, theme, gradients, &mut view.draft.mixer, false) {
            actions.push(SettingsAction::Mixer(view.draft.mixer.clone()));
        }
    });
}

/// O quadro de estado (`InsetCard` com a bolinha): o texto e, embaixo, um detalhe opcional.
fn status_box(ui: &mut Ui, theme: &Theme, dot: &str, text: &str, detail: Option<(&str, bool)>) {
    let width = ui.available_width();
    let text_w = width - 28.0 - 23.0;
    let main = ui.fonts_mut(|f| f.layout(tr(text).into_owned(), font(13.5, Weight::Regular), solid(theme, "Text"), text_w));
    let extra = detail.map(|(d, mono)| {
        let f = if mono { egui::FontId::monospace(12.0) } else { font(tokens::FONT_SIZE_CAPTION, Weight::Regular) };
        ui.fonts_mut(|fonts| fonts.layout(tr(d).into_owned(), f, solid(theme, "TextSubtle"), text_w))
    });
    let height = 24.0 + main.size().y + extra.as_ref().map_or(0.0, |g| 4.0 + g.size().y);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect(rect, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
    ui.painter().circle_filled(pos2(rect.min.x + 14.0 + 2.0 + 4.5, rect.min.y + 12.0 + 6.0 + 4.5), 4.5, solid(theme, dot));
    let x = rect.min.x + 14.0 + 23.0;
    let main_h = main.size().y;
    ui.painter().galley(pos2(x, rect.min.y + 12.0), main, solid(theme, "Text"));
    if let Some(g) = extra {
        ui.painter().galley(pos2(x, rect.min.y + 12.0 + main_h + 4.0), g, solid(theme, "TextSubtle"));
    }
    ui.add_space(14.0);
}

fn archive_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, 0.0, |ui| {
        form::card_header(ui, theme, Tile::Blue, "\u{E753}", "Guardar o chat no Google Drive", "As conversas ficam numa pasta que o Google Drive manda para a nuvem.");
        if form::switch(ui, theme, gradients, &mut view.archive_on, "Guardar as conversas da sala (todos os canais, com as imagens)", 14.0) {
            actions.push(SettingsAction::Archive(view.archive_on));
        }
        status_box(ui, theme, view.archive_status.1, &view.archive_status.0, view.archive_path.as_deref().map(|p| (p, true)));
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let choose_w = widgets::text_width(ui, "Escolher outra pasta", font(14.0, Weight::SemiBold)) + 28.0 + 22.0;
        let choose = Rect::from_min_size(row.min, vec2(choose_w, 34.0));
        if form::icon_text_button(ui, theme, choose, Some("\u{E8DA}"), "Escolher outra pasta").clicked() {
            actions.push(SettingsAction::ArchiveChoose);
        }
        let mut x = choose.max.x + 8.0;
        let rows = [("Voltar para o Google Drive", SettingsAction::ArchiveDrive, view.archive_custom), ("Abrir a pasta", SettingsAction::ArchiveOpen, view.archive_path.is_some())];
        for (label, action, _) in rows.into_iter().filter(|(.., shown)| *shown) {
            let w = widgets::button_width(ui, label, 14.0, 12.0);
            if x + w > row.max.x {
                break;
            }
            if widgets::ghost_button(ui, theme, Rect::from_min_size(pos2(x, row.min.y), vec2(w, 34.0)), label, 14.0).clicked() {
                actions.push(action);
            }
            x += w + 8.0;
        }
        ui.add_space(14.0);
        form::caption(ui, theme, "Fica uma pasta ScreenFlow Chat com um arquivo de texto por canal e por dia, mais as imagens. Precisa do Google Drive para computador instalado e conectado; sem ele, escolha qualquer pasta. Quando o ScreenFlow abre, as últimas conversas voltam da pasta. Liga e desliga na hora.", 0.0);
    });
    ui.add_space(22.0);
}

const PRIVATE_CAPTION: &str = "A sala privada não muda quem assiste às transmissões (isso continua pelo PIN e pela aprovação em Transmissão). Quem tem o convite consegue ler a sala até ser removido: Remover troca a chave para todo mundo que está na sala, e quem estiver offline nessa hora precisa de um convite novo. Quem está na 1.3 ou mais antiga não entra em sala privada.";

fn private_room_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Pink, "\u{E72E}", "Sala privada", "Só quem tem o convite vê e ouve a sala. Presença, chat, voz e imagens vão cifrados de ponta a ponta.");
        let mut picked = None;
        if view.private_room.on {
            private_room_on(ui, theme, gradients, &view.private_room, &mut picked);
        } else {
            private_room_off(ui, theme, gradients, view, &mut picked);
        }
        if !view.private_room.blocked.is_empty() {
            ui.add_space(8.0);
            form::label(ui, theme, "Pessoas bloqueadas");
            for (id, name) in &view.private_room.blocked {
                if person_row(ui, theme, name, "Desbloquear") {
                    picked = Some(PrivateAction::Unblock(*id));
                }
            }
        }
        ui.add_space(8.0);
        form::caption(ui, theme, PRIVATE_CAPTION, 0.0);
        actions.extend(picked.map(SettingsAction::Private));
    });
}

fn private_room_off(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView, picked: &mut Option<PrivateAction>) {
    status_box(ui, theme, "TextSubtle", "Sala aberta: todo mundo da rede do Radmin com o ScreenFlow vê a sala.", None);
    form::switch(ui, theme, gradients, &mut view.private_approved_only, "Só participa quem eu aprovar (mesmo com o convite)", 10.0);
    let label = "Criar sala privada";
    let w = widgets::text_width(ui, label, font(14.0, Weight::SemiBold)) + 32.0;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    if widgets::primary_button(ui, theme, gradients, Rect::from_min_size(row.min, vec2(w, 34.0)), label, 14.0).clicked() {
        *picked = Some(PrivateAction::Create { approved_only: view.private_approved_only });
    }
    ui.add_space(16.0);
    form::label(ui, theme, "Recebeu um convite?");
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), tokens::CONTROL_HEIGHT), Sense::hover());
    let enter_w = widgets::button_width(ui, "Entrar", 14.0, 16.0);
    let field = Rect::from_min_max(row.min, pos2(row.max.x - enter_w - 8.0, row.max.y));
    widgets::text_box(ui, theme, field, &mut view.private_invite, "", 14.0, vec2(14.0, 0.0)).hint("Cole aqui o código SF1-… que você recebeu");
    let enter = Rect::from_min_size(pos2(row.max.x - enter_w, row.center().y - 17.0), vec2(enter_w, 34.0));
    if widgets::button(ui, theme, enter, "Entrar", 14.0).clicked() && !view.private_invite.trim().is_empty() {
        *picked = Some(PrivateAction::Join(view.private_invite.trim().to_string()));
    }
}

fn private_room_on(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, room: &PrivateRoomView, picked: &mut Option<PrivateAction>) {
    let text = if room.owner { "Sala privada ativa. Você é o dono: mande o convite para quem pode entrar." } else { "Sala privada ativa. Só quem tem o convite vê e ouve a sala." };
    let check = format!("Código de conferência da chave: {}. Todo mundo na mesma sala vê o mesmo código.", room.fingerprint);
    status_box(ui, theme, "Accent", text, Some((&check, false)));
    form::label(ui, theme, "Convite");
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), tokens::CONTROL_HEIGHT), Sense::hover());
    let copy_w = widgets::button_width(ui, "Copiar", 14.0, 14.0);
    let field = Rect::from_min_max(row.min, pos2(row.max.x - copy_w - 8.0, row.max.y));
    // Só leitura: o que for digitado volta ao código na próxima volta.
    let style = widgets::BoxStyle { placeholder: "", font: egui::FontId::monospace(12.0), padding: vec2(14.0, 0.0), password: false };
    widgets::text_box_styled(ui, theme, field, &mut room.code.clone(), &style);
    if widgets::button(ui, theme, Rect::from_min_size(pos2(row.max.x - copy_w, row.center().y - 17.0), vec2(copy_w, 34.0)), "Copiar", 14.0).clicked() {
        *picked = Some(PrivateAction::Copy);
    }
    ui.add_space(12.0);
    if room.owner {
        let mut approved_only = room.approved_only;
        if form::switch(ui, theme, gradients, &mut approved_only, "Só participa quem eu aprovar (mesmo com o convite)", 10.0) {
            *picked = Some(PrivateAction::ApprovedOnly(approved_only));
        }
        if !room.pending.is_empty() {
            form::label(ui, theme, "Pedindo para entrar");
            for (id, name) in &room.pending {
                if person_row(ui, theme, name, "Aprovar") {
                    *picked = Some(PrivateAction::Approve(*id));
                }
            }
            ui.add_space(10.0);
        }
        form::label(ui, theme, "Na sala agora");
        if room.members.is_empty() {
            form::caption(ui, theme, "Ninguém além de você por enquanto.", 0.0);
        }
        for (id, name) in &room.members {
            if person_row(ui, theme, name, "Remover") {
                *picked = Some(PrivateAction::Remove(*id));
            }
        }
        ui.add_space(10.0);
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let mut x = row.min.x;
    if room.owner {
        let w = widgets::button_width(ui, "Trocar a chave", 14.0, 14.0);
        let rotate = widgets::button(ui, theme, Rect::from_min_size(row.min, vec2(w, 34.0)), "Trocar a chave", 14.0);
        if rotate.hint("Todo mundo que está na sala agora recebe a chave nova; o convite antigo deixa de valer.").clicked() {
            *picked = Some(PrivateAction::Rotate);
        }
        x += w + 8.0;
    }
    let w = widgets::button_width(ui, "Sair da sala privada", 14.0, 12.0);
    if widgets::ghost_button(ui, theme, Rect::from_min_size(pos2(x, row.min.y), vec2(w, 34.0)), "Sair da sala privada", 14.0).clicked() {
        *picked = Some(PrivateAction::Leave);
    }
}

/// Um nome com um botão à direita.
fn person_row(ui: &mut Ui, theme: &Theme, name: &str, label: &str) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let w = widgets::button_width(ui, label, 14.0, 12.0);
    widgets::text_trimmed(ui, pos2(row.min.x, row.center().y - 9.0), name, font(14.0, Weight::Regular), solid(theme, "Text"), row.width() - w - 10.0);
    widgets::ghost_button(ui, theme, Rect::from_min_size(pos2(row.max.x - w, row.center().y - 15.0), vec2(w, 30.0)), label, 14.0).clicked()
}

// ───────────────────────── Servidor ─────────────────────────

const ROLES: [(ServerRole, &str, &str); 3] = [
    (ServerRole::None, "Sem servidor", "Como sempre: a sala e as transmissões vão direto de um PC para o outro, pelo Radmin VPN ou pelo Tailscale."),
    (ServerRole::Join, "Entrar num servidor", "O chat, a voz e as transmissões passam pelo PC servidor. Quem transmite manda uma cópia só, e quem assiste recebe do servidor."),
    (ServerRole::Host, "Este PC é o servidor", "O servidor roda dentro do ScreenFlow, neste PC (ele precisa ficar ligado). Os outros entram com o endereço deste PC no Tailscale ou no Radmin VPN."),
];

/// Um cartão de escolha (`ModeCard`): 20,18 de margem, o anel em degradê e o ✓ quando escolhido.
fn mode_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, (title, text): (&str, &str), checked: bool, bottom: f32) -> bool {
    let width = ui.available_width();
    let text_w = width - 40.0 - 30.0;
    let body = ui.fonts_mut(|f| f.layout(tr(text).into_owned(), font(13.0, Weight::Regular), solid(theme, "TextMuted"), text_w));
    let height = 18.0 + 19.0 + 3.0 + body.size().y + 18.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let hovered = response.hovered();
    let fill = if checked || hovered { "SurfaceRaised" } else { "Surface" };
    let border = if hovered { "BorderStrong" } else { "Border" };
    ui.painter().rect(rect, tokens::RADIUS_LG, solid(theme, fill), Stroke::new(1.0, solid(theme, border)), egui::StrokeKind::Inside);
    if checked {
        widgets::gradient_border(ui, theme, rect, tokens::RADIUS_LG, "BrandGradient", 2.0);
        let check = Rect::from_min_size(pos2(rect.max.x - 14.0 - 22.0, rect.min.y + 14.0), vec2(22.0, 22.0));
        gradients.fill(ui.painter(), theme, "AccentGradient", check, 11.0);
        ui.painter().label(check.center(), Align2::CENTER_CENTER, widgets::glyph::CHECK, icon(11.0), solid(theme, "OnAccent"));
    }
    widgets::text(ui, rect.min + vec2(20.0, 18.0), Align2::LEFT_TOP, title, font(14.5, Weight::SemiBold), solid(theme, "Text"));
    ui.painter().galley(rect.min + vec2(20.0, 18.0 + 19.0 + 3.0), body, solid(theme, "TextMuted"));
    ui.add_space(bottom);
    response.clicked()
}

fn boxed_field(ui: &mut Ui, theme: &Theme, value: &mut String, style: &widgets::BoxStyle, limit: usize) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), tokens::CONTROL_HEIGHT), Sense::hover());
    widgets::text_box_styled(ui, theme, rect, value, style);
    if value.chars().count() > limit {
        *value = value.chars().take(limit).collect();
    }
}

fn server_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut SettingsView) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Cyan, "\u{E753}", "Servidor ScreenFlow", "Em vez de cada PC falar com cada um, todo mundo entra num PC servidor: o chat, a voz e as transmissões passam por ele.");
        for (i, (role, title, text)) in ROLES.iter().enumerate() {
            let checked = view.draft.server_role == *role;
            if mode_card(ui, theme, gradients, (title, text), checked, if i < 2 { 10.0 } else { 0.0 }) && !checked {
                view.draft.server_role = *role;
            }
        }
        let mono = egui::FontId::monospace(14.0);
        match view.draft.server_role {
            ServerRole::Join => {
                ui.add_space(18.0);
                form::label(ui, theme, "Endereço do servidor");
                let style = widgets::BoxStyle { placeholder: "100.64.1.2, 26.1.2.3 ou o nome do PC no Tailscale", font: mono, padding: vec2(14.0, 0.0), password: false };
                boxed_field(ui, theme, &mut view.server_address, &style, 255);
                ui.add_space(6.0);
                form::caption(ui, theme, "O IP do PC servidor no Tailscale (100.x) ou no Radmin VPN (26.x), ou o nome dele no Tailscale. Se o servidor usa outra porta, coloque depois de dois pontos (100.64.1.2:47810).", 14.0);
                form::label(ui, theme, "Senha do servidor");
                let style = widgets::BoxStyle { placeholder: "", font: font(14.0, Weight::Regular), padding: vec2(14.0, 0.0), password: true };
                boxed_field(ui, theme, &mut view.server_password, &style, 128);
                ui.add_space(6.0);
                form::caption(ui, theme, "Deixe vazio se o servidor não tem senha.", 0.0);
            }
            ServerRole::Host => {
                ui.add_space(18.0);
                form::label(ui, theme, "Nome do servidor");
                let style = widgets::BoxStyle { placeholder: &view.name.clone(), font: font(14.0, Weight::Regular), padding: vec2(14.0, 0.0), password: false };
                boxed_field(ui, theme, &mut view.hosted_name, &style, 40);
                ui.add_space(form::FIELD_GAP);
                form::label(ui, theme, "Senha do servidor (opcional)");
                let style = widgets::BoxStyle { placeholder: "Sem senha", font: font(14.0, Weight::Regular), padding: vec2(14.0, 0.0), password: false };
                boxed_field(ui, theme, &mut view.hosted_password, &style, 128);
                ui.add_space(6.0);
                form::caption(ui, theme, "Com senha, só entra quem souber. Pelo servidor, a senha dele vale no lugar do PIN e da aprovação de quem transmite.", 0.0);
            }
            ServerRole::None => {}
        }
        if view.draft.server_role != ServerRole::None {
            ui.add_space(18.0);
            form::switch(ui, theme, gradients, &mut view.draft.transmit_via_server, "Quando eu transmitir, mandar também pelo servidor (uma cópia só, e quem está nele assiste por lá)", 0.0);
        }
        ui.add_space(14.0);
        form::caption(ui, theme, "Vale quando você salvar.", 0.0);
    });
}

fn server_status_card(ui: &mut Ui, theme: &Theme, view: &SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        let top = ui.cursor().min;
        form::card_header(ui, theme, Tile::Blue, "\u{E9D9}", "Como está", "O servidor em uso e as redes deste PC.");
        let button = Rect::from_min_size(pos2(top.x + ui.available_width() - 36.0, top.y + 1.0), vec2(36.0, 36.0));
        if widgets::icon_button(ui, theme, button, "\u{E72C}", 14.0, "Procurar o servidor de novo").clicked() {
            actions.push(SettingsAction::RefreshServer);
        }
        let (text, color) = &view.server_status;
        status_box_color(ui, theme, solid(theme, color), text);
        if let Some(hosted) = &view.hosted {
            form::label(ui, theme, "O servidor deste PC");
            status_box(ui, theme, "Accent", hosted, None);
        }
        ui.add_space(18.0 - 14.0);
        form::label(ui, theme, "Redes deste PC");
        for (network, address) in &view.addresses {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            ui.painter().rect(row, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
            let r = widgets::text(ui, pos2(row.min.x + 12.0, row.center().y), Align2::LEFT_CENTER, network, font(14.0, Weight::SemiBold), solid(theme, "Text"));
            widgets::text(ui, pos2(r.max.x + 10.0, row.center().y), Align2::LEFT_CENTER, address, egui::FontId::monospace(13.0), solid(theme, "TextMuted"));
            let copy = Rect::from_min_size(pos2(row.max.x - 12.0 - 28.0, row.center().y - 14.0), vec2(28.0, 28.0));
            if widgets::icon_button(ui, theme, copy, "\u{E8C8}", 13.0, "Copiar o endereço").clicked() {
                actions.push(SettingsAction::CopyAddress(address.clone()));
            }
            ui.add_space(6.0);
        }
        ui.add_space(4.0 - 6.0_f32.min(if view.addresses.is_empty() { 0.0 } else { 6.0 }));
        let hint = if view.addresses.is_empty() {
            "Nenhuma rede ativa (nem Tailscale nem Radmin VPN). Ligue uma delas para os outros PCs alcançarem este.".to_string()
        } else if view.draft.server_role == ServerRole::Host {
            format!("Com este PC como servidor, os outros escolhem “Entrar num servidor” e colocam um destes endereços (o do Tailscale ou o do Radmin VPN). Libere as portas {DEFAULT_SERVER_CONTROL_PORT} (TCP) e {}–{} (UDP) se o firewall pedir.", DEFAULT_SERVER_CONTROL_PORT + 1, DEFAULT_SERVER_CONTROL_PORT + 2)
        } else {
            "Os endereços em que os outros PCs alcançam este.".to_string()
        };
        form::caption(ui, theme, &hint, 0.0);
    });
}

/// O cartão do Tailscale ou do Radmin VPN: o estado, o andamento e os botões.
fn network_app_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, head: (Tile, &str, &str, &str), card: &VpnCard, tailscale: bool, actions: &mut Vec<SettingsAction>) {
    let (kind, glyph, title, caption) = head;
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, kind, glyph, title, caption);
        form::paragraph(ui, &card.text, font(13.5, Weight::Regular), solid(theme, "Text"), 19.0);
        if let Some(progress) = card.progress {
            ui.add_space(10.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            form::progress_bar(ui, theme, gradients, bar, progress as f32, solid(theme, "SurfaceSunken"));
        }
        let mut buttons: Vec<(&str, VpnButton)> = card.main.map(|label| (label, VpnButton::Main)).into_iter().collect();
        if card.busy {
            buttons.push(("Cancelar", VpnButton::Cancel));
        }
        if card.open {
            buttons.push(("Abrir o Tailscale", VpnButton::Open));
        }
        if tailscale {
            buttons.push(("Guia do servidor", VpnButton::Guide));
        }
        if buttons.is_empty() {
            return;
        }
        ui.add_space(12.0);
        let left = ui.cursor().min.x;
        let right = left + ui.available_width();
        let (mut row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let mut x = left;
        for (label, button) in buttons {
            let main = button == VpnButton::Main;
            let w = widgets::button_width(ui, label, 14.0, if main { 14.0 } else { 12.0 });
            if x > left && x + w > right {
                ui.add_space(8.0);
                (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                x = left;
            }
            let rect = Rect::from_min_size(pos2(x, row.min.y), vec2(w, 34.0));
            let clicked = if main {
                ui.add_enabled_ui(!card.busy, |ui| widgets::button(ui, theme, rect, label, 14.0).clicked()).inner
            } else {
                widgets::ghost_button(ui, theme, rect, label, 14.0).clicked()
            };
            if clicked {
                actions.push(if tailscale { SettingsAction::Tailscale(button) } else { SettingsAction::Radmin(button) });
            }
            x += w + 8.0;
        }
    });
}

/// O quadro de estado com uma bolinha da cor dada.
fn status_box_color(ui: &mut Ui, theme: &Theme, dot: Color32, text: &str) {
    let width = ui.available_width();
    let main = ui.fonts_mut(|f| f.layout(tr(text).into_owned(), font(13.5, Weight::Regular), solid(theme, "Text"), width - 28.0 - 23.0));
    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0 + main.size().y), Sense::hover());
    ui.painter().rect(rect, 12.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "Border")), egui::StrokeKind::Inside);
    ui.painter().circle_filled(pos2(rect.min.x + 14.0 + 2.0 + 4.5, rect.min.y + 12.0 + 6.0 + 4.5), 4.5, dot);
    ui.painter().galley(pos2(rect.min.x + 14.0 + 23.0, rect.min.y + 12.0), main, solid(theme, "Text"));
    ui.add_space(14.0);
}

// ───────────────────────── Rede e diagnóstico ─────────────────────────

fn network_card(ui: &mut Ui, theme: &Theme, view: &mut SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_header(ui, theme, Tile::Blue, "\u{E968}", "Rede e firewall", "Portas usadas pelo ScreenFlow na rede (Radmin VPN ou Tailscale).");
        form::label(ui, theme, "Rede da call e da transmissão");
        let labels: Vec<String> = preference::VALUES.iter().map(|v| preference::label(Some(v)).to_string()).collect();
        let current = preference::clean(view.draft.preferred_network.as_deref());
        let index = preference::VALUES.iter().position(|v| *v == current).unwrap_or(0);
        if let Some(i) = form::combo(ui, theme, "rede", index, &labels) {
            view.draft.preferred_network = Some(preference::VALUES[i].to_string());
            let up: Vec<LocalNetworkAddress> = local_networks::list().into_iter().filter(|a| a.is_up).collect();
            view.network_note = network_note(view.draft.preferred_network.as_deref(), &up);
        }
        ui.add_space(8.0);
        form::caption(ui, theme, &view.network_note, 16.0);
        // As quatro portas lado a lado (12 entre elas).
        let width = ui.available_width();
        let column = (width - 36.0) / 4.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, 23.0 + tokens::CONTROL_HEIGHT), Sense::hover());
        let titles = ["Mídia (UDP)", "Controle (TCP)", "Descoberta (UDP)", "Arquivos (TCP)"];
        for (i, title) in titles.iter().enumerate() {
            let x = row.min.x + i as f32 * (column + 12.0);
            widgets::text_trimmed(ui, pos2(x, row.min.y), title, font(13.0, Weight::SemiBold), solid(theme, "Text"), column);
            let field = Rect::from_min_size(pos2(x, row.min.y + 23.0), vec2(column, tokens::CONTROL_HEIGHT));
            let style = widgets::BoxStyle { placeholder: "", font: egui::FontId::monospace(14.0), padding: vec2(14.0, 0.0), password: false };
            let response = widgets::text_box_styled(ui, theme, field, &mut view.ports[i], &style);
            if i == 3 {
                response.hint("Os arquivos do chat vão direto de um PC para o outro por esta porta.");
            }
            view.ports[i].retain(|c| c.is_ascii_digit());
            view.ports[i].truncate(5);
        }
        ui.add_space(form::FIELD_GAP);
        let half = (width - 12.0) / 2.0;
        let (row, _) = ui.allocate_exact_size(vec2(width, 23.0 + tokens::CONTROL_HEIGHT), Sense::hover());
        form::labeled_field_at(ui, theme, Rect::from_min_size(row.min, vec2(half, row.height())), "Seu upload (Mbps)", &mut view.upload, "Desconhecido")
            .hint("Medido pelo botão 'Testar banda' na Transmissão. Usado para dividir a qualidade entre quem assiste.");
        form::labeled_field_at(ui, theme, Rect::from_min_size(pos2(row.min.x + half + 12.0, row.min.y), vec2(half, row.height())), "Máximo de pessoas", &mut view.max_viewers, "");
        view.max_viewers.retain(|c| c.is_ascii_digit());
        view.max_viewers.truncate(4);
        ui.add_space(form::FIELD_GAP);
        let (text, dot) = match view.firewall_ok {
            Some(true) => (format!("Portas {}, {}, {} e {} (arquivos) liberadas no firewall.", view.draft.media_port, view.draft.control_port, view.draft.discovery_port, view.draft.file_port), solid(theme, "Success")),
            Some(false) => ("As portas estão fechadas no firewall: quem está na sua rede pode não conseguir assistir.".to_string(), solid(theme, "Warning")),
            None => ("Conferindo o firewall…".to_string(), solid(theme, "TextSubtle")),
        };
        status_box_color(ui, theme, dot, &text);
        if view.firewall_ok == Some(false) {
            let label = "Liberar portas";
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            let w = widgets::button_width(ui, label, 14.0, 16.0);
            let rect = Rect::from_min_size(pos2(row.max.x - w, row.min.y), vec2(w, 36.0));
            let clicked = ui.add_enabled_ui(!view.firewall_busy, |ui| widgets::button(ui, theme, rect, label, 14.0).clicked()).inner;
            if clicked {
                actions.push(SettingsAction::OpenFirewall);
            }
        } else {
            ui.add_space(-14.0);
        }
    });
}

fn diagnostics_card(ui: &mut Ui, theme: &Theme, view: &SettingsView, actions: &mut Vec<SettingsAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        let top = ui.cursor().min;
        let right = top.x + ui.available_width();
        form::card_header(ui, theme, Tile::Amber, "\u{E9D9}", "Diagnóstico", "Mande isto se algo não funcionar.");
        let buttons = [("\u{E72C}", "Detectar o hardware de novo"), ("\u{E8C8}", "Copiar o diagnóstico"), ("\u{E838}", "Abrir a pasta de logs")];
        for (i, (glyph, tip)) in buttons.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(right - (3 - i) as f32 * 40.0 + 4.0, top.y + 1.0), vec2(36.0, 36.0));
            if widgets::icon_button(ui, theme, rect, glyph, 14.0, tip).clicked() {
                match i {
                    0 => actions.push(SettingsAction::RefreshDiagnostics),
                    1 => actions.push(SettingsAction::CopyDiagnostics),
                    _ => actions.push(SettingsAction::OpenLogs),
                }
            }
        }
        ui.add_space(-4.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 300.0), Sense::hover());
        ui.painter().rect(rect, 10.0, solid(theme, "SurfaceSunken"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
        let inner = rect.shrink2(vec2(12.0, 10.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
        child.set_clip_rect(inner);
        widgets::scroll(&child, "diagnostico").show(&mut child, |ui| {
            let mut text = view.diagnostics.as_str();
            ui.add(egui::TextEdit::multiline(&mut text).frame(egui::Frame::NONE).font(egui::FontId::monospace(12.0)).text_color(solid(theme, "Text")).desired_width(inner.width()));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_text_and_parse_follow_the_csharp_rules() {
        assert_eq!(bitrate_text(0), "");
        assert_eq!(bitrate_text(8000), "8");
        assert_eq!(bitrate_text(12500), "12,5");
        assert_eq!(parse_number(" 12,5 "), Some(12.5));
        assert_eq!(parse_number("8.25"), Some(8.25));
        assert_eq!(parse_number("0"), None);
        assert_eq!(parse_number("-3"), None);
        assert_eq!(parse_number("abc"), None);
    }

    #[test]
    fn build_checks_the_pin_and_fills_the_name() {
        let mut view = SettingsView::default();
        view.open_with(&AppSettings::with_machine_name("PC-SALA"), Nav::Stream, "PC-SALA");
        view.pin = "123".into();
        assert!(view.build().is_err());
        view.pin = "  ".into();
        view.name = "   ".into();
        view.bitrate = "10,5".into();
        let built = view.build().expect("válido");
        assert_eq!(built.pin, None);
        assert_eq!(built.device_name, "PC-SALA");
        assert_eq!(built.bitrate_kbps, 10500);
        view.pin = "1234".into();
        view.bitrate = String::new();
        let built = view.build().expect("válido");
        assert_eq!(built.pin.as_deref(), Some("1234"));
        assert_eq!(built.bitrate_kbps, 0);
    }

    #[test]
    fn voice_labels_follow_the_csharp_rules() {
        assert_eq!(sensitivity_text(0.1), "Só voz alta");
        assert_eq!(sensitivity_text(0.6), "Média");
        assert_eq!(sensitivity_text(0.95), "Capta tudo");
        assert_eq!(gain_text(0.2), "Normal (0 dB)");
        assert_eq!(gain_text(6.0), "+6 dB");
        assert_eq!(gain_text(-3.0), "-3 dB");
        assert!((threshold_fraction(0.0) - 0.5).abs() < 1e-9);
        assert!((threshold_fraction(1.0)).abs() < 1e-9);
        assert_eq!(sticker_kb(1000.0), 1024);
        assert_eq!(sticker_kb(10.0), 128);
        assert_eq!(sticker_kb(5000.0), 1900);
    }

    #[test]
    fn keys_use_the_wpf_names() {
        assert_eq!(wpf_key_name(egui::Key::F8).as_deref(), Some("F8"));
        assert_eq!(wpf_key_name(egui::Key::A).as_deref(), Some("A"));
        assert_eq!(wpf_key_name(egui::Key::Num1).as_deref(), Some("D1"));
        assert_eq!(wpf_key_name(egui::Key::Space).as_deref(), Some("Space"));
        assert_eq!(describe_key("XButton2"), "Botão lateral 2 do mouse");
    }

    #[test]
    fn device_lists_keep_the_missing_choice() {
        let devices = [Device { id: "a".into(), name: "Fone".into() }];
        let (values, labels) = device_choices(&devices, Some("b"), true, "Saída desconectada");
        assert_eq!(labels, ["Padrão do Windows", "Mesma da voz da chamada", "Fone", "Saída desconectada"]);
        assert_eq!(values[3].as_deref(), Some("b"));
        let (_, labels) = device_choices(&devices, Some(SAME_AS_VOICE), true, "x");
        assert_eq!(labels.len(), 3);
    }

    #[test]
    fn network_note_names_the_network_in_use() {
        use std::net::Ipv4Addr;
        use screenflow_net::local_networks::NetworkKind;
        let up = [
            LocalNetworkAddress { adapter: "Radmin VPN".into(), address: Ipv4Addr::new(26, 1, 2, 3), kind: NetworkKind::Radmin, is_up: true },
            LocalNetworkAddress { adapter: "Tailscale".into(), address: Ipv4Addr::new(100, 64, 1, 2), kind: NetworkKind::Tailscale, is_up: true },
        ];
        assert!(network_note(Some("auto"), &up).starts_with("Em uso: Tailscale (100.64.1.2)."));
        assert!(network_note(Some("local"), &up).starts_with("Rede local não está ligada agora, então vale a automática: Tailscale"));
        assert!(network_note(None, &[]).starts_with("Nenhuma rede ligada"));
    }

    #[test]
    fn join_needs_a_valid_server_address() {
        let mut view = SettingsView::default();
        view.open_with(&AppSettings::with_machine_name("PC"), Nav::Server, "PC");
        view.draft.server_role = ServerRole::Join;
        view.server_address = String::new();
        assert!(view.build().unwrap_err().starts_with("Coloque o endereço"));
        view.server_address = "http://x".into();
        assert!(view.build().unwrap_err().contains("não parece"));
        view.server_address = " 100.64.1.2:47810 ".into();
        view.ports[0] = "50000".into();
        view.upload = "25".into();
        let built = view.build().expect("válido");
        assert_eq!(built.server_address.as_deref(), Some("100.64.1.2:47810"));
        assert_eq!(built.media_port, 50000);
        assert_eq!(built.upload_mbps, 25.0);
    }

    #[test]
    fn music_labels_match_the_overview_page() {
        let labels: Vec<String> = MUSIC_BITRATES.iter().map(|&k| music_label(k)).collect();
        assert_eq!(labels, ["128 kbps · boa", "192 kbps · muito boa", "256 kbps · excelente", "320 kbps · máxima"]);
    }
}
