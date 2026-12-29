//! As configurações deste PC (`settings.json` na pasta de dados). Porta de `AppSettings.cs`: o arquivo é lido como o
//! `System.Text.Json` lê (campo faltando vale o padrão, tipo errado invalida o arquivo inteiro, campos desconhecidos são
//! ignorados), ajustado por [`AppSettings::migrate`] e [`AppSettings::normalize`] e gravado de volta com os mesmos
//! bytes que a versão 1.8.5 grava. Assim, quem troca o ScreenFlow em C# pelo em Rust mantém tudo o que escolheu.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::chat_columns;
use screenflow_media::app_audio::MutedApp;
use screenflow_media::layout::{CaptureArea, MAX_MASKS, PIP_MAX_FRACTION, PIP_MIN_FRACTION, RelativeRect};
use screenflow_media::stream_mode::StreamMode;
use screenflow_media::{audio, fmt, quality, sticker_library::limits as sticker, voice, voice_note};
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::json::IndentedWriter;
use screenflow_room::json_doc::{self, Json};
use screenflow_room::net_time::NetTime;
use screenflow_room::presence::{self, HotkeySpec, channel_notifications};
use screenflow_room::status::UserStatus;
use screenflow_room::{blob, log, packet, private_room::RoomInvite, server, text};
use screenflow_security::secret;
use uuid::Uuid;

use crate::color_themes;
use crate::dotnet;

/// A senha mais longa de um servidor (`ServerCommandLine.MaxPasswordLength`).
pub const MAX_PASSWORD_LENGTH: usize = 128;

pub const DEFAULT_MEDIA_PORT: i32 = 47800;
pub const DEFAULT_CONTROL_PORT: i32 = 47801;
pub const DEFAULT_DISCOVERY_PORT: i32 = 47802;
pub const DEFAULT_FILE_PORT: i32 = 47803;

/// Valor de `notification_speaker_id`/`stream_speaker_id` que segue a saída da voz da chamada.
pub const SAME_AS_VOICE: &str = "@voz";

/// A versão atual das configurações: 2 é a 1.3.0, 3 é a 1.5.0 (o mixer).
pub const CURRENT_SETTINGS_VERSION: i32 = 3;

/// O tema claro ou escuro. O número é o que vai no arquivo quando não é um dos dois (o C# guarda qualquer número).
pub const THEME_DARK: i32 = 0;
pub const THEME_LIGHT: i32 = 1;

/// (1.4.1) Como este PC usa um servidor ScreenFlow: nenhum (a sala é direta entre os PCs da rede), entrar num servidor
/// de outro PC, ou ser o servidor (ele roda dentro do app, e o próprio app entra nele).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerRole {
    #[default]
    None = 0,
    Join = 1,
    Host = 2,
}

impl ServerRole {
    fn from_i64(value: i64) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::Join),
            2 => Some(Self::Host),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Join => "Join",
            Self::Host => "Host",
        }
    }
}

/// (1.5.0) Os três volumes do mixer. Cada um é um ganho próprio no som do ScreenFlow, misturado só na saída: a voz da
/// sala (VOIP), o som das transmissões que você assiste e os sons do app (avisos, mensagens de voz, figurinhas).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioMixerSettings {
    pub voip_percent: i32,
    pub voip_muted: bool,
    pub streams_percent: i32,
    pub streams_muted: bool,
    pub app_sounds_percent: i32,
    pub app_sounds_muted: bool,
}

impl Default for AudioMixerSettings {
    fn default() -> Self {
        Self { voip_percent: 100, voip_muted: false, streams_percent: 100, streams_muted: false, app_sounds_percent: 80, app_sounds_muted: false }
    }
}

impl AudioMixerSettings {
    pub fn normalize(&mut self) {
        self.voip_percent = self.voip_percent.clamp(0, 100);
        self.streams_percent = self.streams_percent.clamp(0, 100);
        self.app_sounds_percent = self.app_sounds_percent.clamp(0, 100);
    }

    /// O ganho de um volume, na curva do ouvido (o `MixerCurve` do C#): metade da barra soa como metade do volume.
    fn gain(percent: i32, muted: bool) -> f32 {
        if muted || percent <= 0 {
            0.0
        } else if percent >= 100 {
            1.0
        } else {
            (f64::from(percent) / 100.0).powf(1.66) as f32
        }
    }

    /// O volume da voz, de 0 a 1 (0 com o mudo).
    pub fn voip_gain(&self) -> f32 {
        Self::gain(self.voip_percent, self.voip_muted)
    }

    /// O volume das transmissões que você assiste.
    pub fn streams_gain(&self) -> f32 {
        Self::gain(self.streams_percent, self.streams_muted)
    }

    /// O volume dos sons do app.
    pub fn app_sounds_gain(&self) -> f32 {
        Self::gain(self.app_sounds_percent, self.app_sounds_muted)
    }
}

/// Uma chave de quem transmite fixada na primeira conexão, como fica no arquivo (`TrustedHostKey` do C#).
#[derive(Clone, Debug, PartialEq)]
pub struct StoredHostKey {
    pub key: Option<String>,
    pub last_seen: NetTime,
}

/// Todas as escolhas deste PC. Os nomes seguem os do C# (em `snake_case`); os comentários dizem o que cada uma faz.
#[derive(Clone, Debug, PartialEq)]
pub struct AppSettings {
    /// Escuro (0) ou claro (1).
    pub theme: i32,
    /// (1.4.1) A cor do tema (id de [`color_themes`]), só deste PC. `None`: a menta de sempre.
    pub color_theme: Option<String>,
    /// Seu nome: aparece no chat, na voz e para quem assiste (no começo é o nome do PC).
    pub device_name: String,
    /// A sua foto do perfil (id do arquivo guardado na pasta de imagens). `None`: aparece a inicial do nome.
    pub avatar_id: Option<String>,

    // Presença, atividade, atalhos e avisos (1.7.0)
    pub status: UserStatus,
    pub show_activity: bool,
    pub custom_status: Option<String>,
    /// Minutos sem teclado nem mouse para virar Ausente sozinho. 0 desliga.
    pub auto_idle_minutes: i32,
    pub global_hotkeys: bool,
    pub mute_hotkey: String,
    pub deafen_hotkey: String,
    pub do_not_disturb_hotkey: String,
    pub broadcast_hotkey: String,
    pub notify_direct_messages: bool,
    pub notify_channel_messages: bool,
    pub notify_person_live: bool,
    pub notify_friends: bool,
    pub notify_show_preview: bool,
    pub sound_friend_requests: bool,
    pub sound_critical: bool,
    /// (1.8.0) A chave que cifra o histórico da central de notificações (32 bytes). Gravada cifrada.
    pub notification_history_key: Option<Vec<u8>>,

    // Rede
    pub media_port: i32,
    pub control_port: i32,
    pub discovery_port: i32,
    pub file_port: i32,
    pub firewall_configured: bool,

    // Transmissão
    pub mode: StreamMode,
    pub resolution: String,
    pub fps: i32,
    /// 0 = automático pela tabela de perfis.
    pub bitrate_kbps: i32,
    /// O codec escolhido (0 H.264, 1 HEVC, 2 AV1). `None`: automático.
    pub preferred_codec: Option<i32>,
    pub preferred_encoder: Option<String>,
    pub audio_enabled: bool,
    pub audio_bitrate_kbps: i32,
    pub adaptive_quality: bool,
    pub fec_group_size: i32,

    // Câmera e festa de música
    pub camera_id: Option<String>,
    pub camera_resolution: String,
    pub camera_fps: i32,
    pub music_bitrate_kbps: i32,
    pub camera_with_screen: bool,
    /// "none", "blur" ou "image".
    pub camera_effect: String,
    pub camera_background_image: Option<String>,

    // O que a captura mostra (1.4.0)
    pub capture_show_cursor: bool,
    pub capture_region: Option<RelativeRect>,
    pub mask_notifications: bool,
    pub capture_masks: Vec<RelativeRect>,

    // Som do PC
    pub separate_app_audio: bool,
    pub muted_apps: Vec<MutedApp>,
    pub party_app: Option<MutedApp>,
    pub stream_audio_app: Option<MutedApp>,
    pub keep_stream_volume: bool,

    // Segurança
    /// O PIN para assistir. Gravado cifrado.
    pub pin: Option<String>,
    pub approve_each_viewer: bool,
    /// Quem controla este PC sem perguntar: "chave nome" (a chave pública em base64, conferida pela assinatura).
    pub trusted_controllers: Vec<String>,
    /// Abrir o ScreenFlow como administrador (o Windows pede permissão a cada abertura).
    pub run_as_admin: bool,
    /// Controle remoto pelo ponteiro real, como antes da 2.1.1. Desligado, cada pessoa tem o seu mouse.
    pub shared_pointer: bool,
    /// A tela em inglês. Desligado, português.
    pub english: bool,
    /// (2.1.2) Os atalhos de quem controla outro PC (vazio: o padrão).
    pub control_menu_shortcut: String,
    pub control_exit_shortcut: String,
    pub control_game_shortcut: String,
    /// A versão dos termos de uso que a pessoa aceitou (0: nenhuma).
    pub accepted_terms: i32,
    pub max_viewers: i32,
    pub viewer_controls: bool,
    /// Upload do host em Mbps (medido ou digitado). 0 = desconhecido.
    pub upload_mbps: f64,

