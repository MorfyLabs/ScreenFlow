//! O som do PC de quem transmite sem o Windows: uma plataforma falsa no lugar do WASAPI, com o FFmpeg de verdade. A
//! escolha da captura e as quedas com os avisos da 1.8.5, a conversão de 44,1 kHz 5.1 16 bits e de 24 bits, os quadros do
//! Opus com a hora, o volume do PC desfeito, o reinício quando a captura para ou a saída muda (com nova tentativa), e
//! trocar os apps tirados do som.

use screenflow_media::app_audio::MutedApp;
use screenflow_media::audio::AudioProfile;
use screenflow_session::media::{AudioPacket, AudioSource};
use screenflow_session::system_audio::{
    AudioPlatform, CaptureRequest, OpusFramer, PcmCapture, PcmFormat, PcmSink, StoppedSink, SystemAudioCapture, SystemAudioOptions, tone_block, widen,
};
use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};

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

const PROFILE: AudioProfile = AudioProfile { bitrate_kbps: 128, frame_ms: 10, music: false };

#[derive(Default)]
struct Live {
    data: Option<Arc<Mutex<PcmSink>>>,
    stopped: Option<StoppedSink>,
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
        *self.live.lock().unwrap() = Live { data: Some(Arc::new(Mutex::new(data))), stopped: Some(stopped) };
        Ok(())
    }
}

/// Soltar a captura a para de vez (como o `Dispose` do WASAPI).
impl Drop for FakeCapture {
    fn drop(&mut self) {
        *self.live.lock().unwrap() = Live::default();
    }
}

#[derive(Default)]
struct FakePlatform {
    supported: bool,
    /// Pedidos que falham (pelo tipo) e quantas vezes o "tudo" ainda falha.
    refuse: Mutex<Vec<&'static str>>,
    everything_failures: AtomicUsize,
    requests: Mutex<Vec<CaptureRequest>>,
    format: Mutex<Option<PcmFormat>>,
    live: Arc<Mutex<Live>>,
    output_changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    volume: Mutex<Option<VolumeWatch>>,
}

type VolumeWatch = Box<dyn Fn(f32, bool) + Send + Sync>;

fn kind(request: &CaptureRequest) -> &'static str {
    match request {
        CaptureRequest::OnlyApps(_) => "only",
        CaptureRequest::Without(_) => "without",
        CaptureRequest::ExcludingSelf => "self",
        CaptureRequest::Everything => "everything",
    }
}

impl AudioPlatform for FakePlatform {
    fn process_loopback_supported(&self) -> bool {
        self.supported
    }

    fn open(&self, request: &CaptureRequest) -> Result<Box<dyn PcmCapture>, String> {
        self.requests.lock().unwrap().push(request.clone());
        let kind = kind(request);
        if self.refuse.lock().unwrap().contains(&kind) {
            return Err(format!("recusado ({kind})"));
        }
        if kind == "everything" && self.everything_failures.load(Ordering::SeqCst) > 0 {
            self.everything_failures.fetch_sub(1, Ordering::SeqCst);
            return Err("o driver ainda está trocando".into());
        }
        let format = self.format.lock().unwrap().unwrap_or(PcmFormat { sample_rate: 48_000, channels: 2, bits: 32, float: true });
        Ok(Box::new(FakeCapture { format, live: self.live.clone() }))
    }

    fn watch_default_output(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send> {
        *self.output_changed.lock().unwrap() = Some(changed);
        Box::new(())
    }

    fn watch_volume(&self, changed: Box<dyn Fn(f32, bool) + Send + Sync>) -> Result<Box<dyn Any + Send>, String> {
        changed(0.0, false);
        *self.volume.lock().unwrap() = Some(changed);
        Ok(Box::new(()))
    }
}

impl FakePlatform {
    fn feed(&self, bytes: &[u8]) {
        // Fora da trava do `live`: a captura nova liga com a trava da sessão tomada.
        let data = self.live.lock().unwrap().data.clone();
        if let Some(data) = data {
            (data.lock().unwrap())(bytes);
        }
    }

