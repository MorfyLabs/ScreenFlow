//! O que o Windows faz para quem transmite: a captura, o som, as listas do que dá para transmitir, os controles de mídia,
//! o controle remoto e o que aparece por cima da tela. Atrás de um contrato, como o [`crate::platform::Platform`], e
//! chamado também fora da thread da tela.

use screenflow_control::area::ScreenRect;
use screenflow_control::host::RemoteControlHost;
use screenflow_media::app_audio::{RunningApp, SmallImage};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::RelativeRect;
use screenflow_media::media_apps::{MediaKey, MediaSession};
use screenflow_media::meter::AudioMeter;
use screenflow_session::host::HostSession;
use screenflow_session::media::MediaBackend;
use screenflow_session::system_audio::SystemAudioOptions;
use screenflow_settings::auto_config::HardwareProfile;
use std::any::Any;
use std::sync::Arc;

/// Uma câmera deste PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    pub id: String,
    pub name: String,
}

/// O som que está indo agora.
#[derive(Clone)]
pub struct LiveSound {
    /// "sem Spotify e a voz da rede".
    pub separation: String,
    pub separated: bool,
    pub only_app: Option<String>,
    pub meter: Arc<AudioMeter>,
}

/// Os controles de mídia do Windows (o que está tocando). Ao soltar, para de olhar.
pub trait MediaRemote: Send + Sync {
    /// Quem toca (ou está pausado) e o que as teclas de mídia controlariam.
    fn sessions(&self) -> (Vec<MediaSession>, Option<String>);
    fn key(&self, id: &str, key: MediaKey);
    /// Vai para o ponto (em segundos) e confere; a resposta (`seek::OUTCOME_*`) vem de outra thread.
    fn seek(&self, id: &str, position: f64, done: Box<dyn FnOnce(&'static str) + Send>);
}

/// A escolha de uma parte da tela.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaRequest {
    /// O monitor ou a janela, em pixels da área de trabalho.
    pub bounds: ScreenRect,
    /// Tapar uma área (senão, escolher a parte que vai).
    pub mask: bool,
    pub existing: Vec<RelativeRect>,
}

pub type AreaPicked = Box<dyn FnOnce(Option<RelativeRect>) + Send>;

/// O aviso "AO VIVO" por cima da tela transmitida.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveBadge {
    pub text: String,
    /// Quem assiste: a letra, a cor e a foto (RGBA) de cada um, e quantos não couberam.
    pub faces: Vec<BadgeFace>,
    pub more: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BadgeFace {
    pub initial: String,
    pub color: [u8; 3],
    pub photo: Option<Arc<SmallImage>>,
    /// A conexão da pessoa está ruim, e quanto.
    pub trouble: Trouble,
    pub link: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trouble {
    #[default]
    None,
    Weak,
    Bad,
}

/// O aviso na tela; ao soltar, some.
pub trait BadgeWindow: Send {
    fn update(&self, badge: LiveBadge);
}

pub trait Studio: Send + Sync {
    /// Quem captura a tela, a câmera e o som para a sessão.
    fn backend(&self) -> Arc<dyn MediaBackend>;
    /// Os apps tirados, o app que vai sozinho e o volume: vale na hora, até no meio da transmissão.
    fn set_sound(&self, options: SystemAudioOptions);
    /// O som da transmissão em andamento.
    fn sound(&self) -> Option<LiveSound>;
    /// O monitor transmitido (a câmera roda na mesma placa de vídeo).
    fn set_monitor(&self, monitor: Option<DisplayMonitor>);

    fn monitors(&self) -> Vec<DisplayMonitor>;
    fn windows(&self) -> Vec<CaptureTarget>;
    fn cameras(&self) -> Vec<Camera>;
    /// Os apps abertos; `with_sound`: só os que têm som, sem ícone (mais leve).
    fn apps(&self, with_sound: bool) -> Vec<RunningApp>;
    /// O executável dono de uma janela.
    fn window_exe(&self, handle: isize) -> Option<String>;
    fn thumbnail(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, max: (i32, i32)) -> Option<SmallImage>;
    /// O Windows separa o som por app (10 versão 2004 em diante).
    fn separates_apps(&self) -> bool;

    /// O fundo da câmera: "none", "blur" ou "image".
    fn set_camera_effect(&self, effect: &str, image: Option<&str>);
    /// A imagem serve como fundo da câmera.
    fn is_background(&self, path: &str) -> bool;

    /// A placa de vídeo e os encoders (demora na primeira vez).
    fn hardware(&self, refresh: bool) -> HardwareProfile;

    fn media(&self) -> Option<Box<dyn MediaRemote>>;

    /// O controle remoto desta transmissão: quem mexe no mouse, no teclado e no controle de jogo virtual.
    fn control(&self, session: &Arc<HostSession>) -> Option<Arc<RemoteControlHost>>;
    /// A tecla de pânico (Ctrl+Alt+F12), enquanto o valor existir.
    fn panic_key(&self, pressed: Box<dyn Fn() + Send>) -> Option<Box<dyn Any>>;
    /// As setas de quem controla o mouse, por cima da tela, enquanto o valor existir.
    fn pointers(&self, control: Arc<RemoteControlHost>) -> Option<Box<dyn Any>>;

    /// Onde a fonte está na área de trabalho (nada: janela fechada ou minimizada).
    fn bounds(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>) -> Option<ScreenRect>;
    fn pick_area(&self, request: AreaRequest, picked: AreaPicked);
    /// Abre o aviso "AO VIVO" no canto de `area`; nada se o Windows não deixa tirar ele da captura.
    fn live_badge(&self, area: ScreenRect) -> Option<Box<dyn BadgeWindow>>;
}
