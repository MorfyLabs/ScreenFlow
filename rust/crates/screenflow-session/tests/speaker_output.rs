//! A saída de som sem o Windows: um sistema falso que conta o que abre. O som das transmissões reabre quando a saída padrão
//! muda ou a pessoa escolhe outra (com nova tentativa e o aviso de que voltou), a voz reabre uma vez, os sons do app não
//! acompanham nada, e fechar solta tudo.

use screenflow_session::speaker_output::{AudioRole, OutputRole, Reopen, RenderPlatform, output_opener};
use screenflow_session::stream_audio::PlaybackSource;
use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Watch = Box<dyn Fn() + Send + Sync>;

/// Uma saída aberta: conta as vivas.
struct Open(Arc<AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct FakeSpeakers {
    opened: Mutex<Vec<(Option<String>, OutputRole)>>,
    failures: AtomicUsize,
    live: Arc<AtomicUsize>,
    watchers: Arc<AtomicUsize>,
    changed: Mutex<Option<Watch>>,
    heard: Mutex<Vec<f32>>,
}

struct WatchGuard(Arc<AtomicUsize>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RenderPlatform for FakeSpeakers {
    fn open(&self, source: PlaybackSource, speaker_id: Option<&str>, role: &OutputRole) -> Result<Box<dyn Any + Send>, String> {
        self.opened.lock().unwrap().push((speaker_id.map(str::to_string), *role));
        if self.failures.load(Ordering::SeqCst) > 0 {
            self.failures.fetch_sub(1, Ordering::SeqCst);
            return Err("o fone ainda está conectando".into());
        }
        // A saída lê da fonte (como a placa de som faria).
        let mut block = vec![0f32; 4];
        source.read(&mut block);
        self.heard.lock().unwrap().extend(block);
        self.live.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Open(self.live.clone())))
    }

    fn watch_default_output(&self, changed: Watch) -> Box<dyn Any + Send> {
        *self.changed.lock().unwrap() = Some(changed);
        self.watchers.fetch_add(1, Ordering::SeqCst);
        Box::new(WatchGuard(self.watchers.clone()))
    }
}

impl FakeSpeakers {
    fn opens(&self) -> usize {
        self.opened.lock().unwrap().len()
    }

    fn output_changed(&self) {
        (self.changed.lock().unwrap().as_ref().expect("acompanhando a saída padrão"))();
    }
}

fn source() -> PlaybackSource {
    PlaybackSource::new(Arc::new(|out: &mut [f32]| {
        out.fill(0.5);
        out.len()
    }))
}