    // Viewer
    /// Os últimos endereços digitados (um item nulo do arquivo antigo fica como está, como no C#).
    pub recent_hosts: Vec<Option<String>>,
    pub volume: f64,
    pub show_stats_overlay: bool,
    pub gpu_video_renderer: bool,
    pub player_camera_corner: i32,
    pub player_camera_x: f64,
    pub player_camera_y: f64,
    pub player_camera_width: f64,
    pub system_media_controls: bool,

    // Bandeja
    pub minimize_to_tray: bool,
    pub tray_hint_shown: bool,
    pub show_window_when_session_ends: bool,

    // Sala da rede
    pub instance_id: Option<String>,
    pub microphone_id: Option<String>,
    pub voice_muted: bool,
    pub voice_sounds: bool,
    pub speaker_id: Option<String>,
    pub notification_speaker_id: Option<String>,
    pub stream_speaker_id: Option<String>,
    pub push_to_talk: bool,
    pub push_to_talk_key: String,
    pub voice_sensitivity: f64,
    pub mic_gain_db: f64,
    pub voice_auto_gain: bool,
    pub voice_noise_suppression: bool,
    pub voice_leveler: bool,
    pub message_sounds: bool,
    pub voice_note_speed: f64,
    pub sticker_animate: bool,
    pub sticker_auto_play_sound: bool,
    pub sticker_max_kb: i32,
    pub sticker_max_seconds: i32,
    pub sticker_max_audio_seconds: i32,
    pub mixer: AudioMixerSettings,
    pub room_peers: Vec<String>,
    pub my_channels: Vec<RoomChannel>,
    pub last_text_channel: Option<String>,
    pub last_voice_channel: Option<String>,
    pub last_server_id: Option<Uuid>,
    /// Volume de cada pessoa na voz (id → 0 a 2), na ordem do arquivo.
    pub peer_volumes: Vec<(String, f64)>,
    /// Como cada canal de texto avisa neste PC, na ordem do arquivo.
    pub channel_notifications: Vec<(String, u8)>,

    // Sala privada e moderação (1.4.0)
    pub private_room_code: Option<String>,
    pub private_room_approved_only: bool,
    pub private_room_approved: Vec<String>,
    pub blocked_peers: Vec<String>,

    // Servidor ScreenFlow (1.4.1)
    pub server_role: ServerRole,
    pub server_address: Option<String>,
    pub server_password: Option<String>,
    pub transmit_via_server: bool,
    pub transmit_server: Option<Uuid>,
    /// Onde ficam as câmeras no modo teatro: 0 direita, 1 esquerda, 2 embaixo, 3 em cima.
    pub theater_layout: i32,
    pub hosted_server_name: Option<String>,
    pub hosted_server_password: Option<String>,
    pub direct_identity_key: Option<Vec<u8>>,
    pub direct_history_key: Option<Vec<u8>>,
    pub files_key: Option<Vec<u8>>,
    pub signing_key: Option<Vec<u8>>,
    /// As chaves de quem transmite, fixadas na primeira conexão ("endereço:porta" → chave), na ordem do arquivo.
    /// `None` só quando o arquivo trazia `null` (o C# grava `null` de volta).
    pub trusted_host_keys: Option<Vec<(String, Option<StoredHostKey>)>>,

    // Chat guardado numa pasta (1.3.0)
    pub chat_archive_enabled: bool,
    pub chat_archive_folder: Option<String>,
    pub live_overlay: bool,
    pub single_window: bool,
    pub player_in_own_window: bool,
    pub klipy_api_key: Option<String>,
    pub klipy_customer_id: Option<String>,
    pub chat_channels_width: Option<f64>,
    pub chat_members_width: Option<f64>,
    /// "auto", "radmin", "tailscale" ou "local".
    pub preferred_network: Option<String>,
    pub file_save_folder: Option<String>,
    pub settings_version: i32,

    // Configuração automática e atualização
    pub auto_configured: bool,
    pub last_auto_config: Option<NetTime>,
    pub check_updates_on_start: bool,
    pub skipped_version: Option<String>,
    pub last_update_check: Option<NetTime>,

    // (1.8.0) Chamadas privadas
    pub calls_accept_incoming: bool,
    pub calls_ringtone_muted: bool,

    /// O "volume de quem fala" da 1.4.1 (0 a 1,5), lido uma vez para virar o volume da voz no mixer.
    legacy_voice_volume: Option<f64>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self::with_machine_name(&dotnet::machine_name())
    }
}

impl AppSettings {
    /// Os padrões (o `new AppSettings()` do C#), com o nome do PC dado.
    pub fn with_machine_name(machine: &str) -> Self {
        AppSettings {
            theme: THEME_DARK,
            color_theme: None,
            device_name: machine.to_string(),
            avatar_id: None,
            status: UserStatus::Available,
            show_activity: true,
            custom_status: Some(String::new()),
            auto_idle_minutes: presence::DEFAULT_IDLE_MINUTES,
            global_hotkeys: false,
            mute_hotkey: "Ctrl+Shift+M".into(),
            deafen_hotkey: "Ctrl+Shift+D".into(),
            do_not_disturb_hotkey: String::new(),
            broadcast_hotkey: String::new(),
            notify_direct_messages: true,
            notify_channel_messages: true,
            notify_person_live: true,
            notify_friends: true,
            notify_show_preview: true,
            sound_friend_requests: true,
            sound_critical: true,
            notification_history_key: None,
            media_port: DEFAULT_MEDIA_PORT,
            control_port: DEFAULT_CONTROL_PORT,
            discovery_port: DEFAULT_DISCOVERY_PORT,
            file_port: DEFAULT_FILE_PORT,
            firewall_configured: false,
            mode: StreamMode::Screen,
            resolution: quality::Resolution::p1080().label.to_string(),
            fps: 60,
            bitrate_kbps: 0,
            preferred_codec: None,
            preferred_encoder: None,
            audio_enabled: true,
            audio_bitrate_kbps: 160,
            adaptive_quality: true,
            fec_group_size: 10,
            camera_id: None,
            camera_resolution: quality::Resolution::p1080().label.to_string(),
            camera_fps: 30,
            music_bitrate_kbps: 256,
            camera_with_screen: false,
            camera_effect: "none".into(),
            camera_background_image: None,
            capture_show_cursor: true,
            capture_region: None,
            mask_notifications: false,
            capture_masks: Vec::new(),
            separate_app_audio: true,
            muted_apps: Vec::new(),
            party_app: None,
            stream_audio_app: None,
            keep_stream_volume: true,
            pin: None,
            approve_each_viewer: false,
            trusted_controllers: Vec::new(),
            run_as_admin: true,
            shared_pointer: false,
            english: false,
            control_menu_shortcut: String::new(),
            control_exit_shortcut: String::new(),
            control_game_shortcut: String::new(),
            accepted_terms: 0,
            max_viewers: 20,
            viewer_controls: true,
            upload_mbps: 0.0,
            recent_hosts: Vec::new(),
            volume: 0.8,
            show_stats_overlay: false,
            gpu_video_renderer: true,
            player_camera_corner: 0,
            player_camera_x: -1.0,
            player_camera_y: -1.0,
            player_camera_width: 0.0,
            system_media_controls: true,
            minimize_to_tray: true,
            tray_hint_shown: false,
            show_window_when_session_ends: true,
            instance_id: None,
            microphone_id: None,
            voice_muted: false,
            voice_sounds: true,
            speaker_id: None,
            notification_speaker_id: Some(SAME_AS_VOICE.into()),
            stream_speaker_id: None,
            push_to_talk: false,
            push_to_talk_key: "F8".into(),
            voice_sensitivity: 0.6,
            mic_gain_db: 0.0,
            voice_auto_gain: true,
            voice_noise_suppression: false,
            voice_leveler: true,
            message_sounds: true,
            voice_note_speed: 1.0,
            sticker_animate: true,
            sticker_auto_play_sound: false,
            sticker_max_kb: sticker::DEFAULT_MAX_KB,
            sticker_max_seconds: sticker::DEFAULT_MAX_SECONDS,
            sticker_max_audio_seconds: sticker::DEFAULT_MAX_AUDIO_SECONDS,
            mixer: AudioMixerSettings::default(),
            room_peers: Vec::new(),
            my_channels: Vec::new(),
            last_text_channel: None,
            last_voice_channel: None,
            last_server_id: None,
            peer_volumes: Vec::new(),
            channel_notifications: Vec::new(),
            private_room_code: None,
            private_room_approved_only: false,
            private_room_approved: Vec::new(),
            blocked_peers: Vec::new(),
            server_role: ServerRole::None,
            server_address: None,
            server_password: None,
            transmit_via_server: true,
            transmit_server: None,
            theater_layout: 0,
            hosted_server_name: None,
            hosted_server_password: None,
            direct_identity_key: None,
            direct_history_key: None,
            files_key: None,
            signing_key: None,
            trusted_host_keys: Some(Vec::new()),
            chat_archive_enabled: false,
            chat_archive_folder: None,
            live_overlay: true,
            single_window: false,
            player_in_own_window: false,
            klipy_api_key: None,
            klipy_customer_id: None,
            chat_channels_width: None,
            chat_members_width: None,
            preferred_network: Some("auto".into()),
            file_save_folder: None,
            settings_version: 0,
            auto_configured: false,
            last_auto_config: None,
            check_updates_on_start: true,
            skipped_version: None,
            last_update_check: None,
            calls_accept_incoming: true,
            calls_ringtone_muted: false,
            legacy_voice_volume: None,
        }
    }

