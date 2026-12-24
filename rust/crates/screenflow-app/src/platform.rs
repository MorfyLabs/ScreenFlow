//! O que só o sistema faz (som, registro, abrir uma página, rodar o instalador, o ícone perto do relógio), atrás de um
//! contrato: o app inteiro roda nos testes com um Windows de mentira, e no PC com o de verdade (`platform_win.rs`). O que
//! tem um corpo aqui é o que o app sabe viver sem.

use crate::desk::{DeskEvent, FileDialog, Hotkeys, NativeNotice, Pasted, Picked, Tray, Watch};
use crate::pages::settings::Device;
use crate::web_player::{WebContent, WebParent, WebView};
use egui::Color32;
use screenflow_control::area::ScreenRect;
use screenflow_net::firewall::FirewallRule;
use screenflow_net::local_networks::LocalNetworkAddress;
use screenflow_netroom::room::MicrophoneOpener;
use screenflow_session::media::PlaybackBackend;
use screenflow_session::speaker_output::{AudioRole, OutputRole};
use screenflow_session::stream_audio::OutputOpener;
use screenflow_session::viewer::ViewerSession;
use screenflow_update::updater::UpdateError;
use std::path::Path;
use std::sync::Arc;

/// O Firewall do Windows. Tudo aqui demora: chame fora da thread da tela.
#[derive(Clone, Copy)]
pub struct FirewallTools {
    /// Todas estas regras existem.
    pub exist: fn(&[FirewallRule]) -> bool,
    /// Ainda há a regra geral das versões antigas.
    pub legacy: fn() -> bool,
    /// Cria as regras do app e (se vierem) as do servidor deste PC; o Windows pede permissão.
    pub create: fn(&[FirewallRule], Option<&[FirewallRule]>) -> bool,
}

/// Tira um quadro de um vídeo e diz a duração dele em segundos.
pub type VideoPreview = fn(&Path) -> (Option<image::RgbaImage>, i32);

/// Avisa quando uma tecla desce e quando ela sobe. Ao soltar, para de olhar.
pub type KeyWatch = Box<dyn Send>;

/// Onde está o player que controla o PC do host, em pixels da tela.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub view: ScreenRect,
    /// O tamanho da imagem do host.
    pub video: (i32, i32),
    /// Onde o clique fica neste PC (a barra do player, a câmera).
    pub pass_through: Vec<ScreenRect>,
    /// O foco do teclado está no player, e não numa caixa de texto.
    pub keys_to_host: bool,
    /// Falso: a pessoa desligou o mouse no menu do controle; os cliques ficam neste PC.
    pub mouse_to_host: bool,
}

/// O que o controle remoto avisa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureNote {
    /// Apertaram Ctrl+Alt+Home.
    Exit,
    /// Apertaram Ctrl+Alt+M (o menu flutuante do player).
    Menu,
    /// (2.1.2) O que foi copiado aqui é grande demais para colar no outro PC.
    PasteTooBig,
    /// (2.1.2) Um colar grande está indo para o outro PC.
    Pasting,
    /// Clicaram no vídeo com o foco em outro lugar.
    VideoClicked,
    /// (2.0.3) Ligou ou desligou o modo de jogo (Ctrl+Alt+G).
    GameMode(bool),
}

/// O mouse e o teclado indo para o host. Ao soltar, para.
pub trait RemoteCapture: Send {
    /// Onde o player está agora (nada: fora da tela).
    fn update(&self, spot: Option<Spot>);
}

/// As cores que a moldura, o ícone da janela e os atalhos seguem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub dark: bool,
    pub accent: Color32,
    pub border: Color32,
}

pub trait Platform {
    /// "Abrir o ScreenFlow junto com o Windows" está ligado para esta cópia.
    fn starts_with_windows(&self) -> bool;
    /// Liga ou desliga; devolve o problema em uma frase.
    fn set_starts_with_windows(&self, on: bool) -> Option<String>;
    fn microphones(&self) -> Vec<Device>;
    fn speakers(&self) -> Vec<Device>;
    /// As redes ligadas deste PC.
    fn networks(&self) -> Vec<LocalNetworkAddress>;
    /// Abre uma página no navegador ou uma pasta no Explorador de Arquivos.
    fn open(&self, target: &str) -> Result<(), String>;
    /// Roda o instalador da versão nova (ele fecha este programa e abre a versão nova no fim).
    fn launch_installer(&self, path: &Path) -> Result<(), UpdateError>;

    /// Abre o Explorador de Arquivos com o arquivo selecionado.
    fn reveal(&self, path: &Path) -> Result<(), String> {
        self.open(&path.parent().unwrap_or(path).to_string_lossy())
    }

    /// O que chegou de fora da janela desde a última vez.
    fn events(&self) -> Vec<DeskEvent> {
        Vec::new()
    }

