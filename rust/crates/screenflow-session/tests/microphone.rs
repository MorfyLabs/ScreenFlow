//! O microfone da voz sem o Windows: uma plataforma falsa no lugar do WASAPI, com o FFmpeg de verdade. A conversão
//! para 48 kHz mono em quadros de 20 ms, o filtro que tira o grave, a descrição, e o microfone reaberto quando para com
//! erro ou quando o padrão do Windows muda (só sem um microfone escolhido), ignorando o que o antigo ainda mandar.

use screenflow_session::microphone::{MicPlatform, MicrophoneInput};
use screenflow_session::system_audio::{PcmCapture, PcmFormat, PcmSink, StoppedSink};
use screenflow_session::voice_engine::VoiceInput;
use std::any::Any;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn ffmpeg_ready() -> bool {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        eprintln!("SCREENFLOW_FFMPEG_DIR não definido: teste pulado.");
        return false;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    true
}

#[derive(Default)]
struct Live {
    data: Option<PcmSink>,
    stopped: Option<StoppedSink>,
    dropped: bool,
}

struct FakeCapture {
    format: PcmFormat,
    live: Arc<Mutex<Live>>,
}

impl PcmCapture for FakeCapture {
    fn format(&self) -> PcmFormat {
        self.format
    }

    fn start(&mut self, data: PcmSink, stopped: StoppedSink) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        live.data = Some(data);
        live.stopped = Some(stopped);
        Ok(())
    }
}

/// Soltar a captura a para de vez. As funções ficam guardadas para o teste mandar um bloco "atrasado" do antigo.
impl Drop for FakeCapture {
    fn drop(&mut self) {
        self.live.lock().unwrap().dropped = true;
    }
}

type Watch = Box<dyn Fn() + Send + Sync>;

struct FakeMics {
    format: PcmFormat,
    opens: Mutex<Vec<Option<String>>>,
    lives: Mutex<Vec<Arc<Mutex<Live>>>>,
    watch: Arc<Mutex<Option<Watch>>>,
}

impl FakeMics {
    fn new(format: PcmFormat) -> Arc<Self> {
        Arc::new(Self { format, opens: Mutex::default(), lives: Mutex::default(), watch: Arc::default() })
    }

    fn live(&self, index: usize) -> Arc<Mutex<Live>> {
        self.lives.lock().unwrap()[index].clone()
    }

    fn opened(&self) -> usize {
        self.lives.lock().unwrap().len()
    }

    /// Manda um bloco pela captura `index` (fora da trava dela, como a thread do WASAPI).
    fn send(&self, index: usize, bytes: &[u8]) {
        let live = self.live(index);
        let sink = live.lock().unwrap().data.take();
        let mut sink = sink.expect("captura ligada");
        sink(bytes);
        live.lock().unwrap().data = Some(sink);
    }

    fn stop_with_error(&self, index: usize) {
        let live = self.live(index);
        let stopped = live.lock().unwrap().stopped.take();
        let mut stopped = stopped.expect("captura ligada");
        stopped("o aparelho sumiu".into());
        live.lock().unwrap().stopped = Some(stopped);
    }

