//! Mensagens do canal de controle TCP (porta 47801): JSON com o tipo em `"t"`, precedido de 4 bytes (big-endian) de tamanho.
//! Porta de `Protocol/ControlMessages.cs`. Igual ao System.Text.Json do C#: nomes em camelCase, enums como texto (lidos
//! também como número), nulos escritos, campo ausente vira o valor padrão, campo desconhecido é ignorado e um tipo
//! desconhecido vira [`Received::Unknown`] em vez de derrubar a conexão.

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

// ───────────────────────── enums com texto ─────────────────────────

macro_rules! text_enum {
    ($name:ident { $($variant:ident = $value:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub enum $name { #[default] $($variant),+ }

        impl $name {
            pub fn name(self) -> &'static str { match self { $(Self::$variant => stringify!($variant)),+ } }
            pub fn from_i64(value: i64) -> Option<Self> { match value { $($value => Some(Self::$variant),)+ _ => None } }
            pub fn from_name(text: &str) -> Option<Self> {
                $(if text.eq_ignore_ascii_case(stringify!($variant)) { return Some(Self::$variant); })+
                None
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.name()) }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                match serde_json::Value::deserialize(d)? {
                    serde_json::Value::String(text) => Self::from_name(&text).ok_or_else(|| de::Error::custom("valor de enum desconhecido")),
                    serde_json::Value::Number(n) => n.as_i64().and_then(Self::from_i64).ok_or_else(|| de::Error::custom("número de enum inválido")),
                    _ => Err(de::Error::custom("enum precisa ser texto ou número")),
                }
            }
        }
    };
}

text_enum!(VideoCodec { H264 = 0, Hevc = 1, Av1 = 2 });
text_enum!(StreamMode { Screen = 0, Camera = 1, AudioOnly = 2 });

// ───────────────────────── números e nulos como o C# ─────────────────────────

/// O C# escreve `12` para o double 12.0 (e o Rust escreveria `12.0`).
fn ser_f64<S: Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 { s.serialize_i64(*value as i64) } else { s.serialize_f64(*value) }
}

fn ser_opt_f64<S: Serializer>(value: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(v) => ser_f64(v, s),
        None => s.serialize_none(),
    }
}

/// `null` numa lista vira lista vazia (o C# ficaria com null).
fn de_vec<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

fn de_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

// ───────────────────────── mensagens ─────────────────────────

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hello {
    pub protocol: i32,
    #[serde(deserialize_with = "de_string")] pub app_version: String,
    #[serde(deserialize_with = "de_string")] pub viewer_name: String,
    #[serde(deserialize_with = "de_vec")] pub decoders: Vec<VideoCodec>,
    pub max_width: i32,
    pub max_height: i32,
    pub max_fps: i32,
    pub udp_port: i32,
    #[serde(deserialize_with = "de_string")] pub public_key: String,
    pub features: Option<Vec<String>>,
    pub stream_id: Option<String>,
}

