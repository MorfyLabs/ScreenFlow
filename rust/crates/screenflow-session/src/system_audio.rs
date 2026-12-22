//! O som do PC de quem transmite (porta do `SystemAudioCapture`, do `OpusFramer` e do `ToneAudioSource` de
//! `AudioPipeline.cs` da 1.8.5, e do `AudioRetry.cs`). A captura em si (WASAPI no Windows: loopback de processo, mistura
//! por app ou loopback normal) é do sistema, atrás de [`AudioPlatform`]; aqui fica o resto: a escolha da captura com as
//! quedas e os avisos, a conversão para 48 kHz estéreo float (swresample, com o PCM de 24 bits virando float antes), a
//! correção do volume do PC, os quadros do Opus com a hora de cada um e o reinício com espera crescente quando o
//! dispositivo de saída muda ou a captura para.

use crate::media::{AudioPacket, AudioSink, AudioSource};
use screenflow_ffmpeg::audio::{OpusEncoder, Resampler, SampleFormat};
use screenflow_media::app_audio::MutedApp;
use screenflow_media::audio::{AudioProfile, CHANNELS, RetryBackoff, SAMPLE_RATE, VolumeCompensation};
use screenflow_media::meter::AudioMeter;
use screenflow_protocol::clock::now_us;
use screenflow_room::log;
use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ms desde que o programa abriu (o `Environment.TickCount64` da versão em C#, para a correção do volume).
fn tick_ms() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

// ───────────────────────── Quadros do Opus ─────────────────────────

/// Junta amostras convertidas (48 kHz estéreo float) em quadros do Opus. A hora de cada quadro vem do relógio de mídia
/// na chegada do bloco, então silêncios (o WASAPI não entrega nada quando nada toca) não atrasam o som.
pub struct OpusFramer {
    encoder: OpusEncoder,
    meter: Arc<AudioMeter>,
    frame: Vec<f32>,
    fill: usize,
    frame_start_us: i64,
    paused: Arc<AtomicBool>,
}

impl OpusFramer {
    pub fn new(profile: &AudioProfile, meter: Arc<AudioMeter>) -> Result<Self, String> {
        let encoder = OpusEncoder::for_stream(profile)?;
        let frame = vec![0f32; encoder.frame_samples() as usize * CHANNELS as usize];
        Ok(Self { encoder, meter, frame, fill: 0, frame_start_us: 0, paused: Arc::default() })
    }

    /// Pausado: continua medindo, mas não codifica nem manda (ninguém assistindo).
    pub fn paused(&self) -> Arc<AtomicBool> {
        self.paused.clone()
    }

    /// `start_us`: o instante (relógio de mídia) da primeira amostra do bloco. Devolve os pacotes que ficaram prontos.
    pub fn push(&mut self, interleaved: &[f32], start_us: i64) -> Vec<AudioPacket> {
        self.meter.add_interleaved(interleaved, CHANNELS as usize);
        let mut packets = Vec::new();
        if self.paused.load(Ordering::SeqCst) {
            self.fill = 0;
            return packets;
        }
        let mut offset = 0;
        while offset < interleaved.len() {
            if self.fill == 0 {
                self.frame_start_us = start_us + (offset / CHANNELS as usize) as i64 * 1_000_000 / SAMPLE_RATE as i64;
            }
            let take = (self.frame.len() - self.fill).min(interleaved.len() - offset);
            self.frame[self.fill..self.fill + take].copy_from_slice(&interleaved[offset..offset + take]);
            self.fill += take;
            offset += take;
            if self.fill < self.frame.len() {
                break;
            }
            self.fill = 0;
            if let Some(data) = self.encoder.encode(&self.frame) {
                packets.push(AudioPacket { data, timestamp_us: self.frame_start_us });
            }
        }
        packets
    }
}

// ───────────────────────── Tom de teste ─────────────────────────

const CHORDS: [[f64; 3]; 4] = [[261.63, 329.63, 392.00], [220.00, 261.63, 329.63], [174.61, 220.00, 261.63], [196.00, 246.94, 293.66]];

/// O bloco `block_index` (10 ms) do tom de teste: um acorde que muda a cada meio segundo, igual nos dois canais.
pub fn tone_block(position: i64, samples: usize) -> Vec<f32> {
    let chord = CHORDS[(position / (SAMPLE_RATE as i64 / 2)) as usize % CHORDS.len()];
    let mut block = vec![0f32; samples * CHANNELS as usize];
    for i in 0..samples {
        let t = (position + i as i64) as f64 / SAMPLE_RATE as f64;
        let value: f64 = chord.iter().map(|hz| (2.0 * std::f64::consts::PI * hz * t).sin()).sum();
        let sample = (value * 0.22) as f32;
        block[i * 2] = sample;
        block[i * 2 + 1] = sample;
    }
    block
}

/// Tom de teste no lugar do som do PC (autoteste e capturas de tela).
pub struct ToneAudioSource {
    profile: AudioProfile,
    meter: Arc<AudioMeter>,
    paused: Arc<AtomicBool>,
    framer: Option<OpusFramer>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ToneAudioSource {
    pub fn new(profile: &AudioProfile) -> Result<Self, String> {
        let meter = Arc::new(AudioMeter::default());
        let framer = OpusFramer::new(profile, meter.clone())?;
        Ok(Self { profile: *profile, meter, paused: framer.paused(), framer: Some(framer), stop: Arc::default(), thread: None })
    }

    /// Nível e espectro do que está saindo (o visualizador de quem transmite).
    pub fn meter(&self) -> Arc<AudioMeter> {
        self.meter.clone()
    }
}

impl AudioSource for ToneAudioSource {
    fn description(&self) -> String {
        format!("tom de teste → Opus {} kbps", self.profile.bitrate_kbps)
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    fn start(&mut self, sink: AudioSink) -> Result<(), String> {
        let Some(mut framer) = self.framer.take() else { return Ok(()) };
        let stop = self.stop.clone();
        let thread = std::thread::Builder::new()
            .name("ScreenFlow tom de teste".into())
            .spawn(move || {
                const BLOCK_MS: i64 = 10;
                let samples = (SAMPLE_RATE as i64 * BLOCK_MS / 1000) as usize;
                let clock = Instant::now();
                let (mut position, mut blocks) = (0i64, 0i64);
                while !stop.load(Ordering::SeqCst) {
                    let block = tone_block(position, samples);
                    for packet in framer.push(&block, now_us() - BLOCK_MS * 1000) {
                        sink(packet);
                    }
                    position += samples as i64;
                    blocks += 1;
                    let wait = blocks * BLOCK_MS - clock.elapsed().as_millis() as i64;
                    if wait > 0 {
                        std::thread::sleep(Duration::from_millis(wait as u64));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        self.thread = Some(thread);
        Ok(())
    }
}

impl Drop for ToneAudioSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ───────────────────────── Captura do som do PC ─────────────────────────

/// Como separar o som do PC: tirar a voz da rede e os sons do ScreenFlow, e quais apps tirar também. Com `only_app`
/// (festa de música), vai só o som desse app. `keep_volume`: o volume do PC de quem transmite não muda o som que vai
/// para quem assiste (1.3.0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemAudioOptions {
    pub separate_apps: bool,
    pub muted_apps: Vec<MutedApp>,
    pub only_app: Option<MutedApp>,
    pub keep_volume: bool,
}

impl Default for SystemAudioOptions {
    fn default() -> Self {
        Self { separate_apps: true, muted_apps: Vec::new(), only_app: None, keep_volume: true }
    }
}

impl SystemAudioOptions {
    fn clean(self) -> Self {
        let muted = MutedApp::normalize(&self.muted_apps.iter().cloned().map(Some).collect::<Vec<_>>());
        let only = MutedApp::normalize(&[self.only_app]).into_iter().next();
        Self { muted_apps: muted, only_app: only, ..self }
    }

    fn same_capture(&self, other: &Self) -> bool {
        self.separate_apps == other.separate_apps
            && self.only_app.as_ref().map(|a| &a.exe) == other.only_app.as_ref().map(|a| &a.exe)
            && self.muted_apps.iter().map(|a| &a.exe).eq(other.muted_apps.iter().map(|a| &a.exe))
    }
}

/// O formato do que a captura entrega.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: i32,
    pub channels: i32,
    pub bits: i32,
    pub float: bool,
}

/// Recebe os blocos de PCM (bytes no formato da captura), na thread da captura.
pub type PcmSink = Box<dyn FnMut(&[u8]) + Send>;
/// A captura parou com erro (o motivo).
pub type StoppedSink = Box<dyn FnMut(String) + Send>;

/// Uma captura de som do sistema já aberta (o `IWaveIn` da versão em C#). Soltá-la para tudo.
pub trait PcmCapture: Send {
    fn format(&self) -> PcmFormat;
    fn start(&mut self, data: PcmSink, stopped: StoppedSink) -> Result<(), String>;
}

/// Que captura abrir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureRequest {
    /// Só o som destes apps (pelo nome do .exe).
    OnlyApps(Vec<String>),
    /// Todo o som menos o destes apps e o do ScreenFlow.
    Without(Vec<String>),
    /// Todo o som menos o do ScreenFlow (este processo).
    ExcludingSelf,
    /// Todo o som do PC (loopback normal, buffer curto).
    Everything,
}

/// O sistema por trás do som do PC (WASAPI no Windows).
pub trait AudioPlatform: Send + Sync {
    /// O loopback de processo existe (Windows 10 2004 ou mais novo).
    fn process_loopback_supported(&self) -> bool;
    fn open(&self, request: &CaptureRequest) -> Result<Box<dyn PcmCapture>, String>;
    /// Avisa quando a saída padrão de som muda (enquanto o valor devolvido existir).
    fn watch_default_output(&self, changed: Box<dyn Fn() + Send + Sync>) -> Box<dyn Any + Send>;
    /// O volume (dB) e o mudo da saída padrão, agora e a cada mudança (enquanto o valor devolvido existir).
    fn watch_volume(&self, changed: Box<dyn Fn(f32, bool) + Send + Sync>) -> Result<Box<dyn Any + Send>, String>;
}

/// A captura escolhida: ela, a separação ("sem a voz da rede"), o app que vai sozinho e se o som está separado.
type Chosen = (Box<dyn PcmCapture>, String, Option<String>, bool);

/// O estado da captura (uma trava só, como o `_gate`).
struct Core {
    options: SystemAudioOptions,
    capture: Option<Box<dyn PcmCapture>>,
    /// Muda a cada captura aberta: um bloco de uma captura antiga é ignorado.
    capture_id: u64,
    resampler: Option<Resampler>,
    format: PcmFormat,
    framer: OpusFramer,
    compensation: Arc<VolumeCompensation>,
    volume_monitor: Option<Box<dyn Any + Send>>,
    bypass_logged: bool,
    started: bool,
    disposed: bool,
    description: String,
    separation: String,
    separated: bool,
    only_app: Option<String>,
    last_notice: Option<String>,
    notices: Vec<String>,
}

struct Shared<P: AudioPlatform> {
    platform: Arc<P>,
    profile: AudioProfile,
    core: Mutex<Core>,
    sink: Mutex<Option<Arc<AudioSink>>>,
    restart_generation: AtomicU64,
    next_capture: AtomicU64,
}

/// O som do PC, convertido e codificado em Opus. Com `separate_apps`, usa o loopback de processo: sem apps escolhidos,
/// uma captura "tudo menos o ScreenFlow"; com apps escolhidos, a mistura sem eles. Se isso falhar, cai no loopback normal
/// (todo o som do PC) e avisa. Se a saída padrão mudar (fone Bluetooth, por exemplo), a captura reinicia sozinha.
pub struct SystemAudioCapture<P: AudioPlatform + 'static> {
    shared: Arc<Shared<P>>,
    paused: Arc<AtomicBool>,
    meter: Arc<AudioMeter>,
    watcher: Option<Box<dyn Any + Send>>,
}

impl<P: AudioPlatform + 'static> SystemAudioCapture<P> {
    pub fn new(platform: Arc<P>, profile: &AudioProfile, options: SystemAudioOptions) -> Result<Self, String> {
        let meter = Arc::new(AudioMeter::default());
        let framer = OpusFramer::new(profile, meter.clone())?;
        let paused = framer.paused();
        let core = Core {
            options: options.clean(),
            capture: None,
            capture_id: 0,
            resampler: None,
            format: PcmFormat { sample_rate: SAMPLE_RATE, channels: CHANNELS, bits: 32, float: true },
            framer,
            compensation: Arc::new(VolumeCompensation::new()),
            volume_monitor: None,
            bypass_logged: false,
            started: false,
            disposed: false,
            description: String::new(),
            separation: String::new(),
            separated: false,
            only_app: None,
            last_notice: None,
            notices: Vec::new(),
        };
        let shared = Arc::new(Shared {
            platform,
            profile: *profile,
            core: Mutex::new(core),
            sink: Mutex::new(None),
            restart_generation: AtomicU64::new(0),
            next_capture: AtomicU64::new(1),
        });
        {
            let mut core = lock(&shared.core);
            Shared::open_capture(&shared, &mut core)?;
        }
        let weak = Arc::downgrade(&shared);
        let watcher = shared.platform.watch_default_output(Box::new(move || {
            if let Some(shared) = weak.upgrade() {
                Shared::restart(&shared, "dispositivo de saída padrão mudou", 400);
            }
        }));
        Ok(Self { shared, paused, meter, watcher: Some(watcher) })
    }

    /// Nível e espectro do que está sendo capturado (o visualizador de quem transmite).
    pub fn meter(&self) -> Arc<AudioMeter> {
        self.meter.clone()
    }

    /// O que está indo: "todo o som do PC", "sem a voz da rede" ou "sem Spotify e a voz da rede".
    pub fn separation(&self) -> String {
        lock(&self.shared.core).separation.clone()
    }

    /// O som está separado por app (a voz da rede fica fora). Falso: vai todo o som do PC.
    pub fn separated(&self) -> bool {
        lock(&self.shared.core).separated
    }

    /// O app que está indo sozinho (festa com "só o Spotify"). Nada: vai o som do PC.
    pub fn only_app(&self) -> Option<String> {
        lock(&self.shared.core).only_app.clone()
    }

    /// O último aviso para quem transmite.
    pub fn last_notice(&self) -> Option<String> {
        lock(&self.shared.core).last_notice.clone()
    }

    /// O volume do PC sendo desfeito agora (o ganho extra que vai para quem assiste; 1 = nada).
    pub fn volume_gain(&self) -> f32 {
        lock(&self.shared.core).compensation.current_gain()
    }

    /// Troca os apps que ficam fora (vale na hora, durante a transmissão).
    pub fn configure(&self, options: SystemAudioOptions) {
        let options = options.clean();
        {
            let mut core = lock(&self.shared.core);
            // Manter o volume liga e desliga na hora, sem reabrir a captura.
            core.compensation.set_enabled(options.keep_volume);
            let same = options.same_capture(&core.options);
            core.options = options;
            if same {
                return;
            }
        }
        Shared::restart(&self.shared, "apps tirados do som mudaram", 0);
    }
}

impl<P: AudioPlatform + 'static> Shared<P> {
    /// Escolhe a captura: só o app escolhido (festa de música), mistura sem os apps escolhidos, tudo menos o ScreenFlow
    /// ou, se nada disso abrir, tudo. Os avisos vão para `notices`.
    fn create_capture(&self, core: &mut Core) -> Result<Chosen, String> {
        let options = core.options.clone();
        let supported = self.platform.process_loopback_supported();
        if let Some(only) = &options.only_app {
            let opened = if supported {
                self.platform.open(&CaptureRequest::OnlyApps(vec![only.exe.clone()]))
            } else {
                Err("precisa do Windows 10 versão 2004 ou mais novo".into())
            };
            match opened {
                Ok(capture) => return Ok((capture, format!("só o som de {}", only.name), Some(only.name.clone()), true)),
                Err(error) => {
                    log::warn(&format!("Não deu para mandar só o som de {}: {error}", only.exe));
                    warn(core, format!("Não deu para mandar só o som de {} ({error}). Vai o som do PC.", only.name));
                }
            }
        }
        if options.separate_apps && supported {
            if !options.muted_apps.is_empty() {
                let muted = &options.muted_apps;
                match self.platform.open(&CaptureRequest::Without(muted.iter().map(|a| a.exe.clone()).collect())) {
                    Ok(capture) => {
                        let mut names: Vec<String> = muted.iter().map(|a| a.name.clone()).collect();
                        names.push("a voz da rede".into());
                        return Ok((capture, format!("sem {}", MutedApp::join_names(&names)), None, true));
                    }
                    Err(error) => {
                        log::warn(&format!("Não deu para separar o som por app: {error}"));
                        let names: Vec<String> = muted.iter().map(|a| a.name.clone()).collect();
                        warn(core, format!("Não deu para tirar o som de {} da transmissão ({error}).", MutedApp::join_names(&names)));
                    }
                }
            }
            match self.platform.open(&CaptureRequest::ExcludingSelf) {
                Ok(capture) => return Ok((capture, "sem a voz da rede".into(), None, true)),
                Err(error) => {
                    log::warn(&format!("Não deu para tirar os sons do ScreenFlow do som do PC: {error}"));
                    warn(core, format!("O som do PC vai completo, com a voz da rede junto: o Windows não deixou separar ({error})."));
                }
            }
        }
        let capture = self.platform.open(&CaptureRequest::Everything)?;
        Ok((capture, "todo o som do PC".into(), None, false))
    }

    fn open_capture(shared: &Arc<Self>, core: &mut Core) -> Result<(), String> {
        let (capture, separation, only_app, separated) = shared.create_capture(core)?;
        let mut format = capture.format();
        format.channels = format.channels.max(1);
        // 24 bits não existe no swresample: vira float antes (ver `widen`).
        let sample_format = if format.float && format.bits == 32 {
            SampleFormat::F32
        } else {
            match format.bits {
                16 => SampleFormat::S16,
                32 => SampleFormat::S32,
                _ => SampleFormat::F32,
            }
        };
        core.resampler = Some(Resampler::new(format.sample_rate, format.channels, sample_format, SAMPLE_RATE, CHANNELS)?);
        core.format = format;
        core.capture_id = shared.next_capture.fetch_add(1, Ordering::SeqCst);
        core.capture = Some(capture);
        Self::start_volume_compensation(shared, core);
        core.separation = separation.clone();
        core.separated = separated;
        core.only_app = only_app;
        let profile = &shared.profile;
        core.description = format!(
            "{} Hz, {} canais, {} bits{} → Opus {} kbps{} · {separation}",
            format.sample_rate,
            format.channels,
            format.bits,
            if format.float { " float" } else { "" },
            profile.bitrate_kbps,
            if profile.music { format!(" (música, {} ms, VBR)", profile.frame_ms) } else { format!(" (baixa latência, {} ms)", profile.frame_ms) },
        );
        log::info(&format!("Áudio do sistema: {}", core.description));
        Ok(())
    }

    /// Uma correção nova para cada captura (o dispositivo de saída pode ter mudado): lê o volume do dispositivo padrão e
    /// acompanha cada mudança. Sem conseguir ler o volume, o som vai como vem.
    fn start_volume_compensation(shared: &Arc<Self>, core: &mut Core) {
        let compensation = Arc::new(VolumeCompensation::new());
        compensation.set_enabled(core.options.keep_volume);
        core.compensation = compensation.clone();
        core.bypass_logged = false;
        core.volume_monitor = match shared.platform.watch_volume(Box::new(move |db, muted| compensation.set_volume(db, muted, tick_ms()))) {
            Ok(monitor) => Some(monitor),
            Err(error) => {
                log::debug(&format!("Sem ler o volume do PC (o som vai como vem): {error}"));
                None
            }
        };
    }

    /// Liga a captura aberta (os blocos dela vêm para `on_data`).
    fn start_capture(shared: &Arc<Self>, core: &mut Core) -> Result<(), String> {
        let id = core.capture_id;
        let Some(capture) = core.capture.as_mut() else { return Ok(()) };
        let data_shared = Arc::downgrade(shared);
        let stop_shared = Arc::downgrade(shared);
        capture.start(
            Box::new(move |bytes: &[u8]| {
                if let Some(shared) = data_shared.upgrade() {
                    shared.on_data(id, bytes);
                }
            }),
            Box::new(move |error: String| {
                let Some(shared) = stop_shared.upgrade() else { return };
                {
                    let core = lock(&shared.core);
                    if core.disposed || core.capture_id != id {
                        return;
                    }
                }
                log::warn(&format!("Captura de áudio parou: {error}"));
                Shared::restart(&shared, "a captura parou", 400);
            }),
        )
    }

    fn on_data(&self, id: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let packets = {
            let mut core = lock(&self.core);
            if core.disposed || core.capture_id != id || core.capture.is_none() {
                return;
            }
            let format = core.format;
            let bytes_per_frame = (format.bits / 8 * format.channels).max(1) as usize;
            let frames = bytes.len() / bytes_per_frame;
            if frames == 0 {
                return;
            }
            let start_us = now_us() - frames as i64 * 1_000_000 / format.sample_rate as i64;
            let widened;
            let input = if format.bits == 24 {
                widened = widen(&bytes[..frames * bytes_per_frame]);
                &widened[..]
            } else {
                bytes
            };
            let Some(resampler) = core.resampler.as_mut() else { return };
            let mut samples = resampler.convert(input);
            if samples.is_empty() {
                return;
            }
            core.compensation.process(&mut samples, CHANNELS as usize, tick_ms());
            if core.compensation.bypassed() && !core.bypass_logged {
                core.bypass_logged = true;
                log::info("O volume do PC não baixa o som capturado neste dispositivo (volume no hardware): nada a desfazer.");
            }
            core.framer.push(&samples, start_us)
        };
        if packets.is_empty() {
            return;
        }
        let sink = lock(&self.sink).clone();
        if let Some(sink) = sink {
            for packet in packets {
                sink(packet);
            }
        }
    }

    /// Solta a captura atual (o chamador a solta fora da trava: a thread dela pode estar esperando a trava no `on_data`).
    fn detach(core: &mut Core) -> Option<Box<dyn PcmCapture>> {
        core.volume_monitor = None;
        core.capture.take()
    }

    /// Fecha a captura atual e abre outra, com espera crescente se reabrir falha (o driver ainda está trocando de
    /// dispositivo); só desiste depois de várias tentativas e avisa quem transmite. Um reinício mais novo cancela as
    /// tentativas do anterior. Roda numa thread própria: falha de som não derruba nem atrasa o vídeo.
    fn restart(shared: &Arc<Self>, reason: &'static str, delay_ms: u64) {
        let generation = shared.restart_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let weak = Arc::downgrade(shared);
        let spawned = std::thread::Builder::new().name("ScreenFlow reabrir o som".into()).spawn(move || {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            let Some(shared) = weak.upgrade() else { return };
            let current = |shared: &Shared<P>| shared.restart_generation.load(Ordering::SeqCst) == generation;
            let old = {
                let mut core = lock(&shared.core);
                if core.disposed || !current(&shared) {
                    return;
                }
                log::info(&format!("Reiniciando a captura de áudio ({reason})."));
                Self::detach(&mut core)
            };
            drop(old);
            let mut backoff = RetryBackoff::new(None);
            loop {
                let (failure, broken) = {
                    let mut core = lock(&shared.core);
                    if core.disposed || !current(&shared) || core.capture.is_some() {
                        return;
                    }
                    let opened = Self::open_capture(&shared, &mut core).and_then(|()| if core.started { Self::start_capture(&shared, &mut core) } else { Ok(()) });
                    match opened {
                        Ok(()) => {
                            if backoff.retries() > 0 {
                                log::info(&format!("A captura de áudio voltou depois de {} nova(s) tentativa(s).", backoff.retries()));
                                warn(&mut core, "O som da transmissão voltou.".into());
                            }
                            return;
                        }
                        // Abriu pela metade: solta para a próxima tentativa começar limpa.
                        Err(failure) => (failure, Self::detach(&mut core)),
                    }
                };
                drop(broken);
                let Some(wait) = backoff.try_next() else {
                    let attempts = backoff.max_retries() + 1;
                    log::warn(&format!("Não deu para reabrir a captura de áudio depois de {attempts} tentativas ({reason}): {failure}"));
                    warn(
                        &mut lock(&shared.core),
                        format!("O som da transmissão parou e não voltou ({failure}). O vídeo continua. Reinicie a transmissão ou confira o dispositivo de saída de áudio."),
                    );
                    return;
                };
                log::warn(&format!(
                    "Não deu para reabrir a captura de áudio ({reason}): {failure}. Tentando de novo em {:.0} s ({} de {}).",
                    wait.as_secs_f64(),
                    backoff.retries(),
                    backoff.max_retries()
                ));
                std::thread::sleep(wait);
            }
        });
        if let Err(error) = spawned {
            log::warn(&format!("Não deu para reabrir a captura de áudio ({reason}): {error}"));
        }
    }
}

fn warn(core: &mut Core, message: String) {
    if core.last_notice.as_deref() == Some(message.as_str()) {
        return;
    }
    core.last_notice = Some(message.clone());
    core.notices.push(message);
}

/// PCM de 24 bits empacotado → float (o swresample não lê 24 bits).
pub fn widen(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 3 * 4);
    for p in raw.as_chunks::<3>().0 {
        let value = ((p[0] as i32) << 8 | (p[1] as i32) << 16 | (p[2] as i32) << 24) >> 8;
        out.extend_from_slice(&(value as f32 / 8_388_608.0).to_ne_bytes());
    }
    out
}

impl<P: AudioPlatform + 'static> AudioSource for SystemAudioCapture<P> {
    fn description(&self) -> String {
        lock(&self.shared.core).description.clone()
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }

    fn start(&mut self, sink: AudioSink) -> Result<(), String> {
        *lock(&self.shared.sink) = Some(Arc::new(sink));
        let mut core = lock(&self.shared.core);
        core.started = true;
        Shared::start_capture(&self.shared, &mut core)
    }

    fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut lock(&self.shared.core).notices)
    }
}

impl<P: AudioPlatform + 'static> Drop for SystemAudioCapture<P> {
    fn drop(&mut self) {
        self.watcher = None;
        let capture = {
            let mut core = lock(&self.shared.core);
            core.disposed = true;
            Shared::<P>::detach(&mut core)
        };
        drop(capture);
        *lock(&self.shared.sink) = None;
    }
}