    fn wait_opened(&self, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.opened() < count {
            assert!(Instant::now() < deadline, "o microfone não reabriu");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_started(&self, index: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.live(index).lock().unwrap().data.is_none() {
            assert!(Instant::now() < deadline, "o microfone reaberto não ligou");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl MicPlatform for FakeMics {
    fn open(&self, device_id: Option<&str>) -> Result<(Box<dyn PcmCapture>, String), String> {
        self.opens.lock().unwrap().push(device_id.map(str::to_string));
        let live = Arc::new(Mutex::new(Live::default()));
        self.lives.lock().unwrap().push(live.clone());
        Ok((Box::new(FakeCapture { format: self.format, live }), "Microfone (USB Audio)".into()))
    }

    fn watch_default_input(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send> {
        *self.watch.lock().unwrap() = Some(changed);
        struct Unwatch(Arc<Mutex<Option<Watch>>>);
        impl Drop for Unwatch {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = None;
            }
        }
        Box::new(Unwatch(self.watch.clone()))
    }
}

const FLOAT_48K_MONO: PcmFormat = PcmFormat { sample_rate: 48_000, channels: 1, bits: 32, float: true };

fn floats(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

type Frames = Arc<Mutex<Vec<Vec<f32>>>>;

fn start(mic: &mut impl VoiceInput) -> Frames {
    let frames: Frames = Arc::default();
    let sink = frames.clone();
    mic.start(Box::new(move |frame: &[f32]| sink.lock().unwrap().push(frame.to_vec())));
    frames
}

fn peak(frame: &[f32]) -> f32 {
    frame.iter().fold(0f32, |peak, s| peak.max(s.abs()))
}

#[test]
fn converts_to_48k_mono_frames_of_20ms_and_filters_out_the_rumble() {
    if !ffmpeg_ready() {
        return;
    }
    // 44,1 kHz estéreo de 16 bits: um tom de 1 kHz num canal só e um grave constante (DC) no outro.
    let format = PcmFormat { sample_rate: 44_100, channels: 2, bits: 16, float: false };
    let platform = FakeMics::new(format);
    let mut mic = MicrophoneInput::new(platform.clone(), Some("mic-usb")).unwrap();
    assert_eq!(*platform.opens.lock().unwrap(), vec![Some("mic-usb".to_string())]);
    assert!(platform.watch.lock().unwrap().is_none(), "com um microfone escolhido não segue o padrão do Windows");
    assert_eq!(mic.description(), "Microfone (USB Audio) · 44100 Hz, 2 canais → Opus 32 kbps");
    let frames = start(&mut mic);

    let mut position = 0usize;
    for _ in 0..50 {
        let mut block = Vec::new();
        for _ in 0..441 {
            let t = position as f32 / 44_100.0;
            let tone = (2.0 * std::f32::consts::PI * 1000.0 * t).sin() * 0.5;
            block.extend_from_slice(&((tone * 32767.0) as i16).to_le_bytes());
            block.extend_from_slice(&(16_000i16).to_le_bytes());
            position += 1;
        }
        platform.send(0, &block);
    }
    let frames = frames.lock().unwrap();
    // 0,5 s a 48 kHz = 24 000 amostras: 24 quadros de 960 (o resto fica para o próximo bloco, menos o atraso do swresample).
    assert!((23..=25).contains(&frames.len()), "{} quadros", frames.len());
    assert!(frames.iter().all(|frame| frame.len() == 960));
    // O grave constante some com o filtro: no fim só sobra o tom (o swresample junta os canais em −3 dB: 0,5 × 0,707).
    let last = &frames[frames.len() - 1];
    let mean = last.iter().sum::<f32>() / last.len() as f32;
    assert!(mean.abs() < 0.01, "o grave constante ficou: média {mean}");
    assert!((0.32..0.38).contains(&peak(last)), "o tom mudou: pico {}", peak(last));
}

#[test]
fn the_high_pass_filter_follows_the_csharp_formula_across_blocks() {
    if !ffmpeg_ready() {
        return;
    }
    let platform = FakeMics::new(FLOAT_48K_MONO);
    let mut mic = MicrophoneInput::new(platform.clone(), Some("mic")).unwrap();
    assert_eq!(mic.description(), "Microfone (USB Audio) · 48000 Hz, 1 canais → Opus 32 kbps");
    let frames = start(&mut mic);
    // Um degrau de 0,5: na saída, 0,988 × (saída anterior + entrada − entrada anterior), que cai devagar.
    for _ in 0..4 {
        platform.send(0, &floats(&[0.5; 480]));
    }
    let frames = frames.lock().unwrap();
    let all: Vec<f32> = frames.iter().flatten().copied().collect();
    assert!(all.len() >= 960, "{} amostras", all.len());
    let start = all.iter().position(|s| s.abs() > 1e-6).expect("o degrau chegou");
    let mut expected = Vec::new();
    let (mut previous_in, mut previous_out) = (0f32, 0f32);
    // Em 48 kHz mono o swresample só passa a amostra: o filtro viu 0,5 a partir do degrau.
    for _ in start..all.len() {
        let s = 0.5f32;
        let out = 0.988 * (previous_out + s - previous_in);
        previous_in = s;
        previous_out = out;
        expected.push(out);
    }
    for (index, (got, want)) in all[start..].iter().zip(&expected).enumerate() {
        assert!((got - want).abs() < 1e-4, "amostra {index}: {got} em vez de {want}");
    }
}

#[test]
fn reopens_after_an_error_and_ignores_the_old_capture() {
    if !ffmpeg_ready() {
        return;
    }
    let platform = FakeMics::new(FLOAT_48K_MONO);
    let mut mic = MicrophoneInput::new(platform.clone(), Some("mic")).unwrap();
    let frames = start(&mut mic);
    platform.send(0, &floats(&[0.1; 960]));
    platform.send(0, &floats(&[0.1; 960]));
    let before = frames.lock().unwrap().len();
    assert!(before >= 1);

    platform.stop_with_error(0);
    platform.wait_opened(2);
    platform.wait_started(1);
    assert!(platform.live(0).lock().unwrap().dropped, "o microfone antigo continuou aberto");
    assert_eq!(*platform.opens.lock().unwrap(), vec![Some("mic".to_string()), Some("mic".to_string())], "reabre o mesmo microfone");

    // Um bloco atrasado do antigo não entra; o do novo entra.
    platform.send(0, &floats(&[0.1; 960 * 3]));
    assert_eq!(frames.lock().unwrap().len(), before, "o microfone antigo ainda mandou som");
    platform.send(1, &floats(&[0.1; 960 * 3]));
    assert!(frames.lock().unwrap().len() > before, "o microfone novo não mandou som");

    // Um erro atrasado do antigo não reabre de novo.
    platform.stop_with_error(0);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(platform.opened(), 2);
    drop(mic);
    assert!(platform.live(1).lock().unwrap().dropped, "fechar não soltou o microfone");
}

#[test]
fn follows_the_default_microphone_when_none_was_chosen() {
    if !ffmpeg_ready() {
        return;
    }
    let platform = FakeMics::new(FLOAT_48K_MONO);
    let mut mic = MicrophoneInput::new(platform.clone(), None).unwrap();
    let frames = start(&mut mic);
    let changed = platform.watch.lock().unwrap().take().expect("segue o padrão do Windows");
    changed();
    platform.wait_opened(2);
    platform.wait_started(1);
    assert_eq!(*platform.opens.lock().unwrap(), vec![None, None]);
    assert!(platform.live(0).lock().unwrap().dropped);
    platform.send(1, &floats(&[0.1; 960 * 2]));
    assert!(!frames.lock().unwrap().is_empty());

    // Depois de fechado, nem o aviso do padrão nem o erro reabrem.
    drop(mic);
    changed();
    platform.stop_with_error(1);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(platform.opened(), 2);
}

#[test]
fn a_microphone_reopened_before_start_waits_for_start() {
    if !ffmpeg_ready() {
        return;
    }
    let platform = FakeMics::new(FLOAT_48K_MONO);
    let mut mic = MicrophoneInput::new(platform.clone(), None).unwrap();
    let changed = platform.watch.lock().unwrap().take().unwrap();
    changed();
    platform.wait_opened(2);
    std::thread::sleep(Duration::from_millis(100));
    assert!(platform.live(1).lock().unwrap().data.is_none(), "ligou antes do start");
    let frames = start(&mut mic);
    platform.send(1, &floats(&[0.1; 960]));
    assert_eq!(frames.lock().unwrap().len(), 1);
}