    /// O cursor, a região e as áreas tapadas para a captura.
    pub fn capture_area_now(&self) -> CaptureArea {
        let mut masks = Vec::new();
        if self.mask_notifications {
            masks.push(RelativeRect::NOTIFICATIONS);
        }
        masks.extend(self.capture_masks.iter().copied());
        masks.truncate(MAX_MASKS);
        CaptureArea { show_cursor: self.capture_show_cursor, region: self.capture_region, masks }
    }

    /// O id da saída (do Windows) dos avisos: `None` quando é a padrão do Windows.
    pub fn resolve_notification_speaker(&self) -> Option<&str> {
        resolve_speaker(self.notification_speaker_id.as_deref(), self.speaker_id.as_deref())
    }

    /// O id da saída (do Windows) das transmissões: `None` quando é a padrão do Windows.
    pub fn resolve_stream_speaker(&self) -> Option<&str> {
        resolve_speaker(self.stream_speaker_id.as_deref(), self.speaker_id.as_deref())
    }

    /// O endereço do servidor configurado, separado em nome e porta (`None` sem endereço válido).
    pub fn server_endpoint(&self) -> Option<(String, i32)> {
        screenflow_net::local_networks::try_split_host_port(self.server_address.as_deref(), server::DEFAULT_SERVER_CONTROL_PORT)
    }

    pub fn remember_host(&mut self, host: &str) {
        let host = text::trim(host);
        if host.is_empty() {
            return;
        }
        let key = fmt::ordinal_upper(host);
        self.recent_hosts.retain(|h| h.as_deref().map(fmt::ordinal_upper) != Some(key.clone()));
        self.recent_hosts.insert(0, Some(host.to_string()));
        self.recent_hosts.truncate(8);
    }

    /// Arruma o que veio do arquivo (ou da tela) para valores que o app aceita.
    pub fn normalize(&mut self) {
        self.normalize_with(&dotnet::machine_name());
    }

    /// [`Self::normalize`] com o nome do PC dado (os testes usam o nome do PC que gerou os vetores).
    pub fn normalize_with(&mut self, machine: &str) {
        self.media_port = valid_port(self.media_port, DEFAULT_MEDIA_PORT);
        self.control_port = valid_port(self.control_port, DEFAULT_CONTROL_PORT);
        self.discovery_port = valid_port(self.discovery_port, DEFAULT_DISCOVERY_PORT);
        self.file_port = valid_port(self.file_port, DEFAULT_FILE_PORT);
        self.chat_channels_width = chat_columns::clean_channels(self.chat_channels_width);
        self.chat_members_width = chat_columns::clean_members(self.chat_members_width);
        if !quality::FRAME_RATES.contains(&self.fps) {
            self.fps = 60;
        }
        self.resolution = quality::Resolution::from_label(Some(&self.resolution)).label.to_string();
        self.camera_resolution = quality::Resolution::from_label(Some(&self.camera_resolution)).label.to_string();
        if !quality::CAMERA_FRAME_RATES.contains(&self.camera_fps) {
            self.camera_fps = 30;
        }
        self.music_bitrate_kbps = self.music_bitrate_kbps.clamp(audio::MIN_MUSIC_KBPS, audio::MAX_MUSIC_KBPS);
        if text::is_null_or_white_space(self.camera_id.as_deref()) {
            self.camera_id = None;
        }
        if self.camera_effect != "blur" && self.camera_effect != "image" {
            self.camera_effect = "none".into();
        }
        if text::is_null_or_white_space(self.camera_background_image.as_deref()) {
            self.camera_background_image = None;
        }
        if !(0..=2).contains(&self.player_camera_corner) {
            self.player_camera_corner = 0;
        }
        if !self.player_camera_x.is_finite() || !self.player_camera_y.is_finite() || self.player_camera_x < 0.0 || self.player_camera_y < 0.0 {
            self.player_camera_x = -1.0;
            self.player_camera_y = -1.0;
        } else {
            self.player_camera_x = fmt::clamp(self.player_camera_x, 0.0, 1.0);
            self.player_camera_y = fmt::clamp(self.player_camera_y, 0.0, 1.0);
        }
        self.player_camera_width = if self.player_camera_width.is_finite() && self.player_camera_width > 0.0 {
            fmt::clamp(self.player_camera_width, PIP_MIN_FRACTION, PIP_MAX_FRACTION)
        } else {
            0.0
        };
        self.bitrate_kbps = if self.bitrate_kbps <= 0 { 0 } else { self.bitrate_kbps.clamp(1_000, 200_000) };
        self.audio_bitrate_kbps = self.audio_bitrate_kbps.clamp(64, 256);
        self.fec_group_size = self.fec_group_size.clamp(0, 32);
        self.max_viewers = self.max_viewers.clamp(1, 1000);
        self.upload_mbps = fmt::clamp(self.upload_mbps, 0.0, 100_000.0);
        self.volume = fmt::clamp(self.volume, 0.0, 1.0);
        if !screenflow_security::session::is_valid_pin(self.pin.as_deref()) {
            self.pin = None;
        }
        let name = text::trim(&self.device_name).to_string();
        self.device_name = if text::utf16_len(&name) > packet::MAX_NAME_LENGTH {
            text::trim_end(&text::cut_utf16(&name, packet::MAX_NAME_LENGTH)).to_string()
        } else {
            name
        };
        if self.device_name.is_empty() {
            self.device_name = machine.to_string();
        }
        if !blob::is_valid_id(self.avatar_id.as_deref()) {
            self.avatar_id = None;
        }
        if self.instance_id.as_deref().and_then(text::parse_guid_n).is_none() {
            self.instance_id = Some(Uuid::new_v4().simple().to_string());
        }
        if text::is_null_or_white_space(self.microphone_id.as_deref()) {
            self.microphone_id = None;
        }
        if text::is_null_or_white_space(self.speaker_id.as_deref()) || self.speaker_id.as_deref() == Some(SAME_AS_VOICE) {
            self.speaker_id = None;
        }
        if text::is_null_or_white_space(self.notification_speaker_id.as_deref()) {
            self.notification_speaker_id = None;
        }
        if text::is_null_or_white_space(self.stream_speaker_id.as_deref()) {
            self.stream_speaker_id = None;
        }
        if text::is_null_or_white_space(Some(&self.push_to_talk_key)) || text::utf16_len(&self.push_to_talk_key) > 32 {
            self.push_to_talk_key = "F8".into();
        }
        self.auto_idle_minutes = presence::clean_idle_minutes(self.auto_idle_minutes);
        self.mute_hotkey = HotkeySpec::clean(Some(&self.mute_hotkey));
        self.deafen_hotkey = HotkeySpec::clean(Some(&self.deafen_hotkey));
        self.do_not_disturb_hotkey = HotkeySpec::clean(Some(&self.do_not_disturb_hotkey));
        self.broadcast_hotkey = HotkeySpec::clean(Some(&self.broadcast_hotkey));
        self.capture_region = self.capture_region.and_then(|r| r.clean());
        self.capture_masks = self.capture_masks.iter().filter_map(RelativeRect::clean).take(MAX_MASKS - 1).collect();
        self.voice_sensitivity = fmt::clamp(self.voice_sensitivity, 0.0, 1.0);
        let gain = if self.mic_gain_db.is_finite() { fmt::round_to(self.mic_gain_db, 1) } else { 0.0 };
        self.mic_gain_db = fmt::clamp(gain, voice::MIN_MANUAL_GAIN_DB, voice::MAX_MANUAL_GAIN_DB);
        self.voice_note_speed = voice_note::clean_speed(self.voice_note_speed);
        self.sticker_max_kb = self.sticker_max_kb.clamp(sticker::MIN_KB, sticker::MAX_KB);
        self.sticker_max_seconds = self.sticker_max_seconds.clamp(sticker::MIN_SECONDS, sticker::MAX_SECONDS);
        self.sticker_max_audio_seconds = self.sticker_max_audio_seconds.clamp(sticker::MIN_AUDIO_SECONDS, sticker::MAX_AUDIO_SECONDS);
        self.mixer.normalize();
        if RoomInvite::parse(self.private_room_code.as_deref()).is_none() {
            self.private_room_code = None;
        }
        self.private_room_approved = valid_ids(&self.private_room_approved, packet::MAX_ROSTER);
        self.blocked_peers = valid_ids(&self.blocked_peers, 200);
        let mut peers: Vec<String> = Vec::new();
        for peer in &self.room_peers {
            let peer = text::trim(peer);
            let length = text::utf16_len(peer);
            if length == 0 || length > 64 {
                continue;
            }
            let key = fmt::ordinal_upper(peer);
            if peers.iter().any(|p| fmt::ordinal_upper(p) == key) {
                continue;
            }
            peers.push(peer.to_string());
            if peers.len() >= 16 {
                break;
            }
        }
        self.room_peers = peers;
        self.muted_apps = MutedApp::normalize(&self.muted_apps.iter().cloned().map(Some).collect::<Vec<_>>());
        self.party_app = MutedApp::normalize(&[self.party_app.take()]).into_iter().next();
        self.stream_audio_app = MutedApp::normalize(&[self.stream_audio_app.take()]).into_iter().next();
        self.my_channels = channels::normalize(&self.my_channels, channels::MAX_PER_PERSON);
        self.last_text_channel = non_empty(channels::clean_name(RoomChannelKind::Text, self.last_text_channel.as_deref()));
        self.last_voice_channel = non_empty(channels::clean_name(RoomChannelKind::Voice, self.last_voice_channel.as_deref()));
        self.peer_volumes = self
            .peer_volumes
            .iter()
            .filter(|(key, value)| text::parse_guid_n(key).is_some() && value.is_finite() && (value - 1.0).abs() > 0.001)
            .take(256)
            .map(|(key, value)| (key.clone(), fmt::clamp(*value, 0.0, 2.0)))
            .collect();
        self.channel_notifications = channel_notifications::normalize(Some(&self.channel_notifications));
        self.server_address = match self.server_address.as_deref() {
            Some(address) if !text::is_null_or_white_space(Some(address)) && text::utf16_len(text::trim(address)) <= 255 => {
                Some(text::trim(address).to_string())
            }
            _ => None,
        };
        self.server_password = clean_password(self.server_password.take());
        self.hosted_server_password = clean_password(self.hosted_server_password.take());
        self.hosted_server_name = non_empty(text::clean_name(self.hosted_server_name.as_deref()));
        self.color_theme = color_themes::find(self.color_theme.as_deref()).map(|t| t.id.to_string());
        if self.color_theme.as_deref() == Some(color_themes::DEFAULT.id) {
            self.color_theme = None;
        }
        self.chat_archive_folder = match self.chat_archive_folder.as_deref() {
            Some(folder) if !text::is_null_or_white_space(Some(folder)) => {
                let folder = text::trim(folder);
                (text::utf16_len(folder) <= 260 && dotnet::is_path_fully_qualified(folder)).then(|| folder.to_string())
            }
            _ => None,
        };
        if let Some(folder) = self.file_save_folder.as_deref()
            && (text::utf16_len(folder) > 260 || !dotnet::is_path_fully_qualified(folder))
        {
            self.file_save_folder = None;
        }
    }

