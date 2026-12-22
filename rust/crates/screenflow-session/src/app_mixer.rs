//! Som do PC menos alguns apps (e menos o ScreenFlow) ou, na festa de música, só o som de alguns apps (porta do
//! `AppAudioMixer` da 1.8.5). O Windows só tira uma árvore de processos por captura, então cada app com som é capturado
//! separado (loopback de processo, "só este app e os filhos") e tudo é misturado aqui. O ritmo da mistura vem de uma
//! captura "tudo menos o ScreenFlow", que anda junto com o motor de áudio do Windows: cada pacote dela puxa a mesma
//! quantidade de áudio de cada app, então a mistura nunca adianta nem atrasa em relação ao som real. A lista de apps é
//! revista a cada segundo (um app que começa a tocar entra logo).
//!
//! As capturas, a tabela de processos e as sessões de som vêm de um [`MixerPlatform`] (o WASAPI no Windows).

use crate::system_audio::{PcmCapture, PcmFormat, PcmSink, StoppedSink};
use screenflow_media::app_audio::{MutedApp, ProcessEntry, choose_only, choose_processes};
use screenflow_media::audio::MixQueue;
use screenflow_room::log;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CHANNELS: usize = 2;
/// 20 ms: diferença de chegada entre as capturas.
const PREBUFFER_FRAMES: usize = 48_000 * 20 / 1000;
/// Acima de 120 ms guardados, o excesso sai.
const MAX_QUEUE_FRAMES: usize = 48_000 * 120 / 1000;
const MAX_SOURCES: usize = 24;
const SCAN_INTERVAL: Duration = Duration::from_secs(1);

/// O formato das capturas de processo (o Windows converte sozinho): 48 kHz estéreo float, o mesmo do Opus.
pub const CAPTURE_FORMAT: PcmFormat = PcmFormat { sample_rate: 48_000, channels: 2, bits: 32, float: true };

/// O que a mistura precisa do sistema.
pub trait MixerPlatform: Send + Sync + 'static {
    /// O processo do ScreenFlow (fica fora).
    fn own_process_id(&self) -> i32;
    /// A tabela de processos (id, pai, executável em minúsculas, hora de início).
    fn process_table(&self) -> Result<HashMap<i32, ProcessEntry>, String>;
    /// Os processos com sessão de som (tocando ou parados) nas saídas ligadas.
    fn sound_sessions(&self) -> Result<Vec<i32>, String>;
    /// Tudo que toca menos o ScreenFlow (o relógio da mistura), em [`CAPTURE_FORMAT`].
    fn excluding_self(&self) -> Result<Box<dyn PcmCapture>, String>;
    /// Só o que este processo e os filhos dele tocam, em [`CAPTURE_FORMAT`].
    fn only_process(&self, process_id: i32) -> Result<Box<dyn PcmCapture>, String>;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A captura de um app e a fila dele na mistura.
struct Source {
    /// Muda a cada captura aberta: o mesmo número de processo pode voltar com outra captura.
    serial: u64,
    started_at: i64,
    exe: String,
    capture: Box<dyn PcmCapture>,
    queue: MixQueue,
    alive: bool,
}

#[derive(Default)]
struct Gate {
    sources: HashMap<i32, Source>,
    /// Apps cuja captura falhou: não tenta de novo a cada segundo. Guarda a hora em que o processo começou, porque o
    /// Windows reaproveita os números de processo: sem isso, um app novo que pegasse o número de um que falhou nunca era
    /// capturado (o som dele sumia da transmissão sem aviso).
    failed: HashMap<i32, i64>,
}

struct Shared<P: MixerPlatform> {
    platform: Arc<P>,
    muted: HashSet<String>,
    only: Option<HashSet<String>>,
    gate: Mutex<Gate>,
    stopped: AtomicBool,
    stop_scan: (Mutex<bool>, Condvar),
    next_serial: AtomicU64,
}

/// A mistura (uma captura como as outras para o [`crate::system_audio::SystemAudioCapture`]).
pub struct AppAudioMixer<P: MixerPlatform> {
    shared: Arc<Shared<P>>,
    clock: Option<Box<dyn PcmCapture>>,
    scanner: Option<JoinHandle<()>>,
}

fn normalize(exes: &[String]) -> HashSet<String> {
    exes.iter().map(|e| MutedApp::normalize_exe(Some(e))).filter(|e| !e.is_empty()).collect()
}

/// Quando o processo começou (−1 se ele não está mais na tabela; 0 se o Windows não deixou ler).
fn started_at(table: &HashMap<i32, ProcessEntry>, id: i32) -> i64 {
    table.get(&id).map_or(-1, |entry| entry.started_at)
}