    /// O ícone perto do relógio (nada: sem ícone). Devolve se este sistema tem um.
    fn set_tray(&self, _tray: Option<Tray>) -> bool {
        false
    }

    fn set_hotkeys(&self, _keys: Hotkeys) {}

    /// Um aviso do Windows, para quando a janela não está na frente.
    fn notify(&self, _notice: NativeNotice) {}

    /// Tira da central do Windows um aviso já lido.
    fn withdraw(&self, _id: &str) {}

    /// O que a presença viu: há quanto tempo ninguém mexe no PC e o programa em tela cheia.
    fn watch(&self) -> Watch {
        Watch::default()
    }

    /// Procurar o programa em tela cheia para mostrar aos outros.
    fn watch_activity(&self, _on: bool) {}

    fn set_frame(&self, _frame: Frame) {}

    /// Traz a janela para a frente das outras.
    fn bring_to_front(&self) {}

    /// A janela perdeu o foco: ela deixa de ficar por cima das outras (em tela cheia também).
    fn leave_top(&self) {}

    /// O app já fechou tudo: o Windows pode terminar de desligar.
    fn session_done(&self) {}

    /// Um seletor de arquivos ou de pasta; `picked` roda em outra thread.
    fn pick(&self, _dialog: FileDialog, picked: Picked) {
        picked(Vec::new());
    }

    /// Quem abre a caixa de som para cada uso.
    fn output(&self, _role: OutputRole) -> Option<OutputOpener> {
        None
    }

    /// O volume de uma linha do mixer na sessão de som dela no sistema. `false`: o sistema não cuida disso.
    fn mixer_set(&self, _role: AudioRole, _percent: i32, _muted: bool) -> bool {
        false
    }

    /// O volume de uma linha que a pessoa mudou no misturador do sistema (nada: igual).
    fn mixer_changed(&self, _role: AudioRole) -> Option<(i32, bool)> {
        None
    }

    /// Quem abre o microfone.
    fn microphone(&self) -> Option<MicrophoneOpener> {
        None
    }

    /// O som das transmissões que você assiste.
    fn playback(&self) -> Option<Arc<dyn PlaybackBackend>> {
        None
    }

    /// Manda o mouse, o teclado e o controle de jogo deste PC (ou só o controle) para quem transmite.
    fn capture_input(&self, _session: Arc<ViewerSession>, _gamepad_only: bool, _notify: Arc<dyn Fn(CaptureNote) + Send + Sync>) -> Option<Box<dyn RemoteCapture>> {
        None
    }

    /// Há um controle de jogo ligado neste PC.
    fn gamepad_connected(&self) -> bool {
        false
    }

    /// A maior tela deste PC: a largura, a altura e quantas vezes por segundo ela atualiza.
    fn screen(&self) -> Option<(i32, i32, i32)> {
        None
    }

    /// Olha uma tecla (ou botão do mouse) em qualquer programa. O código é o do Windows.
    fn watch_key(&self, _key: u16, _changed: Arc<dyn Fn(bool) + Send + Sync>) -> Option<KeyWatch> {
        None
    }

    /// O que o Windows faz para quem transmite (nada: este PC não transmite).
    fn studio(&self) -> Option<Arc<dyn crate::studio::Studio>> {
        None
    }

    /// O firewall (nada: este sistema não tem o do Windows).
    fn firewall(&self) -> Option<FirewallTools> {
        None
    }

    /// Como a tela é capturada neste PC, para o diagnóstico.
    fn capture_name(&self) -> &'static str {
        "indisponível"
    }

    /// Os arquivos ou a imagem copiados (nada: só texto, ou vazio).
    fn paste(&self) -> Option<Pasted> {
        None
    }

    /// Quem tira um quadro e a duração de um vídeo (roda em qualquer thread).
    fn video_preview(&self) -> Option<VideoPreview> {
        None
    }

    /// O player nos controles de mídia do sistema (nada: não existem aqui).
    fn system_media(&self) -> Option<Box<dyn crate::desk::SystemMedia>> {
        None
    }

    /// Abre uma página num pedaço de uma janela. Nada: a janela ainda não existe (ou este sistema não sabe).
    fn web_view(&self, _parent: &WebParent, _content: &WebContent, _wake: Box<dyn Fn()>) -> Option<Box<dyn WebView>> {
        None
    }

    /// O país do Windows, em duas letras ("BR").
    fn country(&self) -> Option<String> {
        None
    }

    /// Quem abre vídeo e som para virar figurinha (roda em qualquer thread).
    fn media_reader(&self) -> Option<crate::sticker_source::MediaReader> {
        None
    }

    /// Copia uma imagem para a área de transferência.
    fn copy_image(&self, _image: &image::RgbaImage) -> bool {
        false
    }
}