    /// Ajusta, uma vez, configurações salvas por versões antigas: na 1.3.0 entrar na transmissão deixou de pedir a
    /// aprovação de quem transmite; na 1.5.0 o "volume de quem fala" virou o volume da voz no mixer.
    pub fn migrate(&mut self) -> bool {
        if self.settings_version >= CURRENT_SETTINGS_VERSION {
            return false;
        }
        if self.settings_version < 2 {
            self.approve_each_viewer = false;
        }
        if self.settings_version < 3
            && let Some(volume) = self.legacy_voice_volume.filter(|v| v.is_finite())
        {
            self.mixer.voip_percent = voice::mixer_percent_for(volume);
        }
        self.legacy_voice_volume = None;
        self.settings_version = CURRENT_SETTINGS_VERSION;
        true
    }

    // ───────────────────────── Arquivo ─────────────────────────

    /// Lê o `settings.json` como o `JsonSerializer.Deserialize<AppSettings>` do C#. `Err` quando o C# também não leria
    /// (JSON quebrado, tipo errado num campo, ou algo que faria o `Normalize` do C# quebrar). Não migra nem normaliza.
    pub fn from_json(json: &str) -> Result<Self, String> {
        Self::from_json_with(json, &dotnet::machine_name())
    }

    pub fn from_json_with(json: &str, machine: &str) -> Result<Self, String> {
        let json = json.strip_prefix('\u{FEFF}').unwrap_or(json);
        let document = json_doc::parse_document(json).ok_or("JSON inválido")?;
        let mut s = AppSettings::with_machine_name(machine);
        let fields = match document {
            Json::Null => return Ok(s),
            Json::Object(fields) => fields,
            _ => return Err("o arquivo não é um objeto".into()),
        };
        for (name, value) in &fields {
            s.read_field(name, value).map_err(|_| format!("valor inválido em \"{name}\""))?;
        }
        Ok(s)
    }

