//! O som de quem assiste sem o sistema por trás: decodifica o Opus, recupera um pacote perdido pelo par da festa de
//! música, descarta o som atrasado demais em relação ao vídeo e guarda no [`JitterBuffer`] (o `AudioPlayer` do
//! `AudioPipeline.cs`). O sistema (WASAPI no Windows) só abre a saída de som e lê de uma [`PlaybackSource`], no ritmo da
//! placa; o volume "Transmissões" do mixer fica com ela, por cima do volume deste player.

use crate::media::{AudioPlayer, NoticeSink, PlaybackBackend};
use screenflow_ffmpeg::audio::OpusDecoder;
use screenflow_media::audio::{classify_audio_frame, AudioFrameAction, AudioProfile};
use screenflow_media::meter::AudioMeter;
use screenflow_media::playback::JitterBuffer;
use screenflow_protocol::clock::now_us;
use screenflow_protocol::media::audio_pair;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Mais que isso atrás do vídeo, o pacote é descartado para alcançar (o vídeo é mostrado assim que chega).
pub const MAX_LAG_MS: f64 = 80.0;

pub(crate) fn now() -> Duration {
    Duration::from_micros(now_us().max(0) as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Quem enche o trecho que a placa de som pede (com silêncio onde falta) e devolve quanto encheu.
pub type SourceReader = Arc<dyn Fn(&mut [f32]) -> usize + Send + Sync>;

/// O lado que a placa de som lê (estéreo intercalado, 48 kHz). Pode ser lido de qualquer thread.
#[derive(Clone)]
pub struct PlaybackSource {
    reader: SourceReader,
}

impl PlaybackSource {
    /// Uma fonte que lê de `reader` (o som de quem assiste, ou o mix da voz da sala).
    pub fn new(reader: SourceReader) -> Self {
        Self { reader }
    }

    /// A fonte de um buffer de jitter, no relógio do sistema.
    pub fn from_jitter(buffer: Arc<Mutex<JitterBuffer>>) -> Self {
        Self::new(Arc::new(move |out: &mut [f32]| {
            let count = out.len();
            lock(&buffer).read(out, 0, count, now())
        }))
    }

    /// Enche `buffer` com o próximo som (silêncio onde falta). Devolve `buffer.len()`.
    pub fn read(&self, buffer: &mut [f32]) -> usize {
        (self.reader)(buffer)
    }
}

/// Uma saída de som aberta. Fechada quando sai de escopo.
pub trait SpeakerOutput: Send {
    /// Toca na saída escolhida (nada: a padrão do sistema) sem reconectar.
    fn set_speaker(&mut self, speaker_id: Option<&str>);
}

/// Abre a saída de som que lê da fonte: (fonte, saída escolhida, avisos para a linha de estado).
pub type OutputOpener = Arc<dyn Fn(PlaybackSource, Option<&str>, NoticeSink) -> Result<Box<dyn SpeakerOutput>, String> + Send + Sync>;

/// A reprodução de quem assiste com o decoder Opus do FFmpeg e a saída de som dada.
pub struct DecodingPlayback {
    open_output: OutputOpener,
}

impl DecodingPlayback {
    pub fn new(open_output: OutputOpener) -> Self {
        Self { open_output }
    }
}

impl PlaybackBackend for DecodingPlayback {
    fn open_player(&self, volume: f32, profile: &AudioProfile, output: bool, speaker_id: Option<&str>, notice: NoticeSink)
        -> Result<Box<dyn AudioPlayer>, String> {
        let mut player = StreamAudio::new(volume, profile, output)?;
        if output {
            player.output = Some((self.open_output)(player.source(), speaker_id, notice)?);
        }
        Ok(Box::new(player))
    }
}

/// O player em si. As chamadas vêm da thread que recebe os pacotes; a placa lê pela [`PlaybackSource`].
pub struct StreamAudio {
    profile: AudioProfile,
    decoder: OpusDecoder,
    buffer: Arc<Mutex<JitterBuffer>>,
    output_enabled: bool,
    output: Option<Box<dyn SpeakerOutput>>,
    meter: Arc<AudioMeter>,
    last_sequence: Option<u32>,
    decoded: i64,
    recovered: i64,
}

impl StreamAudio {
    /// `output`: falso quando a pessoa desligou o som das transmissões (o medidor continua andando).
    pub fn new(volume: f32, profile: &AudioProfile, output: bool) -> Result<Self, String> {
        let mut buffer = JitterBuffer::new(profile.playback_min_ms(), profile.playback_max_target_ms(), false)
            .ok_or_else(|| "Limites do buffer de áudio inválidos.".to_string())?;
        buffer.volume = volume.clamp(0.0, 1.0);
        Ok(Self {
            profile: *profile,
            decoder: OpusDecoder::new(2, "opus")?,
            buffer: Arc::new(Mutex::new(buffer)),
            output_enabled: output,
            output: None,
            meter: Arc::new(AudioMeter::default()),
            last_sequence: None,
            decoded: 0,
            recovered: 0,
        })
    }

    pub fn source(&self) -> PlaybackSource {
        PlaybackSource::from_jitter(self.buffer.clone())
    }

    pub fn profile(&self) -> &AudioProfile {
        &self.profile
    }

    pub fn meter(&self) -> Arc<AudioMeter> {
        self.meter.clone()
    }

    pub fn packets_decoded(&self) -> i64 {
        self.decoded
    }

    pub fn underruns(&self) -> i64 {
        lock(&self.buffer).underruns()
    }

    pub fn volume(&self) -> f32 {
        lock(&self.buffer).volume
    }

    fn decode(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let samples = self.decoder.decode_stereo(data);
        if samples.is_empty() {
            return;
        }
        self.meter.add_interleaved(&samples, 2);
        if self.output_enabled {
            lock(&self.buffer).write(&samples, now());
        }
        self.decoded += 1;
    }
}

impl AudioPlayer for StreamAudio {
    fn is_music(&self) -> bool {
        self.profile.music
    }

    fn new_stream(&mut self) {
        // Uma conexão nova: a numeração da festa recomeça e o que sobrou da anterior não toca por cima.
        self.last_sequence = None;
        self.decoder.reset();
    }

    fn play(&mut self, opus: &[u8], lag_ms: f64) {
        if lag_ms > MAX_LAG_MS {
            return;
        }
        self.decode(opus);
    }

    fn play_pair(&mut self, sequence: u32, payload: &[u8]) {
        let Some((current, previous)) = audio_pair::unpack(payload) else { return };
        match classify_audio_frame(self.last_sequence, sequence, !previous.is_empty()) {
            AudioFrameAction::Drop => return, // repetido ou atrasado
            AudioFrameAction::RecoverPrevious => {
                self.decode(previous);
                self.recovered += 1;
            }
            // O host começou outra transmissão (a contagem recomeçou): toca a nova em vez de esperar a antiga.
            AudioFrameAction::Restart => self.decoder.reset(),
            AudioFrameAction::Play => {}
        }
        self.last_sequence = Some(sequence);
        self.decode(current);
    }

    fn set_volume(&mut self, volume: f32) {
        lock(&self.buffer).volume = volume.clamp(0.0, 1.0);
    }

    fn set_speaker(&mut self, speaker_id: Option<&str>) {
        if let Some(output) = self.output.as_mut() {
            output.set_speaker(speaker_id);
        }
    }

    fn meter(&self) -> Option<Arc<AudioMeter>> {
        Some(self.meter.clone())
    }

    fn buffered_ms(&self) -> f64 {
        lock(&self.buffer).buffered().as_secs_f64() * 1000.0
    }

    fn packets_recovered(&self) -> i64 {
        self.recovered
    }
}
