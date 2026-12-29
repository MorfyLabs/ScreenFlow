//! A saída da voz da sala sem o sistema por trás (o `VoiceOutput` e o `CueSampleProvider` de `VoiceMedia.cs`): cada
//! pessoa tem um [`JitterBuffer`], todos são somados; as vozes passam pelo ganho de ensurdecer e pelo volume "VOIP" do
//! mixer, os avisos (alguém entrou, saiu, mudo, microfone ligado) pelo "Sons do aplicativo"; eles só se juntam no fim,
//! com o volume geral, num limitador que impede o estouro quando várias pessoas falam alto ao mesmo tempo. A soma segue
//! a do `MixingSampleProvider` do NAudio (da última entrada para a primeira; quem acaba sai do mix).

use crate::playback::JitterBuffer;
use crate::voice::{PeakLimiter, gain_ramp};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub const SAMPLE_RATE: i32 = 48_000;
pub const CHANNELS: usize = 2;
/// O teto do limitador do fim do mix.
pub const LIMITER_CEILING: f32 = 0.97;
/// O NAudio não deixa passar de 1024 entradas num mix.
const MAX_INPUTS: usize = 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sons curtos da voz (como os do Discord): alguém entrou, saiu, microfone mudo ou ligado.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceCue {
    Join,
    Leave,
    Mute,
    Unmute,
    /// Alguém da chamada começou a transmitir.
    Live,
}

/// Uma nota: a frequência, quando começa e quanto dura (ms).
pub type Note = (f64, usize, usize);

/// Todos os avisos tocam um pouco mais graves do que as notas escritas.
const PITCH: f64 = 0.75;

/// Um tom redondo, que nasce macio e some como um sininho. Mono, 48 kHz; as notas podem se sobrepor.
pub fn soft_tones(notes: &[Note], amplitude: f64) -> Vec<f32> {
    let rate = SAMPLE_RATE as usize;
    let total = notes.iter().map(|&(_, start, ms)| start + ms).max().unwrap_or(0) * rate / 1000;
    let mut out = vec![0f32; total];
    for &(hz, start, ms) in notes {
        let hz = hz * PITCH;
        let (first, count) = (start * rate / 1000, ms * rate / 1000);
        for i in 0..count {
            let s = i as f64 / rate as f64;
            let attack = ((s / 0.018).min(1.0) * std::f64::consts::FRAC_PI_2).sin().powi(2);
            let decay = (-s / (ms as f64 / 1000.0 * 0.32)).exp();
            let end = ((count - i) as f64 / (rate as f64 * 0.03)).min(1.0);
            let partial = |n: f64| (std::f64::consts::TAU * n * hz * s).sin();
            let tone = partial(1.0) + 0.12 * partial(2.0) * (-s / 0.05).exp() + 0.06 * partial(3.0) * (-s / 0.025).exp();
            out[first + i] += (tone * amplitude * attack * decay * end) as f32;
        }
    }
    out
}

/// O aviso inteiro: notas suaves, estéreo intercalado, 48 kHz.
pub fn cue_samples(cue: VoiceCue) -> Vec<f32> {
    let (notes, amplitude): (&[Note], f64) = match cue {
        VoiceCue::Join => (&[(587.33, 0, 240), (880.00, 80, 340)], 0.12),
        VoiceCue::Leave => (&[(880.00, 0, 220), (587.33, 80, 340)], 0.11),
        VoiceCue::Mute => (&[(440.00, 0, 140), (329.63, 55, 220)], 0.12),
        VoiceCue::Unmute => (&[(329.63, 0, 140), (440.00, 55, 220)], 0.12),
        VoiceCue::Live => (&[(392.00, 0, 240), (587.33, 90, 260), (783.99, 180, 400)], 0.12),
    };
    soft_tones(notes, amplitude).into_iter().flat_map(|value| [value, value]).collect()
}

/// Uma entrada do mix: a voz de uma pessoa (nunca acaba: falta vira silêncio) ou um aviso (acaba quando toca todo).
enum Input {
    Voice(Arc<Mutex<JitterBuffer>>),
    Cue { samples: Arc<[f32]>, position: usize },
}

impl Input {
    fn read(&mut self, buffer: &mut [f32], now: Duration) -> usize {
        match self {
            Input::Voice(voice) => {
                let count = buffer.len();
                lock(voice).read(buffer, 0, count, now)
            }
            Input::Cue { samples, position } => {
                let n = buffer.len().min(samples.len() - *position);
                buffer[..n].copy_from_slice(&samples[*position..*position + n]);
                *position += n;
                n
            }
        }
    }
}

