//! A voz de um PC na sala (porta do `VoiceEngine.cs` e da parte de `VoiceMedia.cs` sem o Windows): microfone → ganho do
//! microfone → portão de voz → ganho automático, compressor e limitador → Opus; e, na volta, um decoder, um nivelador e
//! um buffer por pessoa, todos somados numa saída só ([`VoiceMix`]). Só manda áudio quando tem voz (e não está mudo);
//! cada quadro leva o anterior junto. O microfone ([`VoiceInput`]) e a placa de som ([`OutputOpener`]) são do sistema
//! (WASAPI no Windows); aqui fica só o que não depende dele. (1.7.0) O cancelamento de ruído (RNNoise, [`NoiseSuppressor`])
//! vem antes do ganho do microfone e do portão.

use crate::noise::NoiseSuppressor;
use crate::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput, now};
use screenflow_ffmpeg::audio::{OpusDecoder, OpusEncoder, voice_format};
use screenflow_media::audio::{AudioFrameAction, PushToTalk, VoiceGate, classify_audio_frame, rms_db};
use screenflow_media::playback::JitterBuffer;
use screenflow_media::voice::{VoiceLeveler, VoiceProcessor};
use screenflow_media::voice_mix::{VoiceCue, VoiceMix};
use screenflow_room::log;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use uuid::Uuid;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Recebe cada quadro do microfone (mono, 48 kHz, 20 ms). O quadro é do microfone: quem recebe copia.
pub type FrameSink = Box<dyn FnMut(&[f32]) + Send>;

/// Um microfone (ou a voz de teste). Para ao sair de escopo.
pub trait VoiceInput: Send {
    fn description(&self) -> String;
    fn start(&mut self, frames: FrameSink);
}

/// Quadro pronto para enviar: número, volume (0–255), quadro atual e o anterior (vazio no começo da fala).
pub type EncodedSink = Arc<dyn Fn(u32, u8, &[u8], &[u8]) + Send + Sync>;

/// Voz de teste: "fala" (um tom com vibrato) por 2 s e fica 1 s em silêncio, em ciclo, no ritmo real. Usada no
/// autoteste. `amplitude`: 0,25 é uma voz normal; 0,02 imita um microfone bem baixo (−37 dBFS).
pub struct ToneVoiceInput {
    amplitude: f64,
    stop: Arc<AtomicBool>,
    produced: Arc<AtomicI64>,
    thread: Option<JoinHandle<()>>,
}

impl ToneVoiceInput {
    pub fn new(amplitude: f64) -> Self {
        Self { amplitude, stop: Arc::new(AtomicBool::new(false)), produced: Arc::new(AtomicI64::new(0)), thread: None }
    }

    pub fn frames_produced(&self) -> i64 {
        self.produced.load(Ordering::SeqCst)
    }

    /// O quadro que começa na amostra `position` (para conferir com a versão em C#).
    pub fn frame_at(amplitude: f64, position: i64, frame: &mut [f32]) {
        let rate = voice_format::SAMPLE_RATE as i64;
        let talking = position / rate % 3 != 2;
        for (i, sample) in frame.iter_mut().enumerate() {
            let t = (position + i as i64) as f64 / rate as f64;
            *sample = if talking { (amplitude * (2.0 * PI * (220.0 + 30.0 * (2.0 * PI * 5.0 * t).sin()) * t).sin()) as f32 } else { 0.0 };
        }
    }
}

impl VoiceInput for ToneVoiceInput {
    fn description(&self) -> String {
        if self.amplitude < 0.1 { "voz de teste (tom baixo)".into() } else { "voz de teste (tom)".into() }
    }