impl Hello {
    pub fn supports(&self, feature: &str) -> bool {
        self.features.iter().flatten().any(|f| f.eq_ignore_ascii_case(feature))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Publish {
    pub protocol: i32,
    #[serde(deserialize_with = "de_string")] pub app_version: String,
    #[serde(deserialize_with = "de_string")] pub host_name: String,
    #[serde(deserialize_with = "de_string")] pub stream_id: String,
    #[serde(deserialize_with = "de_string")] pub public_key: String,
    pub mode: StreamMode,
    pub camera_overlay: bool,
    pub audio_enabled: bool,
    /// (2.0.3) O que quem transmite aceita além do básico (`relay-control`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
}

impl Default for Publish {
    fn default() -> Self {
        Self { protocol: 0, app_version: String::new(), host_name: String::new(), stream_id: String::new(), public_key: String::new(),
            mode: StreamMode::Screen, camera_overlay: false, audio_enabled: true, features: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PublishAccepted {
    #[serde(deserialize_with = "de_string")] pub server_name: String,
    #[serde(deserialize_with = "de_string")] pub server_version: String,
    /// (2.0.3) O que o servidor faz além do básico (`relay-control`: repassa o controle remoto).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Audience {
    pub viewers: i32,
    #[serde(deserialize_with = "de_vec")] pub names: Vec<String>,
    #[serde(deserialize_with = "de_vec")] pub decoders: Vec<VideoCodec>,
    pub max_width: i32,
    pub max_height: i32,
    pub max_fps: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Challenge {
    #[serde(deserialize_with = "de_string")] pub host_name: String,
    #[serde(deserialize_with = "de_string")] pub public_key: String,
    #[serde(deserialize_with = "de_string")] pub nonce: String,
    pub pin_required: bool,
    pub members_only: bool,
    pub host_key: Option<String>,
    pub host_signature: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Auth {
    #[serde(deserialize_with = "de_string")] pub proof: String,
    pub member: Option<String>,
    pub member_key: Option<String>,
    pub member_signature: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingApproval {
    #[serde(deserialize_with = "de_string")] pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamConfig {
    pub codec: VideoCodec,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub bitrate_kbps: i32,
    pub audio_enabled: bool,
    pub audio_sample_rate: i32,
    pub audio_channels: i32,
    #[serde(deserialize_with = "de_string")] pub encoder_name: String,
    #[serde(deserialize_with = "de_string")] pub reason: String,
    pub video_enabled: bool,
    pub mode: StreamMode,
    pub camera_overlay: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self { codec: VideoCodec::H264, width: 0, height: 0, fps: 0, bitrate_kbps: 0, audio_enabled: false, audio_sample_rate: 0, audio_channels: 0,
            encoder_name: String::new(), reason: String::new(), video_enabled: true, mode: StreamMode::Screen, camera_overlay: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Welcome {
    #[serde(deserialize_with = "de_string")] pub host_name: String,
    #[serde(deserialize_with = "de_string")] pub session_salt: String,
    pub media_port: i32,
    pub stream: StreamConfig,
    pub features: Option<Vec<String>>,
}

impl Welcome {
    pub fn supports(&self, feature: &str) -> bool {
        self.features.iter().flatten().any(|f| f.eq_ignore_ascii_case(feature))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rejected {
    #[serde(deserialize_with = "de_string")] pub code: String,
    #[serde(deserialize_with = "de_string")] pub message: String,
}

impl Rejected {
    pub const VERSION_MISMATCH: &str = "version";
    pub const WRONG_PIN: &str = "pin";
    pub const DENIED: &str = "denied";
    pub const NO_CODEC: &str = "codec";
    pub const BUSY: &str = "busy";
    pub const THROTTLED: &str = "throttled";
    pub const NOT_FOUND: &str = "notfound";
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ping {
    pub viewer_time_us: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pong {
    pub viewer_time_us: i64,
    pub host_time_us: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stats {
    #[serde(serialize_with = "ser_f64")] pub loss_rate: f64,
    #[serde(serialize_with = "ser_f64")] pub round_trip_ms: f64,
    #[serde(serialize_with = "ser_f64")] pub received_kbps: f64,
    #[serde(serialize_with = "ser_f64")] pub decode_fps: f64,
    #[serde(serialize_with = "ser_f64")] pub latency_ms: f64,
    #[serde(serialize_with = "ser_f64")] pub jitter_ms: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Nack {
    pub frame_id: u32,
    #[serde(deserialize_with = "de_vec")] pub missing: Vec<u16>,
    pub track: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeyframeRequest {
    #[serde(deserialize_with = "de_string")] pub reason: String,
    pub track: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BandwidthTestRequest {
    pub seconds: i32,
    pub target_mbps: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BandwidthTestResult {
    #[serde(serialize_with = "ser_f64")] pub received_mbps: f64,
    #[serde(serialize_with = "ser_f64")] pub loss_rate: f64,
    pub seconds: i32,
}

/// Despedida. Desde a 1.5.0 diz se quem assiste pode esperar o host voltar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bye {
    pub reason: String,
    pub code: Option<String>,
    pub resume_seconds: i32,
    pub next_mode: Option<StreamMode>,
}

impl Bye {
    pub const ENDED: &str = "ended";
    pub const SWITCHING: &str = "switch";
    pub const REMOVED: &str = "removed";
    pub const SERVER_STOPPED: &str = "server";
    pub const MAX_RESUME_SECONDS: i32 = 600;
    pub const ENDED_RESUME_SECONDS: i32 = 180;
    pub const SWITCH_RESUME_SECONDS: i32 = 45;

    pub fn can_resume(&self) -> bool {
        self.resume_seconds > 0 && !matches!(self.code.as_deref(), Some(Self::REMOVED | Self::SERVER_STOPPED))
    }

    pub fn resume_window(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.resume_seconds.clamp(0, Self::MAX_RESUME_SECONDS) as u64)
    }
}

/// Como o C# manda: com as propriedades calculadas `canResume` e `resumeWindow` ("hh:mm:ss").
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ByeWire {
    #[serde(deserialize_with = "de_string")] reason: String,
    code: Option<String>,
    resume_seconds: i32,
    next_mode: Option<StreamMode>,
    #[serde(skip_deserializing)] can_resume: bool,
    #[serde(skip_deserializing)] resume_window: String,
}

impl Serialize for Bye {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let window = self.resume_window().as_secs();
        ByeWire {
            reason: self.reason.clone(), code: self.code.clone(), resume_seconds: self.resume_seconds, next_mode: self.next_mode,
            can_resume: self.can_resume(), resume_window: format!("{:02}:{:02}:{:02}", window / 3600, window / 60 % 60, window % 60),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Bye {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = ByeWire::deserialize(d)?;
        Ok(Self { reason: wire.reason, code: wire.code, resume_seconds: wire.resume_seconds, next_mode: wire.next_mode })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteQuality {
    #[serde(deserialize_with = "de_string")] pub resolution: String,
    pub fps: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteState {
    pub can_change_quality: bool,
    pub can_control_media: bool,
    pub can_choose_apps: bool,
    #[serde(deserialize_with = "de_vec")] pub resolutions: Vec<String>,
    #[serde(deserialize_with = "de_vec")] pub frame_rates: Vec<i32>,
    #[serde(deserialize_with = "de_vec")] pub camera_qualities: Vec<RemoteQuality>,
    #[serde(deserialize_with = "de_string")] pub resolution: String,
    pub fps: i32,
    pub adaptive: bool,
}

impl Default for RemoteState {
    /// O mesmo que `RemoteStateMessage.Disabled`.
    fn default() -> Self {
        Self { can_change_quality: false, can_control_media: false, can_choose_apps: false, resolutions: Vec::new(), frame_rates: Vec::new(),
            camera_qualities: Vec::new(), resolution: String::new(), fps: 0, adaptive: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaState {
    #[serde(deserialize_with = "de_string")] pub app_name: String,
    #[serde(deserialize_with = "de_string")] pub title: String,
    #[serde(deserialize_with = "de_string")] pub artist: String,
    pub playing: bool,
    #[serde(serialize_with = "ser_f64")] pub position_seconds: f64,
    #[serde(serialize_with = "ser_f64")] pub duration_seconds: f64,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_play_pause: bool,
    pub can_seek: bool,
    pub cover: Option<String>,
    pub session_key: Option<String>,
    #[serde(serialize_with = "ser_f64")] pub seek_start_seconds: f64,
    #[serde(serialize_with = "ser_f64")] pub seek_end_seconds: f64,
    pub live: bool,
    pub no_seek: Option<String>,
    #[serde(serialize_with = "ser_opt_f64")] pub volume: Option<f64>,
}

impl MediaState {
    pub fn available(&self) -> bool {
        !self.app_name.is_empty() || !self.title.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteAudioApp {
    #[serde(deserialize_with = "de_string")] pub exe: String,
    #[serde(deserialize_with = "de_string")] pub name: String,
    pub excluded: bool,
    pub playing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioApps {
    #[serde(deserialize_with = "de_vec")] pub apps: Vec<RemoteAudioApp>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityRequest {
    #[serde(deserialize_with = "de_string")] pub resolution: String,
    pub fps: i32,
    pub adaptive: bool,
    pub from: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaCommand {
    #[serde(deserialize_with = "de_string")] pub command: String,
    #[serde(serialize_with = "ser_f64")] pub position_seconds: f64,
    pub request_id: i64,
    pub session_key: Option<String>,
    #[serde(serialize_with = "ser_f64")] pub delta_seconds: f64,
    pub from: Option<String>,
}

impl MediaCommand {
    pub const PLAY_PAUSE: &str = "playpause";
    pub const PREVIOUS: &str = "previous";
    pub const NEXT: &str = "next";
    pub const SEEK: &str = "seek";
    pub const SET_VOLUME: &str = "volume";
    pub const SKIP_BY: &str = "skip";
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaCommandResult {
    pub request_id: i64,
    #[serde(deserialize_with = "de_string")] pub command: String,
    #[serde(deserialize_with = "de_string")] pub outcome: String,
    #[serde(serialize_with = "ser_f64")] pub position_seconds: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioAppsRequest {
    #[serde(deserialize_with = "de_vec")] pub excluded: Vec<String>,
    pub from: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ControlGrant {
    pub scope: i32,
    pub note: Option<String>,
    /// (2.0.3) Quem transmite entende o movimento relativo do mouse (o modo de jogo).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub relative_mouse: bool,
    /// (2.1.2) Quem transmite aceita colar o que foi copiado no PC de quem controla.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clipboard: bool,
}

impl ControlGrant {
    pub const NOTE_NO_GAMEPAD_DRIVER: &str = "no-gamepad-driver";
    pub const NOTE_NOT_ALLOWED: &str = "not-allowed";
    pub const NOTE_DENIED: &str = "denied";
    /// (2.0.3) Só em quem assiste: a chave que respondeu não é a que este PC guardou de quem transmite.
    pub const NOTE_KEY_CHANGED: &str = "key-changed";
}

/// (2.0.3) A vibração que o jogo pediu ao controle virtual (motor pesado e motor leve). Zeros: parar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rumble {
    pub large: u8,
    pub small: u8,
}

/// Pedido para controlar o PC de quem transmite.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlRequest {
    pub wants_gamepad: bool,
    pub scope: Option<i32>,
}

impl ControlRequest {
    /// O que foi pedido, dentro do que existe (mouse 1, teclado 2, controle de jogo 4).
    pub fn requested_scope(&self) -> i32 {
        match self.scope {
            Some(scope) => scope & 7,
            None => 1 | 2 | if self.wants_gamepad { 4 } else { 0 },
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ControlRequestWire {
    wants_gamepad: bool,
    scope: Option<i32>,
    #[serde(skip_deserializing)] requested_scope: i32,
}

impl Serialize for ControlRequest {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        ControlRequestWire { wants_gamepad: self.wants_gamepad, scope: self.scope, requested_scope: self.requested_scope() }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for ControlRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = ControlRequestWire::deserialize(d)?;
        Ok(Self { wants_gamepad: wire.wants_gamepad, scope: wire.scope })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ControlInput {
    pub sequence: i64,
    #[serde(deserialize_with = "de_string")] pub data: String,
}

/// (2.0.3) Um quadro do controle remoto que o servidor só repassa: o conteúdo é cifrado entre as duas pontas. `peer`
/// diz de qual pessoa é (um número do servidor); quem assiste manda vazio.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tunnel {
    #[serde(deserialize_with = "de_string")] pub peer: String,
    #[serde(deserialize_with = "de_string")] pub data: String,
}

/// Todas as mensagens que esta versão conhece, com o `"t"` de cada uma.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum ControlMessage {
    #[serde(rename = "hello")] Hello(Hello),
    #[serde(rename = "challenge")] Challenge(Challenge),
    #[serde(rename = "auth")] Auth(Auth),
    #[serde(rename = "welcome")] Welcome(Welcome),
    #[serde(rename = "rejected")] Rejected(Rejected),
    #[serde(rename = "pending")] PendingApproval(PendingApproval),
    #[serde(rename = "config")] StreamConfig(StreamConfig),
    #[serde(rename = "ping")] Ping(Ping),
    #[serde(rename = "pong")] Pong(Pong),
    #[serde(rename = "stats")] Stats(Stats),
    #[serde(rename = "nack")] Nack(Nack),
    #[serde(rename = "keyframe")] KeyframeRequest(KeyframeRequest),
    #[serde(rename = "bwtest")] BandwidthTestRequest(BandwidthTestRequest),
    #[serde(rename = "bwresult")] BandwidthTestResult(BandwidthTestResult),
    #[serde(rename = "bye")] Bye(Bye),
    #[serde(rename = "remote")] RemoteState(RemoteState),
    #[serde(rename = "media")] MediaState(MediaState),
    #[serde(rename = "apps")] AudioApps(AudioApps),
    #[serde(rename = "setquality")] QualityRequest(QualityRequest),
    #[serde(rename = "mediacmd")] MediaCommand(MediaCommand),
    #[serde(rename = "setapps")] AudioAppsRequest(AudioAppsRequest),
    #[serde(rename = "mediaresult")] MediaCommandResult(MediaCommandResult),
    #[serde(rename = "publish")] Publish(Publish),
    #[serde(rename = "published")] PublishAccepted(PublishAccepted),
    #[serde(rename = "audience")] Audience(Audience),
    #[serde(rename = "ctlgrant")] ControlGrant(ControlGrant),
    #[serde(rename = "ctlask")] ControlRequest(ControlRequest),
    #[serde(rename = "ctlinput")] ControlInput(ControlInput),
    #[serde(rename = "tunnel")] Tunnel(Tunnel),
    #[serde(rename = "rumble")] Rumble(Rumble),
    /// (2.1.2) Um pedaço do que quem controla vai colar; `data` como em [`ControlInput`]. Versões antigas ignoram.
    #[serde(rename = "ctlclip")] ControlClipboard(ControlInput),
}

const KNOWN_TYPES: &[&str] = &[
    "hello", "challenge", "auth", "welcome", "rejected", "pending", "config", "ping", "pong", "stats", "nack", "keyframe", "bwtest",
    "bwresult", "bye", "remote", "media", "apps", "setquality", "mediacmd", "setapps", "mediaresult", "publish", "published", "audience",
    "ctlgrant", "ctlask", "ctlinput", "ctlclip",
];

/// O que chegou: uma mensagem conhecida, ou o tipo de uma mensagem de versão mais nova (lida e ignorada).
#[derive(Clone, Debug, PartialEq)]
pub enum Received {
    Message(ControlMessage),
    Unknown(String),
}

#[derive(Debug)]
pub enum FramingError {
    Io(std::io::Error),
    /// Tamanho anunciado fora do teto (ou zero/negativo).
    BadLength(i32),
    Json(serde_json::Error),
}

impl From<std::io::Error> for FramingError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub mod framing {
    use super::*;

    pub const MAXIMUM_MESSAGE_BYTES: usize = 256 * 1024;
    /// Teto antes da autenticação (Hello, Challenge, Auth, Publish, Welcome).
    pub const HANDSHAKE_MAXIMUM_MESSAGE_BYTES: usize = 16 * 1024;
    const READ_CHUNK_BYTES: usize = 16 * 1024;

    pub fn to_json(message: &ControlMessage) -> Vec<u8> {
        serde_json::to_vec(message).expect("mensagem sempre serializa")
    }

    /// `[tamanho (4, big-endian)][JSON]`.
    pub fn serialize(message: &ControlMessage) -> Vec<u8> {
        let json = to_json(message);
        let mut frame = Vec::with_capacity(4 + json.len());
        frame.extend_from_slice(&(json.len() as i32).to_be_bytes());
        frame.extend_from_slice(&json);
        frame
    }

    /// Um tipo desconhecido vira [`Received::Unknown`]; um JSON quebrado (ou um tipo conhecido malformado) é erro.
    pub fn deserialize(json: &[u8]) -> Result<Received, serde_json::Error> {
        match serde_json::from_slice::<ControlMessage>(json) {
            Ok(message) => Ok(Received::Message(message)),
            Err(error) => match unknown_type(json) {
                Some(kind) => Ok(Received::Unknown(kind)),
                None => Err(error),
            },
        }
    }

    fn unknown_type(json: &[u8]) -> Option<String> {
        let value: serde_json::Value = serde_json::from_slice(json).ok()?;
        let kind = value.as_object()?.get("t")?.as_str()?;
        (!kind.is_empty() && kind.len() <= 64 && !KNOWN_TYPES.contains(&kind)).then(|| kind.to_string())
    }

    pub fn write(stream: &mut impl Write, message: &ControlMessage) -> std::io::Result<()> {
        stream.write_all(&serialize(message))?;
        stream.flush()
    }

    /// Lê uma mensagem de no máximo `maximum_bytes`. O corpo cresce conforme os bytes chegam, não pelo tamanho anunciado.
    pub fn read(stream: &mut impl Read, maximum_bytes: usize) -> Result<Received, FramingError> {
        let maximum = maximum_bytes.clamp(1, MAXIMUM_MESSAGE_BYTES);
        let mut header = [0u8; 4];
        stream.read_exact(&mut header)?;
        let length = i32::from_be_bytes(header);
        if length <= 0 || length as usize > maximum {
            return Err(FramingError::BadLength(length));
        }
        let length = length as usize;
        let mut body = Vec::with_capacity(length.min(READ_CHUNK_BYTES));
        let mut chunk = [0u8; 4096];
        while body.len() < length {
            let wanted = (length - body.len()).min(chunk.len());
            let count = stream.read(&mut chunk[..wanted])?;
            if count == 0 {
                return Err(FramingError::Io(std::io::ErrorKind::UnexpectedEof.into()));
            }
            body.extend_from_slice(&chunk[..count]);
        }
        deserialize(&body).map_err(FramingError::Json)
    }
}