    fn stop(&self, error: &str) {
        let stopped = self.live.lock().unwrap().stopped.take();
        if let Some(mut stopped) = stopped {
            stopped(error.into());
        }
    }

    fn requests(&self) -> Vec<&'static str> {
        self.requests.lock().unwrap().iter().map(kind).collect()
    }
}

fn collect() -> (Arc<Mutex<Vec<AudioPacket>>>, screenflow_session::media::AudioSink) {
    let packets = Arc::new(Mutex::new(Vec::new()));
    let keep = packets.clone();
    (packets, Box::new(move |packet| keep.lock().unwrap().push(packet)))
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn app(exe: &str, name: &str) -> MutedApp {
    MutedApp::new(exe, name)
}

#[test]
fn the_capture_falls_back_step_by_step_with_the_same_notices() {
    if !ffmpeg_ready() {
        return;
    }
    // Tudo funciona: só o app escolhido.
    let platform = Arc::new(FakePlatform { supported: true, ..Default::default() });
    let options = SystemAudioOptions { only_app: Some(app("spotify.exe", "Spotify")), ..Default::default() };
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, options).unwrap();
    assert_eq!(capture.separation(), "só o som de Spotify");
    assert_eq!(capture.only_app().as_deref(), Some("Spotify"));
    assert!(capture.separated() && capture.take_notices().is_empty());
    assert_eq!(platform.requests(), ["only"]);
    assert_eq!(capture.description(), "48000 Hz, 2 canais, 32 bits float → Opus 128 kbps (baixa latência, 10 ms) · só o som de Spotify");

    // Nada separa: cai no som todo, com um aviso por queda.
    let platform = Arc::new(FakePlatform { supported: true, ..Default::default() });
    *platform.refuse.lock().unwrap() = vec!["only", "without", "self"];
    let options = SystemAudioOptions { only_app: Some(app("spotify.exe", "Spotify")), muted_apps: vec![app("discord.exe", "Discord")], ..Default::default() };
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, options).unwrap();
    assert_eq!(platform.requests(), ["only", "without", "self", "everything"]);
    assert_eq!(capture.separation(), "todo o som do PC");
    assert!(!capture.separated() && capture.only_app().is_none());
    assert_eq!(
        capture.take_notices(),
        [
            "Não deu para mandar só o som de Spotify (recusado (only)). Vai o som do PC.",
            "Não deu para tirar o som de Discord da transmissão (recusado (without)).",
            "O som do PC vai completo, com a voz da rede junto: o Windows não deixou separar (recusado (self)).",
        ]
    );

    // Tirar apps: a mistura sem eles e a voz da rede.
    let platform = Arc::new(FakePlatform { supported: true, ..Default::default() });
    let options = SystemAudioOptions { muted_apps: vec![app("discord.exe", "Discord"), app("chrome.exe", "Chrome")], ..Default::default() };
    let capture = SystemAudioCapture::new(platform.clone(), &PROFILE, options).unwrap();
    assert!(capture.separation().starts_with("sem ") && capture.separation().contains("a voz da rede"));
    assert!(matches!(&platform.requests.lock().unwrap()[0], CaptureRequest::Without(exes) if exes.len() == 2));

    // Sem o loopback de processo (Windows antigo): só app escolhido avisa e vai tudo, sem tentar separar.
    let platform = Arc::new(FakePlatform::default());
    let options = SystemAudioOptions { only_app: Some(app("spotify.exe", "Spotify")), ..Default::default() };
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, options).unwrap();
    assert_eq!(platform.requests(), ["everything"]);
    assert_eq!(capture.take_notices(), ["Não deu para mandar só o som de Spotify (precisa do Windows 10 versão 2004 ou mais novo). Vai o som do PC."]);
    // Reabrir com o mesmo problema não repete o aviso.
    capture.configure(SystemAudioOptions { only_app: Some(app("spotify.exe", "Spotify")), muted_apps: vec![app("discord.exe", "Discord")], ..Default::default() });
    wait_until("reabrir", Duration::from_secs(3), || platform.requests().len() == 2);
    std::thread::sleep(Duration::from_millis(50));
    assert!(capture.take_notices().is_empty());
    assert!(capture.last_notice().unwrap().contains("só o som de Spotify"));
}