    fn start(&mut self, mut frames: FrameSink) {
        if self.thread.is_some() {
            return;
        }
        let (amplitude, stop, produced) = (self.amplitude, self.stop.clone(), self.produced.clone());
        self.thread = std::thread::Builder::new()
            .name("ScreenFlow voz de teste".into())
            .spawn(move || {
                let clock = Instant::now();
                let mut frame = vec![0f32; voice_format::FRAME_SAMPLES as usize];
                let mut position = 0i64;
                let mut count = 0u64;
                while !stop.load(Ordering::SeqCst) {
                    ToneVoiceInput::frame_at(amplitude, position, &mut frame);
                    position += frame.len() as i64;
                    frames(&frame);
                    produced.fetch_add(1, Ordering::SeqCst);
                    count += 1;
                    let due = Duration::from_millis(count * voice_format::FRAME_MS as u64);
                    if let Some(wait) = due.checked_sub(clock.elapsed()) {
                        std::thread::sleep(wait);
                    }
                }
            })
            .ok();
    }
}

impl Drop for ToneVoiceInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// O lado que manda: o tratamento do microfone e o Opus (uma trava só, como o `_encodeGate`).
struct Encoding {
    encoder: OpusEncoder,
    gate: VoiceGate,
    processor: VoiceProcessor,
    push_to_talk: PushToTalk,
    noise: NoiseSuppressor,
    noise_suppression: bool,
    work: Vec<f32>,
    previous: Vec<u8>,
    sequence: u32,
    frames_sent: i64,
    disposed: bool,
}

struct Sending {
    encoding: Mutex<Encoding>,
    muted: AtomicBool,
    sink: Mutex<Option<EncodedSink>>,
    clock: Instant,
}

impl Sending {
    fn tick_ms(&self) -> i64 {
        self.clock.elapsed().as_millis() as i64
    }

    fn on_frame(&self, input: &[f32]) {
        let sink = lock(&self.sink).clone();
        let mut guard = lock(&self.encoding);
        let encoding = &mut *guard;
        if encoding.disposed {
            return;
        }
        // O quadro do microfone é do microfone: o tratamento mexe numa cópia.
        let count = input.len().min(encoding.work.len());
        encoding.work[..count].copy_from_slice(&input[..count]);
        let frame = &mut encoding.work[..count];
        if encoding.noise_suppression {
            encoding.noise.process(frame);
        }
        encoding.processor.apply_manual_gain(frame);
        let open = encoding.push_to_talk.should_send(encoding.gate.process(frame), self.tick_ms());
        if self.muted.load(Ordering::SeqCst) || !open {
            encoding.previous.clear();
            return;
        }
        // Só quadros com voz de verdade (acima do limiar, não o "fim" do portão) ensinam o ganho automático.
        let speech = encoding.gate.level_db() >= encoding.gate.threshold_db();
        encoding.processor.process(frame, speech);
        let Some(data) = encoding.encoder.encode(frame).filter(|d| !d.is_empty()) else { return };
        let sequence = encoding.sequence;
        encoding.sequence = encoding.sequence.wrapping_add(1);
        if let Some(sink) = sink {
            sink(sequence, encoding.gate.level_byte(), &data, &encoding.previous);
        }
        encoding.previous = data;
        encoding.frames_sent += 1;
    }
}

/// A voz de uma pessoa que chega: decoder, nivelador e o buffer dela no mix.
struct RemoteVoice {
    decoder: OpusDecoder,
    leveler: VoiceLeveler,
    buffer: Option<Arc<Mutex<JitterBuffer>>>,
    last: Option<u32>,
    frames_decoded: i64,
    frames_recovered: i64,
    level_db: Option<f64>,
}

impl RemoteVoice {
    fn receive(&mut self, sequence: u32, current: &[u8], previous: &[u8]) {
        match classify_audio_frame(self.last, sequence, !previous.is_empty()) {
            // Repetido ou fora de ordem.
            AudioFrameAction::Drop => return,
            AudioFrameAction::RecoverPrevious => {
                self.play(previous);
                self.frames_recovered += 1;
            }
            AudioFrameAction::Restart => {
                // A pessoa saiu e voltou (ou reabriu o app) sem este PC ver: decoder novo, do zero.
                log::debug("Voz: a contagem de uma pessoa recomeçou; voltando a tocar a voz dela.");
                self.decoder.reset();
            }
            AudioFrameAction::Play => {}
        }
        self.last = Some(sequence);
        self.play(current);
    }

