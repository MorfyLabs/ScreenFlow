//! O que o app conversa com a parte do Windows que vive fora da janela: o ícone perto do relógio (e o menu dele), os
//! avisos do Windows, os atalhos globais e a presença. Aqui só os tipos; quem faz é o `win/`.

use crate::ui::app_icon::Badge;
use egui::Color32;
use screenflow_room::presence::HotkeySpec;
use std::path::PathBuf;

/// Os atalhos globais do app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum HotkeyAction {
    ToggleMute = 1,
    ToggleDeafen = 2,
    ToggleDoNotDisturb = 3,
    ToggleBroadcast = 4,
}

impl HotkeyAction {
    pub const ALL: [Self; 4] = [Self::ToggleMute, Self::ToggleDeafen, Self::ToggleDoNotDisturb, Self::ToggleBroadcast];

    pub fn label(self) -> &'static str {
        match self {
            Self::ToggleMute => "Ligar ou desligar o microfone",
            Self::ToggleDeafen => "Ensurdecer ou voltar a ouvir",
            Self::ToggleBroadcast => "Iniciar ou parar a transmissão",
            Self::ToggleDoNotDisturb => "Não perturbar",
        }
    }
}

/// Um item do menu do ícone perto do relógio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum TrayCommand {
    Open = 1,
    StopBroadcast,
    Broadcast,
    ToggleMute,
    ToggleDeafen,
    LeaveVoice,
    JoinVoice,
    OpenRoom,
    Exit,
}

impl TrayCommand {
    pub const ALL: [Self; 9] = [
        Self::Open,
        Self::StopBroadcast,
        Self::Broadcast,
        Self::ToggleMute,
        Self::ToggleDeafen,
        Self::LeaveVoice,
        Self::JoinVoice,
        Self::OpenRoom,
        Self::Exit,
    ];

    pub fn from_id(id: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|c| *c as u16 == id)
    }
}

/// Uma linha do menu: um texto só para ler, uma divisa ou um comando (marcado ou não).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayRow {
    Title(String),
    Divider,
    Item { command: TrayCommand, text: String, checked: bool },
}

/// Como o ícone perto do relógio está: a dica, a bolinha, a cor do tema e o menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tray {
    pub tip: String,
    pub badge: Badge,
    pub accent: Color32,
    pub menu: Vec<TrayRow>,
}

/// Um aviso do Windows (a central de ações), ou o balão do ícone quando ela não aceita.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeNotice {
    /// O aviso da central do app que ele mostra (vazio: um aviso solto, só o balão).
    pub id: String,
    pub title: String,
    pub body: String,
    /// Quantos avisos do mesmo grupo ele junta.
    pub count: i32,
    pub critical: bool,
    /// Sem o som do Windows no balão (o som é sempre o do app).
    pub quiet: bool,
}

/// O que veio de fora da janela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeskEvent {
    /// Clique no ícone, ou outra cópia do ScreenFlow foi aberta: a janela volta para a frente.
    Show,
    Tray(TrayCommand),
    /// Clique num aviso do Windows (vazio: o balão solto).
    Notice(String),
    Hotkey(HotkeyAction),
    /// Os atalhos que o Windows recusou na última troca (vazio: todos valem).
    HotkeysFailed(Vec<HotkeyAction>),
    /// As redes deste PC mudaram.
    NetworkChanged,
    /// O Windows está desligando ou a pessoa está saindo da conta.
    SessionEnding,
}

/// O que a presença viu no Windows na última olhada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    /// Há quanto tempo ninguém mexe no teclado nem no mouse, em milissegundos.
    pub idle_ms: u32,
    /// O nome do programa em tela cheia na frente (nada se não é um, ou se é o próprio ScreenFlow).
    pub activity: Option<String>,
    /// Deu para saber quem está na frente.
    pub known: bool,
    /// Outro programa cobre o monitor inteiro.
    pub covered: bool,
}

/// Os atalhos pedidos, já lidos.
pub type Hotkeys = Vec<(HotkeyAction, HotkeySpec)>;

/// Que arquivos o seletor do Windows mostra: o nome do grupo e os padrões (`*.png;*.jpg`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub patterns: String,
}

/// Um seletor de arquivos ou pasta do Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDialog {
    /// Escolher arquivos que existem (um ou vários).
    Open { title: String, filters: Vec<Filter>, many: bool },
    /// Escolher onde salvar, com o nome sugerido.
    Save { title: String, name: String, filters: Vec<Filter>, start: Option<PathBuf> },
    /// Escolher uma pasta.
    Folder { title: String, start: Option<PathBuf> },
}

/// O que há para colar que não é texto.
pub enum Pasted {
    Files(Vec<PathBuf>),
    Image(image::RgbaImage),
}

/// O que a pessoa escolheu no seletor (nada: cancelou).
pub type Picked = Box<dyn FnOnce(Vec<PathBuf>) + Send>;

/// O que o Windows mostra do player no painel do volume e na tela de bloqueio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// A capa em base64, como veio do host.
    pub cover: Option<String>,
    /// Ainda conectando: o Windows mostra o player parado.
    pub connecting: bool,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
    /// Em segundos.
    pub position: f64,
    pub duration: f64,
}

/// Um botão apertado no painel do Windows ou numa tecla de mídia.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaButton {
    Play,
    Pause,
    Next,
    Previous,
    Seek(f64),
}

/// O player nos controles de mídia do Windows. Sai deles quando é solto.
pub trait SystemMedia {
    fn update(&mut self, state: NowPlaying);
    fn take(&mut self) -> Vec<MediaButton>;
}
