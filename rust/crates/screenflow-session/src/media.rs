//! O que a sessão de quem transmite pede ao sistema: a captura da tela (ou da câmera), já convertida e entregue ao
//! encoder, e o som em pacotes Opus. No Windows: DXGI/WGC, o conversor de cor na GPU e o WASAPI (`ScreenFlow.Infrastructure`
//! da versão em C#). Nos testes: imagens sintéticas pelo encoder de software.

use screenflow_control::area::RemoteInputArea;
use screenflow_ffmpeg::video::{EncodedPacket, VideoEncoder};
use screenflow_media::audio::AudioProfile;
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use screenflow_media::meter::AudioMeter;
use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

/// A câmera junto com a tela: vai numa segunda faixa de vídeo, num quadrinho por cima da tela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraOverlay {
    pub device_id: String,
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
}

/// Uma captura aberta (tela, janela ou câmera). Roda numa thread só (a do pipeline).
pub trait CaptureSource: Send {
    /// "DXGI Desktop Duplication", "Windows.Graphics.Capture"…
    fn backend(&self) -> String;
    fn width(&self) -> i32;
    fn height(&self) -> i32;
    /// A origem sumiu (janela fechada, monitor desligado): recriar na hora só repete a falha.
    fn lost(&self) -> bool {
        false
    }
    /// A origem mudou de tamanho: a captura precisa ser refeita.
    fn size_changed(&self) -> bool {
        false
    }
    /// O `ID3D11Device*` em que os quadros estão (para o encoder receber a textura sem cópia), ou nada.
    fn d3d11_device(&self) -> Option<usize> {
        None
    }
    /// Espera um quadro novo. O instante dele (relógio de mídia, µs), ou nada se o prazo acabou sem quadro.
    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64>;
    /// Prepara a saída no tamanho do vídeo (o conversor de cor e a escala).
    fn configure_output(&mut self, width: i32, height: i32, fps: i32) -> Result<(), String>;
    /// Converte o último quadro e entrega ao encoder (pela textura ou pela CPU, conforme o encoder).
    fn encode(&mut self, encoder: &mut VideoEncoder, timestamp_us: i64) -> Result<Vec<EncodedPacket>, String>;
}

/// Um pacote Opus pronto do som capturado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioPacket {
    pub data: Vec<u8>,
    pub timestamp_us: i64,
}

pub type AudioSink = Box<dyn Fn(AudioPacket) + Send + Sync>;

/// O som que vai junto (o do PC, ou só um app). Começa pausado; os pacotes vão para quem foi dado em `start`.
pub trait AudioSource: Send {
    fn description(&self) -> String;
    fn set_paused(&self, paused: bool);
    fn start(&mut self, sink: AudioSink) -> Result<(), String>;
    /// Avisos para quem transmite ("o som do app X não pôde ser separado…").
    fn take_notices(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// O sistema por trás da transmissão.
pub trait MediaBackend: Send + Sync {
    fn open_capture(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, fps: i32, area: &CaptureArea) -> Result<Box<dyn CaptureSource>, String>;
    fn open_camera(&self, camera: &CameraOverlay, fps: i32) -> Result<Box<dyn CaptureSource>, String>;
    fn open_audio(&self, profile: &AudioProfile) -> Result<Box<dyn AudioSource>, String>;
    /// (1.6.0, segurança) Onde o mouse do controle remoto pode andar: a área transmitida. Nada: o mouse não anda.
    fn input_area(&self, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, area: &CaptureArea) -> Option<RemoteInputArea> {
        let _ = (target, monitor, area);
        None
    }
    /// Liga o modo de desempenho da transmissão (relógio de 1 ms, sem economia de energia, prioridade) enquanto o valor
    /// devolvido existir.
    fn performance(&self) -> Box<dyn Any + Send> {
        Box::new(())
    }
}

/// Um aviso da saída de som para a linha de estado ("sem som depois de trocar de dispositivo…").
pub type NoticeSink = Box<dyn Fn(String) + Send + Sync>;

/// O som de quem assiste: decodifica o Opus, guarda no buffer de jitter e toca (o `AudioPlayer` do C#, WASAPI no Windows).
/// As chamadas vêm da thread que recebe os pacotes; volume e saída, da interface.
pub trait AudioPlayer: Send {
    /// O perfil com que foi aberto é o da festa de música (quadros em pares, buffer maior).
    fn is_music(&self) -> bool;
    /// Uma transmissão nova no mesmo player (o host voltou): esvazia o buffer e recomeça a contagem.
    fn new_stream(&mut self);
    /// Um pacote Opus. `lag_ms`: quanto o vídeo está atrás do som (para o buffer acompanhar).
    fn play(&mut self, opus: &[u8], lag_ms: f64);
    /// Um par (o quadro e o anterior, para cobrir a perda de um pacote) da festa de música.
    fn play_pair(&mut self, sequence: u32, payload: &[u8]);
    fn set_volume(&mut self, volume: f32);
    /// Troca a saída de som sem reconectar (nada: a padrão do sistema).
    fn set_speaker(&mut self, speaker_id: Option<&str>);
    /// Quanto som está esperando para tocar.
    fn buffered_ms(&self) -> f64;
    /// Pacotes perdidos que voltaram pelo par da festa de música.
    fn packets_recovered(&self) -> i64;
    /// O medidor do som que chega (o desenho da festa de música).
    fn meter(&self) -> Option<Arc<AudioMeter>> {
        None
    }
}

/// O sistema por trás de quem assiste: a saída de som (o vídeo é decodificado pelo FFmpeg na própria sessão).
pub trait PlaybackBackend: Send + Sync {
    fn open_player(&self, volume: f32, profile: &AudioProfile, output: bool, speaker_id: Option<&str>, notice: NoticeSink)
        -> Result<Box<dyn AudioPlayer>, String>;
    /// O modo de desempenho enquanto a conexão estiver viva (como em [`MediaBackend::performance`]).
    fn performance(&self) -> Box<dyn Any + Send> {
        Box::new(())
    }
}