    fn play(&mut self, data: &[u8]) {
        let mut samples = self.decoder.decode_voice(data);
        if samples.is_empty() {
            return;
        }
        self.frames_decoded += 1;
        self.leveler.process(&mut samples);
        // O nível da fala que chega (para o autoteste e o diagnóstico): só quadros com som contam.
        let level = rms_db(&samples);
        if level > -50.0 {
            self.level_db = Some(match self.level_db {
                Some(current) => current * 0.9 + level * 0.1,
                None => level,
            });
        }
        if let Some(buffer) = &self.buffer {
            lock(buffer).write(&samples, now());
        }
    }
}

#[derive(Default)]
struct Remotes {
    voices: HashMap<Uuid, RemoteVoice>,
    volumes: HashMap<Uuid, f32>,
    disposed: bool,
}

/// A voz deste PC na sala.
pub struct VoiceEngine {
    sending: Arc<Sending>,
    input: Mutex<Option<Box<dyn VoiceInput>>>,
    description: String,
    mix: Option<Arc<Mutex<VoiceMix>>>,
    output: Mutex<Option<Box<dyn SpeakerOutput>>>,
    remotes: Mutex<Remotes>,
    deafened: AtomicBool,
    leveler: AtomicBool,
}

impl VoiceEngine {
    /// `output`: quem abre a placa de som (nada: este PC não toca a voz dos outros, como `outputEnabled: false`).
    /// `voip_gain` e `app_gain`: os volumes "VOIP" e "Sons do aplicativo" do mixer agora.
    pub fn new(
        input: Box<dyn VoiceInput>, volume: f32, sensitivity: f64, output: Option<&OutputOpener>, speaker_id: Option<&str>,
        voip_gain: f32, app_gain: f32,
    ) -> Result<VoiceEngine, String> {
        let encoder = OpusEncoder::for_voice(voice_format::BITRATE_KBPS, 8, "voip")?;
        let mut gate = VoiceGate::new();
        gate.sensitivity = sensitivity;
        let encoding = Encoding {
            encoder,
            gate,
            processor: VoiceProcessor::new(voice_format::SAMPLE_RATE),
            push_to_talk: PushToTalk::new(),
            noise: NoiseSuppressor::new(),
            noise_suppression: false,
            work: vec![0f32; voice_format::FRAME_SAMPLES as usize],
            previous: Vec::new(),
            sequence: 0,
            frames_sent: 0,
            disposed: false,
        };
        let mut mix = None;
        let mut speaker = None;
        if let Some(open) = output {
            let candidate = Arc::new(Mutex::new(VoiceMix::new(volume, voip_gain, app_gain)));
            let reader = candidate.clone();
            let source = PlaybackSource::new(Arc::new(move |buffer: &mut [f32]| lock(&reader).read(buffer, now())));
            match open(source, speaker_id, Box::new(|text: String| log::info(&format!("Voz: {text}")))) {
                Ok(opened) => {
                    mix = Some(candidate);
                    speaker = Some(opened);
                }
                Err(error) => log::warn(&format!("Saída da voz indisponível: {error}")),
            }
        }
        Ok(VoiceEngine {
            sending: Arc::new(Sending { encoding: Mutex::new(encoding), muted: AtomicBool::new(false), sink: Mutex::new(None), clock: Instant::now() }),
            description: input.description(),
            input: Mutex::new(Some(input)),
            mix,
            output: Mutex::new(speaker),
            remotes: Mutex::new(Remotes::default()),
            deafened: AtomicBool::new(false),
            leveler: AtomicBool::new(true),
        })
    }

    /// Quem recebe os quadros prontos para enviar (a sala).
    pub fn on_frame_encoded(&self, sink: EncodedSink) {
        *lock(&self.sending.sink) = Some(sink);
    }

    /// Liga o microfone.
    pub fn start(&self) {
        let sending = self.sending.clone();
        if let Some(input) = lock(&self.input).as_mut() {
            input.start(Box::new(move |frame| sending.on_frame(frame)));
        }
    }

    pub fn input_description(&self) -> &str {
        &self.description
    }

    pub fn muted(&self) -> bool {
        self.sending.muted.load(Ordering::SeqCst)
    }