    fn read_field(&mut self, name: &str, v: &Json) -> Read<()> {
        match name {
            "Theme" => self.theme = enum_value(v, &[("Dark", 0), ("Light", 1)], i32::MIN as i64, i32::MAX as i64)? as i32,
            "ColorTheme" => self.color_theme = string(v)?,
            "DeviceName" => self.device_name = string(v)?.unwrap_or_default(),
            "AvatarId" => self.avatar_id = string(v)?,
            "Status" => {
                let names = [("Available", 0), ("Idle", 1), ("DoNotDisturb", 2), ("Invisible", 3)];
                self.status = UserStatus::from_byte(enum_value(v, &names, 0, 255)? as u8);
            }
            "ShowActivity" => self.show_activity = boolean(v)?,
            "CustomStatus" => self.custom_status = string(v)?,
            "AutoIdleMinutes" => self.auto_idle_minutes = int(v)?,
            "GlobalHotkeys" => self.global_hotkeys = boolean(v)?,
            "MuteHotkey" => self.mute_hotkey = string(v)?.unwrap_or_default(),
            "DeafenHotkey" => self.deafen_hotkey = string(v)?.unwrap_or_default(),
            "DoNotDisturbHotkey" => self.do_not_disturb_hotkey = string(v)?.unwrap_or_default(),
            "BroadcastHotkey" => self.broadcast_hotkey = string(v)?.unwrap_or_default(),
            "NotifyDirectMessages" => self.notify_direct_messages = boolean(v)?,
            "NotifyChannelMessages" => self.notify_channel_messages = boolean(v)?,
            "NotifyPersonLive" => self.notify_person_live = boolean(v)?,
            "NotifyFriends" => self.notify_friends = boolean(v)?,
            "NotifyShowPreview" => self.notify_show_preview = boolean(v)?,
            "SoundFriendRequests" => self.sound_friend_requests = boolean(v)?,
            "SoundCritical" => self.sound_critical = boolean(v)?,
            "NotificationHistoryKeyProtected" => unprotect_bytes(&string(v)?, &mut self.notification_history_key),
            "MediaPort" => self.media_port = int(v)?,
            "ControlPort" => self.control_port = int(v)?,
            "DiscoveryPort" => self.discovery_port = int(v)?,
            "FilePort" => self.file_port = int(v)?,
            "FirewallConfigured" => self.firewall_configured = boolean(v)?,
            "Mode" => {
                let names = [("Screen", 0), ("Camera", 1), ("AudioOnly", 2)];
                self.mode = StreamMode::from_i32(enum_value(v, &names, i32::MIN as i64, i32::MAX as i64)? as i32).unwrap_or(StreamMode::Screen);
            }
            "Resolution" => self.resolution = string(v)?.unwrap_or_default(),
            "Fps" => self.fps = int(v)?,
            "BitrateKbps" => self.bitrate_kbps = int(v)?,
            "PreferredCodec" => {
                self.preferred_codec = match v {
                    Json::Null => None,
                    _ => Some(enum_value(v, &[("H264", 0), ("Hevc", 1), ("Av1", 2)], i32::MIN as i64, i32::MAX as i64)? as i32),
                }
            }
            "PreferredEncoder" => self.preferred_encoder = string(v)?,
            "AudioEnabled" => self.audio_enabled = boolean(v)?,
            "AudioBitrateKbps" => self.audio_bitrate_kbps = int(v)?,
            "AdaptiveQuality" => self.adaptive_quality = boolean(v)?,
            "FecGroupSize" => self.fec_group_size = int(v)?,
            "CameraId" => self.camera_id = string(v)?,
            "CameraResolution" => self.camera_resolution = string(v)?.unwrap_or_default(),
            "CameraFps" => self.camera_fps = int(v)?,
            "MusicBitrateKbps" => self.music_bitrate_kbps = int(v)?,
            "CameraWithScreen" => self.camera_with_screen = boolean(v)?,
            "CameraEffect" => self.camera_effect = string(v)?.unwrap_or_default(),
            "CameraBackgroundImage" => self.camera_background_image = string(v)?,
            "CaptureShowCursor" => self.capture_show_cursor = boolean(v)?,
            "CaptureRegion" => self.capture_region = rect(v)?,
            "MaskNotifications" => self.mask_notifications = boolean(v)?,
            "CaptureMasks" => self.capture_masks = list(v, rect)?.into_iter().flatten().collect(),
            "SeparateAppAudio" => self.separate_app_audio = boolean(v)?,
            "MutedApps" => self.muted_apps = list(v, app)?.into_iter().flatten().collect(),
            "PartyApp" => self.party_app = app(v)?,
            "StreamAudioApp" => self.stream_audio_app = app(v)?,
            "KeepStreamVolume" => self.keep_stream_volume = boolean(v)?,
            "ApproveEachViewer" => self.approve_each_viewer = boolean(v)?,
            "TrustedControllers" => self.trusted_controllers = list(v, string)?.into_iter().flatten().collect(),
            "RunAsAdmin" => self.run_as_admin = boolean(v)?,
            "SharedPointer" => self.shared_pointer = boolean(v)?,
            "English" => self.english = boolean(v)?,
            "ControlMenuShortcut" => self.control_menu_shortcut = string(v)?.unwrap_or_default(),
            "ControlExitShortcut" => self.control_exit_shortcut = string(v)?.unwrap_or_default(),
            "ControlGameShortcut" => self.control_game_shortcut = string(v)?.unwrap_or_default(),
            "AcceptedTerms" => self.accepted_terms = int(v)?,
            "MaxViewers" => self.max_viewers = int(v)?,
            "ViewerControls" => self.viewer_controls = boolean(v)?,
            "UploadMbps" => self.upload_mbps = double(v)?,
            "RecentHosts" => self.recent_hosts = list(v, string)?,
            "Volume" => self.volume = double(v)?,
            "ShowStatsOverlay" => self.show_stats_overlay = boolean(v)?,
            "GpuVideoRenderer" => self.gpu_video_renderer = boolean(v)?,
            "PlayerCameraCorner" => self.player_camera_corner = int(v)?,
            "PlayerCameraX" => self.player_camera_x = double(v)?,
            "PlayerCameraY" => self.player_camera_y = double(v)?,
            "PlayerCameraWidth" => self.player_camera_width = double(v)?,
            "SystemMediaControls" => self.system_media_controls = boolean(v)?,
            "MinimizeToTray" => self.minimize_to_tray = boolean(v)?,
            "TrayHintShown" => self.tray_hint_shown = boolean(v)?,
            "ShowWindowWhenSessionEnds" => self.show_window_when_session_ends = boolean(v)?,
            "InstanceId" => self.instance_id = string(v)?,
            "MicrophoneId" => self.microphone_id = string(v)?,
            "VoiceMuted" => self.voice_muted = boolean(v)?,
            "VoiceSounds" => self.voice_sounds = boolean(v)?,
            "SpeakerId" => self.speaker_id = string(v)?,
            "NotificationSpeakerId" => self.notification_speaker_id = string(v)?,
            "StreamSpeakerId" => self.stream_speaker_id = string(v)?,
            "PushToTalk" => self.push_to_talk = boolean(v)?,
            "PushToTalkKey" => self.push_to_talk_key = string(v)?.unwrap_or_default(),
            "VoiceSensitivity" => self.voice_sensitivity = double(v)?,
            "MicGainDb" => self.mic_gain_db = double(v)?,
            "VoiceAutoGain" => self.voice_auto_gain = boolean(v)?,
            "VoiceNoiseSuppression" => self.voice_noise_suppression = boolean(v)?,
            "VoiceLeveler" => self.voice_leveler = boolean(v)?,
            "MessageSounds" => self.message_sounds = boolean(v)?,
            "VoiceNoteSpeed" => self.voice_note_speed = double(v)?,
            "StickerAnimate" => self.sticker_animate = boolean(v)?,
            "StickerAutoPlaySound" => self.sticker_auto_play_sound = boolean(v)?,
            "StickerMaxKb" => self.sticker_max_kb = int(v)?,
            "StickerMaxSeconds" => self.sticker_max_seconds = int(v)?,
            "StickerMaxAudioSeconds" => self.sticker_max_audio_seconds = int(v)?,
            "Mixer" => self.mixer = mixer(v)?,
            // Um item nulo faz o `Normalize` do C# quebrar (o arquivo inteiro não vale).
            "RoomPeers" => self.room_peers = list(v, string)?.into_iter().map(|p| p.ok_or(Bad)).collect::<Read<_>>()?,
            "MyChannels" => self.my_channels = list(v, channel)?.into_iter().flatten().flatten().collect(),
            "LastTextChannel" => self.last_text_channel = string(v)?,
            "LastVoiceChannel" => self.last_voice_channel = string(v)?,
            "LastServerId" => self.last_server_id = guid(v)?,
            "PeerVolumes" => self.peer_volumes = dict(v, double)?.unwrap_or_default(),
            "ChannelNotifications" => {
                let byte = |v: &Json| -> Read<u8> { int::<u8>(v) };
                self.channel_notifications = dict(v, byte)?.unwrap_or_default();
            }
            "PrivateRoomApprovedOnly" => self.private_room_approved_only = boolean(v)?,
            "PrivateRoomApproved" => self.private_room_approved = list(v, string)?.into_iter().flatten().collect(),
            "BlockedPeers" => self.blocked_peers = list(v, string)?.into_iter().flatten().collect(),
            "ServerRole" => {
                let names = [("None", 0), ("Join", 1), ("Host", 2)];
                self.server_role = ServerRole::from_i64(enum_value(v, &names, i32::MIN as i64, i32::MAX as i64)?).unwrap_or_default();
            }
            "ServerAddress" => self.server_address = string(v)?,
            "TransmitViaServer" => self.transmit_via_server = boolean(v)?,
            "TransmitServer" => self.transmit_server = guid(v)?,
            "TheaterLayout" => self.theater_layout = int(v)?,
            "HostedServerName" => self.hosted_server_name = string(v)?,
            "PinProtected" => unprotect_text(&string(v)?, &mut self.pin),
            "PrivateRoomCodeProtected" => unprotect_text(&string(v)?, &mut self.private_room_code),
            "ServerPasswordProtected" => unprotect_text(&string(v)?, &mut self.server_password),
            "HostedServerPasswordProtected" => unprotect_text(&string(v)?, &mut self.hosted_server_password),
            "FilesKeyProtected" => unprotect_bytes(&string(v)?, &mut self.files_key),
            "SigningKeyProtected" => unprotect_bytes(&string(v)?, &mut self.signing_key),
            "TrustedHostKeys" => self.trusted_host_keys = dict(v, host_key)?,
            "DirectIdentityProtected" => unprotect_bytes(&string(v)?, &mut self.direct_identity_key),
            "DirectHistoryKeyProtected" => unprotect_bytes(&string(v)?, &mut self.direct_history_key),
            // Até a 1.4.1 os segredos iam em texto puro com o próprio nome: lidos uma vez e nunca mais gravados.
            "Pin" => legacy(string(v)?, &mut self.pin),
            "PrivateRoomCode" => legacy(string(v)?, &mut self.private_room_code),
            "ServerPassword" => legacy(string(v)?, &mut self.server_password),
            "HostedServerPassword" => legacy(string(v)?, &mut self.hosted_server_password),
            "VoiceVolume" => self.legacy_voice_volume = optional(v, double)?,
            "ChatArchiveEnabled" => self.chat_archive_enabled = boolean(v)?,
            "ChatArchiveFolder" => self.chat_archive_folder = string(v)?,
            "LiveOverlay" => self.live_overlay = boolean(v)?,
            "SingleWindow" => self.single_window = boolean(v)?,
            "PlayerInOwnWindow" => self.player_in_own_window = boolean(v)?,
            "KlipyApiKey" => self.klipy_api_key = string(v)?,
            "KlipyCustomerId" => self.klipy_customer_id = string(v)?,
            "ChatChannelsWidth" => self.chat_channels_width = optional(v, double)?,
            "ChatMembersWidth" => self.chat_members_width = optional(v, double)?,
            "PreferredNetwork" => self.preferred_network = string(v)?,
            "FileSaveFolder" => self.file_save_folder = string(v)?,
            "SettingsVersion" => self.settings_version = int(v)?,
            "AutoConfigured" => self.auto_configured = boolean(v)?,
            "LastAutoConfig" => self.last_auto_config = optional(v, time)?,
            "CheckUpdatesOnStart" => self.check_updates_on_start = boolean(v)?,
            "SkippedVersion" => self.skipped_version = string(v)?,
            "LastUpdateCheck" => self.last_update_check = optional(v, time)?,
            "CallsAcceptIncoming" => self.calls_accept_incoming = boolean(v)?,
            "CallsRingtoneMuted" => self.calls_ringtone_muted = boolean(v)?,
            _ => {}
        }
        Ok(())
    }