impl<P: MixerPlatform> AppAudioMixer<P> {
    /// Tudo menos estes apps e o ScreenFlow. Falha se o Windows não tiver o loopback de processo.
    pub fn open(platform: Arc<P>, muted_exes: &[String]) -> Result<Self, String> {
        Self::new(platform, normalize(muted_exes), None)
    }

    /// Só o som destes apps (e do que eles abriram). Falha se o Windows não tiver o loopback de processo.
    pub fn open_only(platform: Arc<P>, only_exes: &[String]) -> Result<Self, String> {
        Self::new(platform, HashSet::new(), Some(normalize(only_exes)))
    }

    fn new(platform: Arc<P>, muted: HashSet<String>, only: Option<HashSet<String>>) -> Result<Self, String> {
        let clock = platform.excluding_self()?;
        let shared = Arc::new(Shared {
            platform,
            muted,
            only,
            gate: Mutex::default(),
            stopped: AtomicBool::new(false),
            stop_scan: (Mutex::new(false), Condvar::new()),
            next_serial: AtomicU64::new(1),
        });
        Ok(Self { shared, clock: Some(clock), scanner: None })
    }

    /// Executáveis sendo capturados agora (para o log e o autoteste).
    pub fn captured_apps(&self) -> Vec<String> {
        let gate = lock(&self.shared.gate);
        let mut exes: Vec<String> = gate.sources.values().map(|s| s.exe.clone()).collect();
        exes.sort();
        exes.dedup();
        exes
    }

    /// Para sem esperar as threads (quem chama pode estar segurando uma trava que a mistura usa).
    fn stop(&self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        let (flag, signal) = &self.shared.stop_scan;
        *lock(flag) = true;
        signal.notify_all();
    }
}

impl<P: MixerPlatform> PcmCapture for AppAudioMixer<P> {
    fn format(&self) -> PcmFormat {
        CAPTURE_FORMAT
    }