    pub fn set_muted(&self, muted: bool) {
        self.sending.muted.store(muted, Ordering::SeqCst);
    }

    pub fn deafened(&self) -> bool {
        self.deafened.load(Ordering::SeqCst)
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.deafened.store(deafened, Ordering::SeqCst);
        if let Some(mix) = &self.mix {
            lock(mix).set_deafened(deafened);
        }
    }

    pub fn volume(&self) -> f32 {
        self.mix.as_ref().map_or(1.0, |m| lock(m).volume())
    }

    pub fn set_volume(&self, volume: f32) {
        if let Some(mix) = &self.mix {
            lock(mix).set_volume(volume);
        }
    }

    /// Os volumes "VOIP" e "Sons do aplicativo" do mixer mudaram.
    pub fn set_bus_gains(&self, voip_gain: f32, app_gain: f32) {
        if let Some(mix) = &self.mix {
            lock(mix).set_bus_gains(voip_gain, app_gain);
        }
    }

    /// Toca na saída escolhida (nada: a padrão do sistema).
    pub fn set_speaker(&self, speaker_id: Option<&str>) {
        if let Some(output) = lock(&self.output).as_mut() {
            output.set_speaker(speaker_id);
        }
    }

    pub fn sensitivity(&self) -> f64 {
        lock(&self.sending.encoding).gate.sensitivity
    }

    pub fn set_sensitivity(&self, value: f64) {
        lock(&self.sending.encoding).gate.sensitivity = value;
    }

    /// (1.5.0) Volume do microfone em dB (−12 a +24), antes do portão de voz.
    pub fn mic_gain_db(&self) -> f64 {
        lock(&self.sending.encoding).processor.manual_gain_db()
    }

    pub fn set_mic_gain_db(&self, value: f64) {
        lock(&self.sending.encoding).processor.set_manual_gain_db(value);
    }

    /// (1.5.0) Ajuste automático do volume do microfone.
    pub fn auto_gain(&self) -> bool {
        lock(&self.sending.encoding).processor.auto_gain
    }

    pub fn set_auto_gain(&self, value: bool) {
        lock(&self.sending.encoding).processor.auto_gain = value;
    }

    /// O ganho que o ajuste automático está usando agora (dB).
    pub fn auto_gain_db(&self) -> f64 {
        lock(&self.sending.encoding).processor.auto_gain_db()
    }

    /// (1.7.0) Cancelamento de ruído (RNNoise) no microfone, antes do portão de voz.
    pub fn noise_suppression(&self) -> bool {
        lock(&self.sending.encoding).noise_suppression
    }

    /// Liga ou desliga o cancelamento de ruído (só liga se a biblioteca carregou).
    pub fn set_noise_suppression(&self, value: bool) {
        let mut encoding = lock(&self.sending.encoding);
        encoding.noise_suppression = value && encoding.noise.available();
    }

    /// O cancelamento de ruído está disponível neste PC (a biblioteca carregou).
    pub fn noise_suppression_available(&self) -> bool {
        lock(&self.sending.encoding).noise.available()
    }

    /// Apertar para falar: com ele ligado, a voz só vai enquanto a tecla está apertada.
    pub fn set_push_to_talk(&self, enabled: bool) {
        lock(&self.sending.encoding).push_to_talk.enabled = enabled;
    }

    pub fn set_push_to_talk_held(&self, held: bool) {
        let now = self.sending.tick_ms();
        lock(&self.sending.encoding).push_to_talk.set_held(held, now);
    }

    /// (1.5.0) Iguala o volume de quem chega baixo (ou numa versão antiga) com o dos outros.
    pub fn leveler(&self) -> bool {
        self.leveler.load(Ordering::SeqCst)
    }

    pub fn set_leveler(&self, value: bool) {
        self.leveler.store(value, Ordering::SeqCst);
        for remote in lock(&self.remotes).voices.values_mut() {
            remote.leveler.enabled = value;
        }
    }

    /// Quantas vezes o limitador da saída precisou agir.
    pub fn output_limited(&self) -> i64 {
        self.mix.as_ref().map_or(0, |m| lock(m).limiter_engaged())
    }