/// A soma do `MixingSampleProvider` (com `ReadFully`): da última entrada para a primeira, a primeira que lê copia e as
/// outras somam; quem devolve menos que o pedido sai; o que ninguém encheu é silêncio.
fn mix(inputs: &mut Vec<Input>, buffer: &mut [f32], scratch: &mut Vec<f32>, now: Duration) {
    let count = buffer.len();
    scratch.resize(count, 0.0);
    let mut output = 0usize;
    for index in (0..inputs.len()).rev() {
        let read = inputs[index].read(&mut scratch[..count], now);
        for n in 0..read {
            if n >= output {
                buffer[n] = scratch[n];
            } else {
                buffer[n] += scratch[n];
            }
        }
        output = output.max(read);
        if read < count {
            inputs.remove(index);
        }
    }
    if output < count {
        buffer[output..].fill(0.0);
    }
}

/// A saída da voz. A placa de som chama [`VoiceMix::read`]; a sala põe e tira as vozes e toca os avisos.
pub struct VoiceMix {
    voices: Vec<Input>,
    cues: Vec<Input>,
    deafened: bool,
    level: f32,
    voip_gain: f32,
    app_gain: f32,
    applied_deaf: f32,
    applied_voip: f32,
    applied_app: f32,
    applied_level: f32,
    limiter: PeakLimiter,
    voices_buffer: Vec<f32>,
    cues_buffer: Vec<f32>,
    scratch: Vec<f32>,
}

impl VoiceMix {
    /// `voip_gain` e `app_gain`: os volumes "VOIP" e "Sons do aplicativo" do mixer agora (já na curva do ouvido).
    pub fn new(volume: f32, voip_gain: f32, app_gain: f32) -> Self {
        let mut mix = VoiceMix {
            voices: Vec::new(),
            cues: Vec::new(),
            deafened: false,
            // O volume entra depois de montar a cadeia: a primeira leitura vai em rampa de 1 até ele.
            level: 1.0,
            voip_gain,
            app_gain,
            applied_deaf: 1.0,
            applied_voip: voip_gain,
            applied_app: app_gain,
            applied_level: 1.0,
            limiter: PeakLimiter::new(SAMPLE_RATE, LIMITER_CEILING, 80.0, CHANNELS as i32),
            voices_buffer: Vec::new(),
            cues_buffer: Vec::new(),
            scratch: Vec::new(),
        };
        mix.set_volume(volume);
        mix
    }

    /// Volume geral desta saída (0 a 1,5; a sala usa 1: o volume de verdade é o "VOIP" do mixer).
    pub fn volume(&self) -> f32 {
        self.level
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.level = volume.clamp(0.0, 1.5);
    }

    /// Fones desligados (ensurdecer): as vozes param de tocar (em rampa); só os avisos continuam.
    pub fn deafened(&self) -> bool {
        self.deafened
    }

    pub fn set_deafened(&mut self, deafened: bool) {
        self.deafened = deafened;
    }

    /// Os volumes "VOIP" e "Sons do aplicativo" do mixer mudaram.
    pub fn set_bus_gains(&mut self, voip_gain: f32, app_gain: f32) {
        self.voip_gain = voip_gain;
        self.app_gain = app_gain;
    }

    /// Quantas vezes o limitador do fim precisou agir.
    pub fn limiter_engaged(&self) -> i64 {
        self.limiter.engaged()
    }

    /// A voz de uma pessoa: começa em 40 ms e só cresce se a voz dela falhar no meio da fala.
    pub fn add_stream(&mut self) -> Arc<Mutex<JitterBuffer>> {
        let buffer = Arc::new(Mutex::new(JitterBuffer::new(40, 240, true).expect("buffer da voz")));
        if self.voices.len() < MAX_INPUTS {
            self.voices.push(Input::Voice(buffer.clone()));
        }
        buffer
    }

    pub fn remove_stream(&mut self, buffer: &Arc<Mutex<JitterBuffer>>) {
        self.voices.retain(|input| !matches!(input, Input::Voice(voice) if Arc::ptr_eq(voice, buffer)));
    }

    /// Quantas vozes estão no mix.
    pub fn streams(&self) -> usize {
        self.voices.len()
    }

    pub fn play(&mut self, cue: VoiceCue) {
        self.play_samples(cue_samples(cue));
    }

    /// Um aviso já pronto (estéreo intercalado, 48 kHz).
    pub fn play_samples(&mut self, samples: Vec<f32>) {
        if self.cues.len() < MAX_INPUTS {
            self.cues.push(Input::Cue { samples: samples.into(), position: 0 });
        }
    }