#[test]
fn device_audio_becomes_opus_frames_with_their_time() {
    if !ffmpeg_ready() {
        return;
    }
    // 44,1 kHz, 6 canais, 16 bits: o swresample converte para 48 kHz estéreo.
    let platform = Arc::new(FakePlatform { supported: true, ..Default::default() });
    *platform.format.lock().unwrap() = Some(PcmFormat { sample_rate: 44_100, channels: 6, bits: 16, float: false });
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, SystemAudioOptions::default()).unwrap();
    let (packets, sink) = collect();
    capture.start(sink).unwrap();
    let frames = 4410; // 100 ms
    let mut bytes = Vec::new();
    for i in 0..frames {
        let value = ((i as f32 * 0.05).sin() * 8000.0) as i16;
        for _ in 0..6 {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    let before = screenflow_protocol::clock::now_us();
    platform.feed(&bytes);
    let got = packets.lock().unwrap().clone();
    // 100 ms viram uns 9 quadros de 10 ms (o swresample guarda um pouco), cada um 10 ms depois do anterior.
    assert!((8..=10).contains(&got.len()), "{} quadros", got.len());
    assert!(got.iter().all(|p| !p.data.is_empty()));
    for pair in got.windows(2) {
        assert_eq!(pair[1].timestamp_us - pair[0].timestamp_us, 10_000);
    }
    // O primeiro quadro começa uns 100 ms antes da chegada do bloco.
    let lead = before - got[0].timestamp_us;
    assert!((90_000..=110_000).contains(&lead), "{lead} µs");
    assert!(capture.meter().level() > 0.0);

    // Pausado (ninguém assistindo): mede, mas não manda nada.
    capture.set_paused(true);
    platform.feed(&bytes);
    assert_eq!(packets.lock().unwrap().len(), got.len());
    capture.set_paused(false);

    // O volume do PC em −20 dB: o som que vai é corrigido para cima (ganho > 1), e desligar a opção volta a 1.
    (platform.volume.lock().unwrap().as_ref().unwrap())(-20.0, false);
    platform.feed(&bytes);
    platform.feed(&bytes);
    assert!(capture.volume_gain() > 1.0, "{}", capture.volume_gain());
    capture.configure(SystemAudioOptions { keep_volume: false, ..Default::default() });
    platform.feed(&bytes);
    assert_eq!(capture.volume_gain(), 1.0);
    assert_eq!(platform.requests(), ["self"], "manter o volume não reabre a captura");
}

#[test]
fn twenty_four_bit_audio_is_widened_like_the_csharp_version() {
    // Os mesmos valores do `Widen` da 1.8.5: (b0 << 8 | b1 << 16 | b2 << 24) >> 8, dividido por 2^23.
    let raw = [0x00, 0x00, 0x80, 0xFF, 0xFF, 0x7F, 0x01, 0x00, 0x00, 0xFF, 0xFF, 0xFF];
    let floats: Vec<f32> = widen(&raw).as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
    assert_eq!(floats, [-1.0, 8_388_607.0 / 8_388_608.0, 1.0 / 8_388_608.0, -1.0 / 8_388_608.0]);
    if !ffmpeg_ready() {
        return;
    }
    let platform = Arc::new(FakePlatform::default());
    *platform.format.lock().unwrap() = Some(PcmFormat { sample_rate: 48_000, channels: 2, bits: 24, float: false });
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, SystemAudioOptions::default()).unwrap();
    let (packets, sink) = collect();
    capture.start(sink).unwrap();
    let block: Vec<u8> = tone_block(0, 480).iter().flat_map(|s| (((s * 8_388_607.0) as i32).to_le_bytes())[..3].to_vec()).collect();
    for _ in 0..10 {
        platform.feed(&block);
    }
    assert!(!packets.lock().unwrap().is_empty());
    // O tom (pico 0,66) chega com o nível certo: 24 bits lidos como float dariam lixo.
    let level = capture.meter().level();
    assert!(level > 0.05 && level < 1.0, "{level}");
}