    /// Você está falando agora (portão aberto e microfone ligado).
    pub fn is_speaking(&self) -> bool {
        if self.muted() {
            return false;
        }
        let now = self.sending.tick_ms();
        let encoding = lock(&self.sending.encoding);
        encoding.push_to_talk.should_send(encoding.gate.is_open(), now)
    }

    /// Volume do microfone em dBFS (mesmo mudo, para o medidor das configurações).
    pub fn input_level_db(&self) -> f64 {
        lock(&self.sending.encoding).gate.level_db()
    }

    pub fn frames_sent(&self) -> i64 {
        lock(&self.sending.encoding).frames_sent
    }

    pub fn frames_decoded(&self) -> i64 {
        lock(&self.remotes).voices.values().map(|r| r.frames_decoded).sum()
    }

    pub fn frames_recovered(&self) -> i64 {
        lock(&self.remotes).voices.values().map(|r| r.frames_recovered).sum()
    }

    /// (1.5.0) O nível da fala mais alta que está chegando (dBFS), já com o nivelador. Nada sem ninguém falando.
    pub fn heard_level_db(&self) -> Option<f64> {
        lock(&self.remotes).voices.values().filter_map(|r| r.level_db).fold(None, |max, level| Some(max.map_or(level, |m: f64| m.max(level))))
    }

    /// Quadro de voz de outra pessoa. Recupera um quadro perdido com a cópia que vem no seguinte.
    pub fn receive(&self, peer: Uuid, sequence: u32, current: &[u8], previous: &[u8]) {
        if self.deafened() {
            return;
        }
        let mut remotes = lock(&self.remotes);
        if remotes.disposed {
            return;
        }
        if !remotes.voices.contains_key(&peer) {
            let decoder = match OpusDecoder::new(1, "opus voz") {
                Ok(decoder) => decoder,
                Err(error) => {
                    log::warn(&format!("Não deu para tocar a voz de outra pessoa: {error}"));
                    return;
                }
            };
            let buffer = self.mix.as_ref().map(|m| lock(m).add_stream());
            if let Some(buffer) = &buffer {
                lock(buffer).volume = remotes.volumes.get(&peer).copied().unwrap_or(1.0);
            }
            let mut leveler = VoiceLeveler::new();
            leveler.enabled = self.leveler();
            let remote = RemoteVoice { decoder, leveler, buffer, last: None, frames_decoded: 0, frames_recovered: 0, level_db: None };
            remotes.voices.insert(peer, remote);
        }
        if let Some(remote) = remotes.voices.get_mut(&peer) {
            remote.receive(sequence, current, previous);
        }
    }

    /// Volume de uma pessoa só (0 a 2), como o "Volume do usuário" do Discord.
    pub fn set_peer_volume(&self, peer: Uuid, volume: f32) {
        let mut remotes = lock(&self.remotes);
        remotes.volumes.insert(peer, volume);
        if let Some(buffer) = remotes.voices.get(&peer).and_then(|r| r.buffer.as_ref()) {
            lock(buffer).volume = volume;
        }
    }

    pub fn remove_peer(&self, peer: Uuid) {
        let removed = lock(&self.remotes).voices.remove(&peer);
        if let (Some(remote), Some(mix)) = (removed, &self.mix)
            && let Some(buffer) = &remote.buffer
        {
            lock(mix).remove_stream(buffer);
        }
    }

    /// Quantas pessoas têm voz tocando agora.
    pub fn remote_count(&self) -> usize {
        lock(&self.remotes).voices.len()
    }

    pub fn play(&self, cue: VoiceCue) {
        if let Some(mix) = &self.mix {
            lock(mix).play(cue);
        }
    }
}

impl Drop for VoiceEngine {
    fn drop(&mut self) {
        // O microfone para primeiro (a thread dele termina), depois o resto.
        lock(&self.input).take();
        lock(&self.sending.encoding).disposed = true;
        {
            let mut remotes = lock(&self.remotes);
            remotes.disposed = true;
            remotes.voices.clear();
        }
        lock(&self.output).take();
    }
}
