//! O [`MediaBackend`] e o [`PlaybackBackend`] do Windows: o que a versão em C# fazia direto no `HostSession` e no
//! `ViewerSession` com as classes de `ScreenFlow.Infrastructure`.

use crate::performance::Performance;
use crate::system::WindowsPerformance;
use screenflow_control::area::RemoteInputArea;
use screenflow_media::audio::AudioProfile;
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use screenflow_media::meter::AudioMeter;
use screenflow_session::media::{AudioPlayer, AudioSink, AudioSource, CameraOverlay, CaptureSource, MediaBackend, NoticeSink, PlaybackBackend};
use screenflow_session::speaker_output::{OutputRole, output_opener};
use screenflow_session::stream_audio::DecodingPlayback;
use screenflow_session::system_audio::{SystemAudioCapture, SystemAudioOptions};
use screenflow_winaudio::{WindowsAudio, WindowsSpeakers};
use screenflow_wincapture::screen::ScreenCapture;
use std::any::Any;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

/// O modo de desempenho do processo (um só, contado por pedido como na 1.8.5).
pub fn performance() -> Box<dyn Any + Send> {
    static PERFORMANCE: OnceLock<Arc<Performance<WindowsPerformance>>> = OnceLock::new();
    PERFORMANCE.get_or_init(|| Performance::new(WindowsPerformance::default())).request()
}

/// A transmissão no Windows. As opções do som (apps tirados, só um app, manter o volume) e o monitor da transmissão
/// (a placa onde a câmera roda) vêm da interface antes de transmitir.
#[derive(Default)]
pub struct WindowsMedia {
    /// O som da transmissão em andamento (some junto com ela).
    running: Mutex<Weak<Mutex<Capture>>>,
    audio: Arc<WindowsAudio>,
    audio_options: Mutex<SystemAudioOptions>,
    monitor: Mutex<Option<DisplayMonitor>>,
}

type Capture = SystemAudioCapture<WindowsAudio>;

/// O som da transmissão, também à mão da interface enquanto a sessão o usa.
struct SharedCapture(Arc<Mutex<Capture>>);

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AudioSource for SharedCapture {
    fn description(&self) -> String {
        AudioSource::description(&*lock(&self.0))
    }

    fn set_paused(&self, paused: bool) {
        lock(&self.0).set_paused(paused);
    }

    fn start(&mut self, sink: AudioSink) -> Result<(), String> {
        lock(&self.0).start(sink)
    }

    fn take_notices(&mut self) -> Vec<String> {
        lock(&self.0).take_notices()
    }
}

/// O som que está indo agora, para a tela de quem transmite.
#[derive(Clone)]
pub struct Sound {
    /// "todo o som do PC", "sem a voz da rede", "sem Spotify e a voz da rede".
    pub separation: String,
    pub separated: bool,
    pub only_app: Option<String>,
    pub notice: Option<String>,
    pub meter: Arc<AudioMeter>,
}

impl WindowsMedia {
    /// Os apps que ficam fora, o app que vai sozinho e o volume: vale na hora, até no meio da transmissão.
    pub fn set_audio_options(&self, options: SystemAudioOptions) {
        *lock(&self.audio_options) = options.clone();
        let running = lock(&self.running).upgrade();
        if let Some(running) = running {
            lock(&running).configure(options);
        }
    }

    /// O som da transmissão em andamento.
    pub fn sound(&self) -> Option<Sound> {
        let running = lock(&self.running).upgrade()?;
        let capture = lock(&running);
        Some(Sound {
            separation: capture.separation(),
            separated: capture.separated(),
            only_app: capture.only_app(),
            notice: capture.last_notice(),
            meter: capture.meter(),
        })
    }

    pub fn set_monitor(&self, monitor: Option<DisplayMonitor>) {
        *self.monitor.lock().unwrap_or_else(PoisonError::into_inner) = monitor;
    }
}

impl MediaBackend for WindowsMedia {
    fn open_capture(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, fps: i32, area: &CaptureArea) -> Result<Box<dyn CaptureSource>, String> {
        Ok(Box::new(ScreenCapture::open(target, monitor, fps, area)?))
    }

    fn open_camera(&self, camera: &CameraOverlay, fps: i32) -> Result<Box<dyn CaptureSource>, String> {
        let monitor = self.monitor.lock().unwrap_or_else(PoisonError::into_inner).clone();
        Ok(Box::new(ScreenCapture::open_camera(camera, monitor.as_ref(), fps)?))
    }

    fn open_audio(&self, profile: &AudioProfile) -> Result<Box<dyn AudioSource>, String> {
        let options = self.audio_options.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let capture = Arc::new(Mutex::new(SystemAudioCapture::new(self.audio.clone(), profile, options)?));
        *lock(&self.running) = Arc::downgrade(&capture);
        Ok(Box::new(SharedCapture(capture)))
    }

    /// (Segurança) Onde o mouse do controle remoto pode andar: o monitor ou a janela transmitida, com o recorte.
    fn input_area(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, area: &CaptureArea) -> Option<RemoteInputArea> {
        screenflow_wincontrol::areas::input_area(target, monitor, area)
    }

    fn performance(&self) -> Box<dyn Any + Send> {
        performance()
    }
}

/// Quem assiste no Windows: o som das transmissões na saída própria (que reabre ao trocar de saída).
pub struct WindowsPlayback {
    inner: DecodingPlayback,
}

impl Default for WindowsPlayback {
    fn default() -> Self {
        Self { inner: DecodingPlayback::new(output_opener(Arc::new(WindowsSpeakers), OutputRole::STREAMS)) }
    }
}

impl PlaybackBackend for WindowsPlayback {
    fn open_player(&self, volume: f32, profile: &AudioProfile, output: bool, speaker_id: Option<&str>, notice: NoticeSink) -> Result<Box<dyn AudioPlayer>, String> {
        self.inner.open_player(volume, profile, output, speaker_id, notice)
    }

    fn performance(&self) -> Box<dyn Any + Send> {
        performance()
    }
}