    /// O arquivo como o `JsonSerializer.Serialize` do C# escreve (indentado, enums pelo nome, segredos cifrados).
    pub fn to_json(&self) -> String {
        let mut w = IndentedWriter::new();
        w.open('{');
        w.raw("Theme", &enum_text(self.theme as i64, &[("Dark", 0), ("Light", 1)]));
        w.text("ColorTheme", self.color_theme.as_deref());
        w.text("DeviceName", Some(&self.device_name));
        w.text("AvatarId", self.avatar_id.as_deref());
        w.text("Status", Some(status_name(self.status)));
        w.bool("ShowActivity", self.show_activity);
        w.text("CustomStatus", self.custom_status.as_deref());
        w.raw("AutoIdleMinutes", &self.auto_idle_minutes.to_string());
        w.bool("GlobalHotkeys", self.global_hotkeys);
        w.text("MuteHotkey", Some(&self.mute_hotkey));
        w.text("DeafenHotkey", Some(&self.deafen_hotkey));
        w.text("DoNotDisturbHotkey", Some(&self.do_not_disturb_hotkey));
        w.text("BroadcastHotkey", Some(&self.broadcast_hotkey));
        w.bool("NotifyDirectMessages", self.notify_direct_messages);
        w.bool("NotifyChannelMessages", self.notify_channel_messages);
        w.bool("NotifyPersonLive", self.notify_person_live);
        w.bool("NotifyFriends", self.notify_friends);
        w.bool("NotifyShowPreview", self.notify_show_preview);
        w.bool("SoundFriendRequests", self.sound_friend_requests);
        w.bool("SoundCritical", self.sound_critical);
        w.text("NotificationHistoryKeyProtected", protect_bytes(self.notification_history_key.as_deref()).as_deref());
        w.raw("MediaPort", &self.media_port.to_string());
        w.raw("ControlPort", &self.control_port.to_string());
        w.raw("DiscoveryPort", &self.discovery_port.to_string());
        w.raw("FilePort", &self.file_port.to_string());
        w.bool("FirewallConfigured", self.firewall_configured);
        w.text("Mode", Some(self.mode.name()));
        w.text("Resolution", Some(&self.resolution));
        w.raw("Fps", &self.fps.to_string());
        w.raw("BitrateKbps", &self.bitrate_kbps.to_string());
        match self.preferred_codec {
            Some(codec) => w.raw("PreferredCodec", &enum_text(codec as i64, &[("H264", 0), ("Hevc", 1), ("Av1", 2)])),
            None => w.raw("PreferredCodec", "null"),
        }
        w.text("PreferredEncoder", self.preferred_encoder.as_deref());
        w.bool("AudioEnabled", self.audio_enabled);
        w.raw("AudioBitrateKbps", &self.audio_bitrate_kbps.to_string());
        w.bool("AdaptiveQuality", self.adaptive_quality);
        w.raw("FecGroupSize", &self.fec_group_size.to_string());
        w.text("CameraId", self.camera_id.as_deref());
        w.text("CameraResolution", Some(&self.camera_resolution));
        w.raw("CameraFps", &self.camera_fps.to_string());
        w.raw("MusicBitrateKbps", &self.music_bitrate_kbps.to_string());
        w.bool("CameraWithScreen", self.camera_with_screen);
        w.text("CameraEffect", Some(&self.camera_effect));
        w.text("CameraBackgroundImage", self.camera_background_image.as_deref());
        w.bool("CaptureShowCursor", self.capture_show_cursor);
        w.key("CaptureRegion");
        write_rect(&mut w, self.capture_region.as_ref());
        w.bool("MaskNotifications", self.mask_notifications);
        w.key("CaptureMasks");
        w.open('[');
        for mask in &self.capture_masks {
            w.item();
            write_rect(&mut w, Some(mask));
        }
        w.close(']');
        w.bool("SeparateAppAudio", self.separate_app_audio);
        w.key("MutedApps");
        w.open('[');
        for app in &self.muted_apps {
            w.item();
            write_app(&mut w, Some(app));
        }
        w.close(']');
        w.key("PartyApp");
        write_app(&mut w, self.party_app.as_ref());
        w.key("StreamAudioApp");
        write_app(&mut w, self.stream_audio_app.as_ref());
        w.bool("KeepStreamVolume", self.keep_stream_volume);
        w.bool("ApproveEachViewer", self.approve_each_viewer);
        // Só quando saem do padrão: o arquivo continua igual ao da 1.8.5 para quem não mexeu.
        if !self.trusted_controllers.is_empty() {
            w.strings("TrustedControllers", &self.trusted_controllers);
        }
        if self.accepted_terms != 0 {
            w.raw("AcceptedTerms", &self.accepted_terms.to_string());
        }
        if !self.run_as_admin {
            w.bool("RunAsAdmin", false);
        }
        if self.shared_pointer {
            w.bool("SharedPointer", true);
        }
        if self.english {
            w.bool("English", true);
        }
        for (name, value) in [
            ("ControlMenuShortcut", &self.control_menu_shortcut),
            ("ControlExitShortcut", &self.control_exit_shortcut),
            ("ControlGameShortcut", &self.control_game_shortcut),
        ] {
            if !value.is_empty() {
                w.text(name, Some(value));
            }
        }
        w.raw("MaxViewers", &self.max_viewers.to_string());
        w.bool("ViewerControls", self.viewer_controls);
        w.raw("UploadMbps", &dotnet::double(self.upload_mbps));
        w.key("RecentHosts");
        w.open('[');
        for host in &self.recent_hosts {
            w.value(&host.as_deref().map_or("null".to_string(), screenflow_room::json::string));
        }
        w.close(']');
        w.raw("Volume", &dotnet::double(self.volume));
        w.bool("ShowStatsOverlay", self.show_stats_overlay);
        w.bool("GpuVideoRenderer", self.gpu_video_renderer);
        w.raw("PlayerCameraCorner", &self.player_camera_corner.to_string());
        w.raw("PlayerCameraX", &dotnet::double(self.player_camera_x));
        w.raw("PlayerCameraY", &dotnet::double(self.player_camera_y));
        w.raw("PlayerCameraWidth", &dotnet::double(self.player_camera_width));
        w.bool("SystemMediaControls", self.system_media_controls);
        w.bool("MinimizeToTray", self.minimize_to_tray);
        w.bool("TrayHintShown", self.tray_hint_shown);
        w.bool("ShowWindowWhenSessionEnds", self.show_window_when_session_ends);
        w.text("InstanceId", self.instance_id.as_deref());
        w.text("MicrophoneId", self.microphone_id.as_deref());
        w.bool("VoiceMuted", self.voice_muted);
        w.bool("VoiceSounds", self.voice_sounds);
        w.text("SpeakerId", self.speaker_id.as_deref());
        w.text("NotificationSpeakerId", self.notification_speaker_id.as_deref());
        w.text("StreamSpeakerId", self.stream_speaker_id.as_deref());
        w.bool("PushToTalk", self.push_to_talk);
        w.text("PushToTalkKey", Some(&self.push_to_talk_key));
        w.raw("VoiceSensitivity", &dotnet::double(self.voice_sensitivity));
        w.raw("MicGainDb", &dotnet::double(self.mic_gain_db));
        w.bool("VoiceAutoGain", self.voice_auto_gain);
        w.bool("VoiceNoiseSuppression", self.voice_noise_suppression);
        w.bool("VoiceLeveler", self.voice_leveler);
        w.bool("MessageSounds", self.message_sounds);
        w.raw("VoiceNoteSpeed", &dotnet::double(self.voice_note_speed));
        w.bool("StickerAnimate", self.sticker_animate);
        w.bool("StickerAutoPlaySound", self.sticker_auto_play_sound);
        w.raw("StickerMaxKb", &self.sticker_max_kb.to_string());
        w.raw("StickerMaxSeconds", &self.sticker_max_seconds.to_string());
        w.raw("StickerMaxAudioSeconds", &self.sticker_max_audio_seconds.to_string());
        w.key("Mixer");
        w.open('{');
        w.raw("VoipPercent", &self.mixer.voip_percent.to_string());
        w.bool("VoipMuted", self.mixer.voip_muted);
        w.raw("StreamsPercent", &self.mixer.streams_percent.to_string());
        w.bool("StreamsMuted", self.mixer.streams_muted);
        w.raw("AppSoundsPercent", &self.mixer.app_sounds_percent.to_string());
        w.bool("AppSoundsMuted", self.mixer.app_sounds_muted);
        w.close('}');
        w.strings("RoomPeers", &self.room_peers);
        w.key("MyChannels");
        w.open('[');
        for channel in &self.my_channels {
            w.item();
            w.open('{');
            w.text("Kind", Some(if channel.kind == RoomChannelKind::Text { "Text" } else { "Voice" }));
            w.text("Name", Some(&channel.name));
            w.close('}');
        }
        w.close(']');
        w.text("LastTextChannel", self.last_text_channel.as_deref());
        w.text("LastVoiceChannel", self.last_voice_channel.as_deref());
        w.text("LastServerId", self.last_server_id.map(|g| g.hyphenated().to_string()).as_deref());
        w.key("PeerVolumes");
        w.open('{');
        for (key, value) in &self.peer_volumes {
            w.raw(key, &dotnet::double(*value));
        }
        w.close('}');
        w.key("ChannelNotifications");
        w.open('{');
        for (key, value) in &self.channel_notifications {
            w.raw(key, &value.to_string());
        }
        w.close('}');
        w.bool("PrivateRoomApprovedOnly", self.private_room_approved_only);
        w.strings("PrivateRoomApproved", &self.private_room_approved);
        w.strings("BlockedPeers", &self.blocked_peers);
        w.text("ServerRole", Some(self.server_role.name()));
        w.text("ServerAddress", self.server_address.as_deref());
        w.bool("TransmitViaServer", self.transmit_via_server);
        w.text("TransmitServer", self.transmit_server.map(|g| g.hyphenated().to_string()).as_deref());
        if self.theater_layout != 0 {
            w.raw("TheaterLayout", &self.theater_layout.to_string());
        }
        w.text("HostedServerName", self.hosted_server_name.as_deref());
        w.text("PinProtected", secret::protect(self.pin.as_deref()).as_deref());
        w.text("PrivateRoomCodeProtected", secret::protect(self.private_room_code.as_deref()).as_deref());
        w.text("ServerPasswordProtected", secret::protect(self.server_password.as_deref()).as_deref());
        w.text("HostedServerPasswordProtected", secret::protect(self.hosted_server_password.as_deref()).as_deref());
        w.text("FilesKeyProtected", protect_bytes(self.files_key.as_deref()).as_deref());
        w.text("SigningKeyProtected", protect_bytes(self.signing_key.as_deref()).as_deref());
        w.key("TrustedHostKeys");
        match &self.trusted_host_keys {
            None => w.value("null"),
            Some(keys) => {
                w.open('{');
                for (address, entry) in keys {
                    w.key(address);
                    match entry {
                        None => w.value("null"),
                        Some(entry) => {
                            w.open('{');
                            w.text("Key", entry.key.as_deref());
                            w.raw("LastSeen", &format!("\"{}\"", entry.last_seen.to_json()));
                            w.close('}');
                        }
                    }
                }
                w.close('}');
            }
        }
        w.text("DirectIdentityProtected", protect_bytes(self.direct_identity_key.as_deref()).as_deref());
        w.text("DirectHistoryKeyProtected", protect_bytes(self.direct_history_key.as_deref()).as_deref());
        w.bool("ChatArchiveEnabled", self.chat_archive_enabled);
        w.text("ChatArchiveFolder", self.chat_archive_folder.as_deref());
        w.bool("LiveOverlay", self.live_overlay);
        w.bool("SingleWindow", self.single_window);
        w.bool("PlayerInOwnWindow", self.player_in_own_window);
        w.text("KlipyApiKey", self.klipy_api_key.as_deref());
        w.text("KlipyCustomerId", self.klipy_customer_id.as_deref());
        w.raw("ChatChannelsWidth", &self.chat_channels_width.map_or("null".into(), dotnet::double));
        w.raw("ChatMembersWidth", &self.chat_members_width.map_or("null".into(), dotnet::double));
        w.text("PreferredNetwork", self.preferred_network.as_deref());
        w.text("FileSaveFolder", self.file_save_folder.as_deref());
        w.raw("SettingsVersion", &self.settings_version.to_string());
        w.bool("AutoConfigured", self.auto_configured);
        w.raw("LastAutoConfig", &self.last_auto_config.map_or("null".into(), |t| format!("\"{}\"", t.to_json())));
        w.bool("CheckUpdatesOnStart", self.check_updates_on_start);
        w.text("SkippedVersion", self.skipped_version.as_deref());
        w.raw("LastUpdateCheck", &self.last_update_check.map_or("null".into(), |t| format!("\"{}\"", t.to_json())));
        w.bool("CallsAcceptIncoming", self.calls_accept_incoming);
        w.bool("CallsRingtoneMuted", self.calls_ringtone_muted);
        w.close('}');
        w.finish()
    }
}