    /// Enche `buffer` (estéreo intercalado, 48 kHz) com o próximo som. Sempre devolve `buffer.len()`.
    pub fn read(&mut self, buffer: &mut [f32], now: Duration) -> usize {
        let count = buffer.len();
        let mut voices = std::mem::take(&mut self.voices_buffer);
        let mut cues = std::mem::take(&mut self.cues_buffer);
        voices.resize(count, 0.0);
        cues.resize(count, 0.0);
        // As vozes: soma, ensurdecer e "VOIP".
        mix(&mut self.voices, &mut voices, &mut self.scratch, now);
        gain_ramp(&mut voices, &mut self.applied_deaf, if self.deafened { 0.0 } else { 1.0 }, CHANNELS);
        gain_ramp(&mut voices, &mut self.applied_voip, self.voip_gain, CHANNELS);
        // Os avisos: soma e "Sons do aplicativo".
        mix(&mut self.cues, &mut cues, &mut self.scratch, now);
        gain_ramp(&mut cues, &mut self.applied_app, self.app_gain, CHANNELS);
        // O mix final (os avisos são a última entrada: copiados primeiro, as vozes somadas), o volume e o limitador.
        for i in 0..count {
            buffer[i] = cues[i] + voices[i];
        }
        gain_ramp(buffer, &mut self.applied_level, self.level, CHANNELS);
        self.limiter.process(buffer);
        self.voices_buffer = voices;
        self.cues_buffer = cues;
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn cues_are_two_short_notes_and_leave_the_mix_when_done() {
        for (cue, ms) in [(VoiceCue::Join, 420), (VoiceCue::Leave, 420), (VoiceCue::Mute, 275), (VoiceCue::Unmute, 275), (VoiceCue::Live, 580)] {
            let samples = cue_samples(cue);
            assert_eq!(samples.len(), ms * 48 * 2, "{cue:?}");
            assert!(samples.chunks(2).all(|p| p[0] == p[1]));
            let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!(peak > 0.05 && peak < 0.25, "{cue:?} {peak}");
        }
        let mut mix = VoiceMix::new(1.0, 1.0, 1.0);
        mix.play(VoiceCue::Join);
        let mut buffer = vec![0f32; 960 * 2];
        let mut heard = 0f32;
        for i in 0..25 {
            mix.read(&mut buffer, at(i * 20));
            heard = heard.max(buffer.iter().fold(0f32, |m, s| m.max(s.abs())));
        }
        assert!(heard > 0.05);
        assert!(mix.cues.is_empty());
        mix.read(&mut buffer, at(600));
        assert!(buffer.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn deafening_silences_voices_but_not_cues_and_the_limiter_caps_the_sum() {
        let mut mix = VoiceMix::new(1.0, 1.0, 1.0);
        let loud: Vec<f32> = (0..960 * 2).map(|i| if i % 4 < 2 { 0.9 } else { -0.9 }).collect();
        let voices: Vec<_> = (0..3).map(|_| mix.add_stream()).collect();
        let mut buffer = vec![0f32; 960 * 2];
        let mut peak = 0f32;
        for i in 0..30u64 {
            for voice in &voices {
                voice.lock().unwrap().write(&loud, at(i * 20));
            }
            mix.read(&mut buffer, at(i * 20));
            peak = peak.max(buffer.iter().fold(0f32, |m, s| m.max(s.abs())));
        }
        assert!(peak > 0.9 && peak <= LIMITER_CEILING + 1e-6, "{peak}");
        assert!(mix.limiter_engaged() > 0);
        assert_eq!(mix.streams(), 3);

        mix.set_deafened(true);
        mix.play(VoiceCue::Mute);
        for i in 30..33u64 {
            for voice in &voices {
                voice.lock().unwrap().write(&loud, at(i * 20));
            }
            mix.read(&mut buffer, at(i * 20));
        }
        // Já sem as vozes: só o aviso, bem abaixo delas.
        let quiet = buffer.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(quiet > 0.0 && quiet < 0.2, "{quiet}");

        mix.remove_stream(&voices[0]);
        assert_eq!(mix.streams(), 2);
    }

    #[test]
    fn volume_and_bus_gains_ramp_without_steps() {
        let mut mix = VoiceMix::new(0.5, 1.0, 1.0);
        assert_eq!(mix.volume(), 0.5);
        mix.set_volume(9.0);
        assert_eq!(mix.volume(), 1.5);
        mix.set_volume(0.5);
        let voice = mix.add_stream();
        let steady = vec![0.4f32; 960 * 2];
        let mut buffer = vec![0f32; 960 * 2];
        let mut last = Vec::new();
        for i in 0..10u64 {
            voice.lock().unwrap().write(&steady, at(i * 20));
            mix.read(&mut buffer, at(i * 20));
            last = buffer.clone();
        }
        assert!((last[last.len() - 1] - 0.2).abs() < 1e-3, "{}", last[last.len() - 1]);
        mix.set_bus_gains(0.0, 1.0);
        voice.lock().unwrap().write(&steady, at(200));
        mix.read(&mut buffer, at(200));
        // Desce em rampa ao longo do trecho: começa perto de 0,2 e termina em 0.
        assert!(buffer[0] > 0.19 && buffer[buffer.len() - 1].abs() < 1e-6);
        assert!(buffer.windows(4).step_by(2).all(|w| w[2] <= w[0] + 1e-7));
    }
}