    fn start(&mut self, mut data: PcmSink, mut stopped: StoppedSink) -> Result<(), String> {
        if self.scanner.is_some() {
            return Ok(());
        }
        Shared::scan(&self.shared)?;
        let Some(clock) = self.clock.as_mut() else { return Ok(()) };
        let weak = Arc::downgrade(&self.shared);
        let (mut mix, mut bytes) = (Vec::<f32>::new(), Vec::<u8>::new());
        clock.start(
            Box::new(move |block: &[u8]| {
                let Some(shared) = weak.upgrade() else { return };
                let frames = block.len() / (CHANNELS * 4);
                if frames == 0 || shared.stopped.load(Ordering::SeqCst) {
                    return;
                }
                let length = frames * CHANNELS;
                mix.clear();
                mix.resize(length, 0.0);
                {
                    let mut gate = lock(&shared.gate);
                    for source in gate.sources.values_mut() {
                        source.queue.mix_into(&mut mix, frames);
                    }
                }
                bytes.clear();
                for sample in &mix {
                    bytes.extend_from_slice(&sample.clamp(-1.0, 1.0).to_ne_bytes());
                }
                data(&bytes);
            }),
            Box::new(move |error: String| stopped(error)),
        )?;
        let weak = Arc::downgrade(&self.shared);
        let scanner = std::thread::Builder::new()
            .name("ScreenFlow apps com som".into())
            .spawn(move || {
                loop {
                    let Some(shared) = weak.upgrade() else { return };
                    {
                        let (flag, signal) = &shared.stop_scan;
                        let guard = lock(flag);
                        let (guard, _) = signal.wait_timeout_while(guard, SCAN_INTERVAL, |stop| !*stop).unwrap_or_else(PoisonError::into_inner);
                        if *guard || shared.stopped.load(Ordering::SeqCst) {
                            return;
                        }
                    }
                    if let Err(error) = Shared::scan(&shared) {
                        log::warn(&format!("Não deu para rever os apps com som: {error}"));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        self.scanner = Some(scanner);
        Ok(())
    }
}

impl<P: MixerPlatform> Shared<P> {
    /// Confere quais apps têm som agora e abre ou fecha as capturas de cada um.
    fn scan(shared: &Arc<Self>) -> Result<(), String> {
        if shared.stopped.load(Ordering::SeqCst) {
            return Ok(());
        }
        let platform = &shared.platform;
        let table = platform.process_table()?;
        let sessions = platform.sound_sessions()?;
        let own = platform.own_process_id();
        let chosen = match &shared.only {
            None => choose_processes(&sessions, &table, own, &shared.muted),
            Some(only) => choose_only(&sessions, &table, own, only),
        };
        let wanted: HashSet<i32> = chosen.into_iter().take(MAX_SOURCES).collect();

        let (removed, added) = {
            let mut gate = lock(&shared.gate);
            let gone: Vec<i32> = gate.sources.iter().filter(|(id, s)| !wanted.contains(id) || !s.alive).map(|(id, _)| *id).collect();
            let removed: Vec<(i32, Source)> = gone.into_iter().filter_map(|id| gate.sources.remove(&id).map(|s| (id, s))).collect();
            gate.failed.retain(|id, at| started_at(&table, *id) == *at);
            let mut added: Vec<i32> = wanted.iter().copied().filter(|id| !gate.sources.contains_key(id) && !gate.failed.contains_key(id)).collect();
            added.sort_unstable();
            (removed, added)
        };
        // Fora da trava: a thread de uma captura pode estar esperando por ela para entregar um bloco.
        for (id, source) in removed {
            let exe = source.exe.clone();
            drop(source);
            log::info(&format!("Som do PC: parou de capturar {exe} ({id})."));
        }
        for id in added {
            if shared.stopped.load(Ordering::SeqCst) {
                return Ok(());
            }
            let exe = table.get(&id).map_or_else(|| "?".to_string(), |entry| entry.exe.clone());
            let started = started_at(&table, id);
            let opened = platform.only_process(id).and_then(|capture| Self::add_source(shared, id, started, &exe, capture));
            match opened {
                Ok(true) => log::info(&format!("Som do PC: capturando {exe} ({id}).")),
                Ok(false) => return Ok(()),
                Err(error) => {
                    lock(&shared.gate).failed.insert(id, started);
                    log::warn(&format!("Som do PC: não deu para capturar {exe} ({id}): {error}"));
                }
            }
        }
        Ok(())
    }

    /// Guarda e liga a captura de um app. `false`: a mistura parou enquanto ela abria.
    fn add_source(shared: &Arc<Self>, id: i32, started: i64, exe: &str, capture: Box<dyn PcmCapture>) -> Result<bool, String> {
        let serial = shared.next_serial.fetch_add(1, Ordering::SeqCst);
        let queue = MixQueue::new(CHANNELS, PREBUFFER_FRAMES, MAX_QUEUE_FRAMES).ok_or("fila da mistura")?;
        let mut gate = lock(&shared.gate);
        if shared.stopped.load(Ordering::SeqCst) {
            drop(gate);
            drop(capture);
            return Ok(false);
        }
        let source = gate.sources.entry(id).insert_entry(Source { serial, started_at: started, exe: exe.to_string(), capture, queue, alive: true });
        let data_shared = Arc::downgrade(shared);
        let stop_shared = Arc::downgrade(shared);
        let exe = exe.to_string();
        // A captura só entrega pela thread dela, que espera esta trava: ligar aqui não perde o primeiro bloco.
        let started_ok = source.into_mut().capture.start(
            Box::new(move |bytes: &[u8]| {
                if let Some(shared) = data_shared.upgrade() {
                    Self::on_source_data(&shared, id, serial, bytes);
                }
            }),
            Box::new(move |error: String| {
                let Some(shared) = stop_shared.upgrade() else { return };
                let mut gate = lock(&shared.gate);
                let Some(source) = gate.sources.get_mut(&id).filter(|s| s.serial == serial) else { return };
                source.alive = false;
                let at = source.started_at;
                // Não tenta de novo a cada segundo (este mesmo processo).
                gate.failed.insert(id, at);
                log::warn(&format!("Som do PC: a captura de {exe} ({id}) parou: {error}"));
            }),
        );
        if let Err(error) = started_ok {
            let source = gate.sources.remove(&id);
            drop(gate);
            drop(source);
            return Err(error);
        }
        Ok(true)
    }

    fn on_source_data(shared: &Self, id: i32, serial: u64, bytes: &[u8]) {
        let whole = bytes.len() - bytes.len() % (CHANNELS * 4);
        let samples: Vec<f32> = bytes[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
        let mut gate = lock(&shared.gate);
        if let Some(source) = gate.sources.get_mut(&id).filter(|s| s.serial == serial) {
            source.queue.push(&samples);
        }
    }
}

impl<P: MixerPlatform> Drop for AppAudioMixer<P> {
    fn drop(&mut self) {
        self.stop();
        // Espera um pouco a revisão dos apps sair; se ela estiver abrindo a captura de um app, segue mesmo assim (ela
        // só guarda uma referência fraca e para sozinha).
        if let Some(scanner) = self.scanner.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !scanner.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if scanner.is_finished() {
                let _ = scanner.join();
            }
        }
        drop(self.clock.take());
        let sources: Vec<Source> = lock(&self.shared.gate).sources.drain().map(|(_, s)| s).collect();
        drop(sources);
    }
}