#[test]
fn the_capture_restarts_when_it_stops_or_the_output_changes() {
    if !ffmpeg_ready() {
        return;
    }
    let platform = Arc::new(FakePlatform::default());
    let mut capture = SystemAudioCapture::new(platform.clone(), &PROFILE, SystemAudioOptions::default()).unwrap();
    let (packets, sink) = collect();
    capture.start(sink).unwrap();
    let block: Vec<u8> = tone_block(0, 960).iter().flat_map(|s| s.to_le_bytes()).collect();

    // A captura parou com erro: reabre sozinha (depois de 400 ms) e o som continua; um bloco atrasado da captura velha
    // é ignorado.
    let old = platform.live.lock().unwrap().data.clone().unwrap();
    platform.stop("o dispositivo sumiu");
    wait_until("reabrir", Duration::from_secs(3), || platform.requests().len() == 2);
    wait_until("a nova captura ligar", Duration::from_secs(3), || platform.live.lock().unwrap().data.is_some());
    (old.lock().unwrap())(&block);
    assert!(packets.lock().unwrap().is_empty(), "bloco da captura velha");
    platform.feed(&block);
    assert!(!packets.lock().unwrap().is_empty());

    // A saída padrão mudou e reabrir falha uma vez: tenta de novo em 1 s e avisa que o som voltou.
    platform.everything_failures.store(1, Ordering::SeqCst);
    (platform.output_changed.lock().unwrap().as_ref().unwrap())();
    wait_until("a nova tentativa", Duration::from_secs(5), || platform.requests().len() == 4);
    assert_eq!(capture.take_notices(), ["O som da transmissão voltou."]);
    let before = packets.lock().unwrap().len();
    platform.feed(&block);
    assert!(packets.lock().unwrap().len() > before);

    // Trocar os apps tirados reabre na hora; repetir os mesmos não reabre.
    let options = SystemAudioOptions { muted_apps: vec![app("discord.exe", "Discord")], ..Default::default() };
    capture.configure(options.clone());
    wait_until("reabrir com os apps novos", Duration::from_secs(3), || platform.requests().len() == 5);
    capture.configure(options);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(platform.requests().len(), 5);
}

#[test]
fn the_framer_splits_blocks_into_frames_with_their_start_time() {
    if !ffmpeg_ready() {
        return;
    }
    let meter = Arc::new(screenflow_media::meter::AudioMeter::default());
    let mut framer = OpusFramer::new(&PROFILE, meter).unwrap();
    // 15 ms + 15 ms: o primeiro quadro sai no primeiro bloco; o segundo começa nele (10 ms depois) e termina no outro;
    // o terceiro começa 5 ms dentro do segundo bloco.
    let a = framer.push(&tone_block(0, 720), 1_000_000);
    assert_eq!(a.iter().map(|p| p.timestamp_us).collect::<Vec<_>>(), [1_000_000]);
    let b = framer.push(&tone_block(720, 720), 1_015_000);
    assert_eq!(b.iter().map(|p| p.timestamp_us).collect::<Vec<_>>(), [1_010_000, 1_020_000]);
    // Pausado, o pedaço guardado é jogado fora: o próximo quadro começa no bloco seguinte.
    framer.push(&tone_block(0, 240), 1_030_000);
    framer.paused().store(true, Ordering::SeqCst);
    assert!(framer.push(&tone_block(0, 480), 1_035_000).is_empty());
    framer.paused().store(false, Ordering::SeqCst);
    let c = framer.push(&tone_block(0, 480), 2_000_000);
    assert_eq!(c.iter().map(|p| p.timestamp_us).collect::<Vec<_>>(), [2_000_000]);
}