fn resolve_speaker<'a>(choice: Option<&'a str>, voice: Option<&'a str>) -> Option<&'a str> {
    if choice == Some(SAME_AS_VOICE) { voice } else { choice }
}

fn valid_port(port: i32, fallback: i32) -> i32 {
    if (1024..=65535).contains(&port) { port } else { fallback }
}

/// Senha vazia é sem senha; uma senha longa demais (colada errado) também não vale.
fn clean_password(password: Option<String>) -> Option<String> {
    password.filter(|p| !p.is_empty() && text::utf16_len(p) <= MAX_PASSWORD_LENGTH)
}

fn valid_ids(ids: &[String], max: usize) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for id in ids {
        if !text::parse_guid_n(id).is_some_and(|g| !g.is_nil()) {
            continue;
        }
        let key = fmt::ordinal_upper(id);
        if list.iter().any(|existing| fmt::ordinal_upper(existing) == key) {
            continue;
        }
        list.push(id.clone());
        if list.len() >= max {
            break;
        }
    }
    list
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn status_name(status: UserStatus) -> &'static str {
    match status {
        UserStatus::Available => "Available",
        UserStatus::Idle => "Idle",
        UserStatus::DoNotDisturb => "DoNotDisturb",
        UserStatus::Invisible => "Invisible",
    }
}

/// Um enum como o `JsonStringEnumConverter` escreve: o nome, ou o número quando não há nome para ele.
fn enum_text(value: i64, names: &[(&str, i64)]) -> String {
    match names.iter().find(|(_, v)| *v == value) {
        Some((name, _)) => screenflow_room::json::string(name),
        None => value.to_string(),
    }
}

fn protect_bytes(bytes: Option<&[u8]>) -> Option<String> {
    let bytes = bytes.filter(|b| !b.is_empty())?;
    secret::protect(Some(&screenflow_security::b64::encode(bytes)))
}

/// `X = Unprotect(valor) ?? X`: só troca quando o segredo abre.
fn unprotect_text(stored: &Option<String>, target: &mut Option<String>) {
    if let Some(open) = secret::unprotect(stored.as_deref()) {
        *target = Some(open);
    }
}

fn unprotect_bytes(stored: &Option<String>, target: &mut Option<Vec<u8>>) {
    if let Some(bytes) = secret::unprotect(stored.as_deref()).and_then(|text| dotnet::from_base64(&text)) {
        *target = Some(bytes);
    }
}

/// `X ??= valor` (o nome antigo só vale se o novo ainda não trouxe nada).
fn legacy(value: Option<String>, target: &mut Option<String>) {
    if target.is_none() {
        *target = value;
    }
}

fn write_rect(w: &mut IndentedWriter, rect: Option<&RelativeRect>) {
    let Some(rect) = rect else {
        w.value("null");
        return;
    };
    w.open('{');
    w.raw("X", &dotnet::double(rect.x));
    w.raw("Y", &dotnet::double(rect.y));
    w.raw("Width", &dotnet::double(rect.width));
    w.raw("Height", &dotnet::double(rect.height));
    w.close('}');
}

fn write_app(w: &mut IndentedWriter, app: Option<&MutedApp>) {
    let Some(app) = app else {
        w.value("null");
        return;
    };
    w.open('{');
    w.text("Exe", Some(&app.exe));
    w.text("Name", Some(&app.name));
    w.close('}');
}

// ───────────────────────── Leitura como o System.Text.Json ─────────────────────────

struct Bad;
type Read<T> = Result<T, Bad>;

fn string(v: &Json) -> Read<Option<String>> {
    match v {
        Json::Null => Ok(None),
        Json::Text(Ok(s)) => Ok(Some(s.clone())),
        _ => Err(Bad),
    }
}

fn boolean(v: &Json) -> Read<bool> {
    match v {
        Json::Bool(b) => Ok(*b),
        _ => Err(Bad),
    }
}

/// Um número inteiro (sem fração nem expoente) que cabe no tipo.
fn int<T: TryFrom<i64>>(v: &Json) -> Read<T> {
    match v {
        Json::Number(text) => {
            let digits = text.strip_prefix('-').unwrap_or(text);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Bad);
            }
            let value: i64 = text.parse().map_err(|_| Bad)?;
            T::try_from(value).map_err(|_| Bad)
        }
        _ => Err(Bad),
    }
}

fn double(v: &Json) -> Read<f64> {
    match v {
        // Como o .NET (desde o 3.0): um número grande demais vira infinito em vez de erro.
        Json::Number(text) => text.parse::<f64>().map_err(|_| Bad),
        _ => Err(Bad),
    }
}

fn optional<T>(v: &Json, read: impl Fn(&Json) -> Read<T>) -> Read<Option<T>> {
    match v {
        Json::Null => Ok(None),
        _ => read(v).map(Some),
    }
}

/// Um Guid no formato "D" (36 letras, com traços), o único que o `System.Text.Json` aceita.
fn guid(v: &Json) -> Read<Option<Uuid>> {
    match v {
        Json::Null => Ok(None),
        Json::Text(Ok(s)) => {
            let b = s.as_bytes();
            let shape = b.len() == 36 && b.iter().enumerate().all(|(i, &c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() });
            if shape { Uuid::parse_str(s).map(Some).map_err(|_| Bad) } else { Err(Bad) }
        }
        _ => Err(Bad),
    }
}

fn time(v: &Json) -> Read<NetTime> {
    match v {
        Json::Text(Ok(s)) => NetTime::parse_json(s).ok_or(Bad),
        _ => Err(Bad),
    }
}

/// Um enum como o `JsonStringEnumConverter` lê: número (dentro do tipo), ou texto com o nome (sem diferenciar
/// maiúsculas, com espaços em volta e nomes juntados por vírgula) ou com o número.
fn enum_value(v: &Json, names: &[(&str, i64)], min: i64, max: i64) -> Read<i64> {
    let in_range = |n: i64| if (min..=max).contains(&n) { Ok(n) } else { Err(Bad) };
    match v {
        Json::Number(_) => in_range(int::<i64>(v)?),
        Json::Text(Ok(text)) => {
            let trimmed = text.trim();
            let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return in_range(trimmed.parse::<i64>().map_err(|_| Bad)?);
            }
            let list = trimmed.strip_suffix(',').unwrap_or(trimmed);
            if list.is_empty() {
                return Err(Bad);
            }
            let mut total = 0;
            for part in list.split(',') {
                let part = part.trim();
                let (_, value) = names.iter().find(|(name, _)| name.eq_ignore_ascii_case(part)).ok_or(Bad)?;
                total |= value;
            }
            Ok(total)
        }
        _ => Err(Bad),
    }
}