fn notices() -> (Arc<Mutex<Vec<String>>>, screenflow_session::media::NoticeSink) {
    let list = Arc::new(Mutex::new(Vec::new()));
    let keep = list.clone();
    (list, Box::new(move |text| keep.lock().unwrap().push(text)))
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_stream_sound_follows_the_default_output_and_the_chosen_one() {
    let speakers = Arc::new(FakeSpeakers::default());
    let (said, notice) = notices();
    let open = output_opener(speakers.clone(), OutputRole::STREAMS);
    let mut output = open(source(), Some("fone"), notice).unwrap();
    assert_eq!(*speakers.opened.lock().unwrap(), [(Some("fone".to_string()), OutputRole::STREAMS)]);
    assert_eq!(OutputRole::STREAMS.latency_ms, 20);
    assert_eq!(*speakers.heard.lock().unwrap(), [0.5; 4], "a saída lê da fonte");
    assert_eq!(speakers.live.load(Ordering::SeqCst), 1);

    // A saída padrão mudou: depois de 400 ms, fecha e abre de novo.
    let before = Instant::now();
    speakers.output_changed();
    wait_until("reabrir", || speakers.opens() == 2);
    assert!(before.elapsed() >= Duration::from_millis(380));
    assert_eq!(speakers.live.load(Ordering::SeqCst), 1, "a antiga fechou");

    // Escolher a mesma saída não reabre; outra reabre nela.
    output.set_speaker(Some("fone"));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(speakers.opens(), 2);
    output.set_speaker(Some("caixa"));
    wait_until("abrir a escolhida", || speakers.opens() == 3);
    assert_eq!(speakers.opened.lock().unwrap()[2].0.as_deref(), Some("caixa"));

    // Abrir falha uma vez: tenta de novo em 1 s e avisa que o som voltou.
    speakers.failures.store(1, Ordering::SeqCst);
    speakers.output_changed();
    wait_until("a nova tentativa", || speakers.opens() == 5);
    wait_until("o aviso", || !said.lock().unwrap().is_empty());
    assert_eq!(*said.lock().unwrap(), ["O som voltou."]);
    assert_eq!(speakers.live.load(Ordering::SeqCst), 1);

    // Fechar solta a saída e para de acompanhar a padrão.
    drop(output);
    assert_eq!(speakers.live.load(Ordering::SeqCst), 0);
    assert_eq!(speakers.watchers.load(Ordering::SeqCst), 0);
}

#[test]
fn the_voice_reopens_once_and_app_sounds_follow_nothing() {
    let speakers = Arc::new(FakeSpeakers::default());
    let (said, notice) = notices();
    let open = output_opener(speakers.clone(), OutputRole::VOICE);
    let output = open(source(), None, notice).unwrap();
    assert_eq!(OutputRole::VOICE.latency_ms, 40);
    // Falhou ao reabrir: fica sem saída até a próxima troca, sem aviso para ninguém.
    speakers.failures.store(1, Ordering::SeqCst);
    speakers.output_changed();
    wait_until("reabrir", || speakers.opens() == 2);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(speakers.opens(), 2, "a voz não tenta de novo");
    assert_eq!(speakers.live.load(Ordering::SeqCst), 0);
    assert!(said.lock().unwrap().is_empty());
    speakers.output_changed();
    wait_until("a próxima troca", || speakers.live.load(Ordering::SeqCst) == 1);
    drop(output);

    let speakers = Arc::new(FakeSpeakers::default());
    let role = OutputRole::app_sounds("os avisos", AudioRole::Notifications);
    assert_eq!((role.latency_ms, role.reopen), (60, Reopen::Never));
    let (_said, notice) = notices();
    let _output = output_opener(speakers.clone(), role)(source(), None, notice).unwrap();
    assert_eq!(speakers.watchers.load(Ordering::SeqCst), 0);
}

#[test]
fn an_output_that_does_not_open_is_an_error_for_the_caller() {
    let speakers = Arc::new(FakeSpeakers::default());
    speakers.failures.store(1, Ordering::SeqCst);
    let (_said, notice) = notices();
    let result = output_opener(speakers.clone(), OutputRole::STREAMS)(source(), None, notice);
    assert_eq!(result.err().as_deref(), Some("o fone ainda está conectando"));
    assert_eq!(speakers.watchers.load(Ordering::SeqCst), 0);
}

#[test]
fn each_role_has_the_session_and_name_of_the_csharp_version() {
    assert_eq!(uuid_text(AudioRole::Voice.session()), "5c1f6a52-6d3a-4b6e-9d1c-2f7a0e5b1a01");
    assert_eq!(uuid_text(AudioRole::Notifications.session()), "5c1f6a52-6d3a-4b6e-9d1c-2f7a0e5b1a02");
    assert_eq!(uuid_text(AudioRole::Streams.session()), "5c1f6a52-6d3a-4b6e-9d1c-2f7a0e5b1a03");
    assert_eq!(AudioRole::Streams.name(), "ScreenFlow · Transmissões");
    assert_eq!(AudioRole::Voice.name(), "ScreenFlow · Voz da chamada");
    assert_eq!(AudioRole::Notifications.name(), "ScreenFlow · Sons do aplicativo");
}

fn uuid_text(value: u128) -> String {
    let hex = format!("{value:032x}");
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

#[test]
fn closing_during_a_retry_opens_nothing_more() {
    let speakers = Arc::new(FakeSpeakers::default());
    let (_said, notice) = notices();
    let output = output_opener(speakers.clone(), OutputRole::STREAMS)(source(), None, notice).unwrap();
    speakers.failures.store(1, Ordering::SeqCst);
    speakers.output_changed();
    wait_until("a tentativa que falha", || speakers.opens() == 2);
    // A thread das tentativas está esperando 1 s para tentar de novo: fechar agora a cancela.
    drop(output);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(speakers.opens(), 2);
    assert_eq!(speakers.live.load(Ordering::SeqCst), 0);
}