fn list<T>(v: &Json, read: impl Fn(&Json) -> Read<T>) -> Read<Vec<T>> {
    match v {
        Json::Null => Ok(Vec::new()),
        Json::Array(items) => items.iter().map(read).collect(),
        _ => Err(Bad),
    }
}

/// Um dicionário na ordem do arquivo; uma chave repetida troca o valor no lugar da primeira (o indexador do C#).
fn dict<T>(v: &Json, read: impl Fn(&Json) -> Read<T>) -> Read<Option<Vec<(String, T)>>> {
    match v {
        Json::Null => Ok(None),
        Json::Object(fields) => {
            let mut out: Vec<(String, T)> = Vec::new();
            for (key, value) in fields {
                let value = read(value)?;
                match out.iter_mut().find(|(k, _)| k == key) {
                    Some(entry) => entry.1 = value,
                    None => out.push((key.clone(), value)),
                }
            }
            Ok(Some(out))
        }
        _ => Err(Bad),
    }
}

fn fields(v: &Json) -> Read<Option<&[(String, Json)]>> {
    match v {
        Json::Null => Ok(None),
        Json::Object(fields) => Ok(Some(fields)),
        _ => Err(Bad),
    }
}

fn rect(v: &Json) -> Read<Option<RelativeRect>> {
    let Some(fields) = fields(v)? else { return Ok(None) };
    let mut r = RelativeRect::new(0.0, 0.0, 0.0, 0.0);
    for (name, value) in fields {
        match name.as_str() {
            "X" => r.x = double(value)?,
            "Y" => r.y = double(value)?,
            "Width" => r.width = double(value)?,
            "Height" => r.height = double(value)?,
            _ => {}
        }
    }
    Ok(Some(r))
}

fn app(v: &Json) -> Read<Option<MutedApp>> {
    let Some(fields) = fields(v)? else { return Ok(None) };
    let mut app = MutedApp::new("", "");
    for (name, value) in fields {
        match name.as_str() {
            "Exe" => app.exe = string(value)?.unwrap_or_default(),
            "Name" => app.name = string(value)?.unwrap_or_default(),
            _ => {}
        }
    }
    Ok(Some(app))
}

/// Um canal criado; `Some(None)` quando o tipo não existe (o `Normalize` do C# tira ele da lista).
fn channel(v: &Json) -> Read<Option<Option<RoomChannel>>> {
    let Some(fields) = fields(v)? else { return Ok(None) };
    let mut kind = 0u8;
    let mut name = String::new();
    for (key, value) in fields {
        match key.as_str() {
            "Kind" => kind = enum_value(value, &[("Text", 1), ("Voice", 2)], 0, 255)? as u8,
            "Name" => name = string(value)?.unwrap_or_default(),
            _ => {}
        }
    }
    Ok(Some(RoomChannelKind::from_byte(kind).map(|kind| RoomChannel::new(kind, name))))
}

fn host_key(v: &Json) -> Read<Option<StoredHostKey>> {
    let Some(fields) = fields(v)? else { return Ok(None) };
    let mut entry = StoredHostKey { key: None, last_seen: NetTime::MIN };
    for (name, value) in fields {
        match name.as_str() {
            "Key" => entry.key = string(value)?,
            "LastSeen" => entry.last_seen = time(value)?,
            _ => {}
        }
    }
    Ok(Some(entry))
}

fn mixer(v: &Json) -> Read<AudioMixerSettings> {
    let mut mixer = AudioMixerSettings::default();
    let Some(fields) = fields(v)? else { return Ok(mixer) };
    for (name, value) in fields {
        match name.as_str() {
            "VoipPercent" => mixer.voip_percent = int(value)?,
            "VoipMuted" => mixer.voip_muted = boolean(value)?,
            "StreamsPercent" => mixer.streams_percent = int(value)?,
            "StreamsMuted" => mixer.streams_muted = boolean(value)?,
            "AppSoundsPercent" => mixer.app_sounds_percent = int(value)?,
            "AppSoundsMuted" => mixer.app_sounds_muted = boolean(value)?,
            _ => {}
        }
    }
    Ok(mixer)
}

// ───────────────────────── O arquivo no disco ─────────────────────────

/// O `settings.json` no disco: lê uma vez ao abrir (guardando uma cópia do arquivo que não abriu) e grava por inteiro
/// num `.tmp` trocado de uma vez. Porta de `SettingsStore`.
pub struct SettingsStore {
    path: PathBuf,
    gate: Mutex<()>,
    pub current: AppSettings,
    pub is_first_run: bool,
    /// O arquivo de configurações não abriu e foi copiado para cá antes do app usar os padrões.
    pub recovered_copy: Option<PathBuf>,
}

impl SettingsStore {
    /// O arquivo na pasta de dados (`%LOCALAPPDATA%\ScreenFlow\settings.json`).
    pub fn open_default() -> Self {
        Self::open(&data_directory().join("settings.json"))
    }

    pub fn open(path: &Path) -> Self {
        Self::open_with(path, &dotnet::machine_name())
    }

    pub fn open_with(path: &Path, machine: &str) -> Self {
        let mut store = SettingsStore { path: path.to_path_buf(), gate: Mutex::new(()), current: AppSettings::with_machine_name(machine), is_first_run: false, recovered_copy: None };
        store.current = store.load(machine);
        store.is_first_run = !path.exists();
        store
    }

    pub fn file_path(&self) -> &Path {
        &self.path
    }

    fn load(&mut self, machine: &str) -> AppSettings {
        if self.path.exists() {
            let result = fs::read(&self.path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| AppSettings::from_json_with(&String::from_utf8_lossy(&bytes), machine));
            match result {
                Ok(mut loaded) => {
                    if loaded.migrate() {
                        log::info(&format!("Configurações atualizadas para a versão {CURRENT_SETTINGS_VERSION}."));
                    }
                    loaded.normalize_with(machine);
                    return loaded;
                }
                Err(error) => {
                    self.recovered_copy = self.preserve_invalid();
                    let copy = self.recovered_copy.as_ref().map_or(String::new(), |c| format!(" O arquivo antigo foi guardado em {}.", c.display()));
                    log::warn(&format!("Configurações inválidas, usando o padrão: {error}{copy}"));
                }
            }
        }
        let mut settings = AppSettings::with_machine_name(machine);
        settings.settings_version = CURRENT_SETTINGS_VERSION;
        settings.normalize_with(machine);
        settings
    }

    /// Copia o arquivo que não abriu para "settings.invalido-AAAAMMDD-HHMMSS.json", ao lado dele.
    fn preserve_invalid(&self) -> Option<PathBuf> {
        let folder = self.path.parent().map_or(PathBuf::from("."), Path::to_path_buf);
        let name = self.path.file_stem().map_or("settings".into(), |s| s.to_string_lossy().to_string());
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut copy = folder.join(format!("{name}.invalido-{stamp}.json"));
        let mut n = 2;
        while copy.exists() {
            copy = folder.join(format!("{name}.invalido-{stamp}-{n}.json"));
            n += 1;
        }
        match fs::copy(&self.path, &copy) {
            Ok(_) => Some(copy),
            Err(error) => {
                log::warn(&format!("Não deu para guardar a cópia das configurações inválidas: {error}"));
                None
            }
        }
    }

    /// Normaliza e grava as configurações atuais.
    pub fn save(&mut self) -> io::Result<()> {
        let _gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        self.current.normalize();
        let temp = PathBuf::from(format!("{}.tmp", self.path.display()));
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&temp, self.current.to_json())?;
        fs::rename(&temp, &self.path)
    }
}

/// A pasta de dados do ScreenFlow (`%LOCALAPPDATA%\ScreenFlow`; sem ela, a pasta temporária).
pub fn data_directory() -> PathBuf {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(std::env::temp_dir);
    let path = root.join("ScreenFlow");
    let _ = fs::create_dir_all(&path);
    path
}

#[cfg(test)]
mod update_tests {
    use super::*;

    /// Numa atualização o instalador não pede nada: papel, endereço e senha ficam como estavam.
    #[test]
    fn an_update_without_requests_keeps_the_server_login() {
        let mut settings = AppSettings::with_machine_name("PC");
        settings.server_role = ServerRole::Join;
        settings.server_address = Some("meu-servidor".into());
        settings.server_password = Some("minha-senha".into());
        let before = settings.clone();
        assert!(!crate::startup::StartupOptions::default().apply(&mut settings));
        assert_eq!(settings, before);
        // O mesmo protetor que o app registra ao abrir.
        #[cfg(windows)]
        screenflow_security::secret::register(Some(std::sync::Arc::new(screenflow_security::secret::Dpapi)));
        let again = AppSettings::from_json_with(&settings.to_json(), "PC").unwrap();
        assert_eq!((again.server_role, again.server_address), (before.server_role, before.server_address));
        // A senha é guardada protegida pelo Windows (fora dele não há com o que proteger).
        if cfg!(windows) {
            assert_eq!(again.server_password, before.server_password);
        }
    }
}
