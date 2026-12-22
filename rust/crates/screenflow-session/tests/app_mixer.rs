//! A mistura do som por app sem o Windows: processos e capturas falsos no lugar do loopback de processo. Quem entra e
//! quem fica fora, o ritmo pela captura "tudo menos o ScreenFlow", os 20 ms guardados antes de um app tocar, a soma
//! limitada a ±1, a lista revista a cada segundo e os apps que falharam (não tenta de novo, a não ser que o número do
//! processo seja de outro app).

use screenflow_media::app_audio::ProcessEntry;
use screenflow_session::app_mixer::{AppAudioMixer, CAPTURE_FORMAT, MixerPlatform};
use screenflow_session::system_audio::{PcmCapture, PcmFormat, PcmSink, StoppedSink};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const OWN: i32 = 100;

type Live = Arc<Mutex<HashMap<String, (Arc<Mutex<PcmSink>>, Arc<Mutex<StoppedSink>>)>>>;

struct FakeCapture {
    label: String,
    live: Live,
}

impl PcmCapture for FakeCapture {
    fn format(&self) -> PcmFormat {
        CAPTURE_FORMAT
    }

    fn start(&mut self, data: PcmSink, stopped: StoppedSink) -> Result<(), String> {
        self.live.lock().unwrap().insert(self.label.clone(), (Arc::new(Mutex::new(data)), Arc::new(Mutex::new(stopped))));
        Ok(())
    }
}

impl Drop for FakeCapture {
    fn drop(&mut self) {
        self.live.lock().unwrap().remove(&self.label);
    }
}

#[derive(Default)]
struct FakeSystem {
    table: Mutex<HashMap<i32, ProcessEntry>>,
    sessions: Mutex<Vec<i32>>,
    refuse: Mutex<Vec<i32>>,
    opened: Mutex<Vec<i32>>,
    live: Live,
}

impl MixerPlatform for FakeSystem {
    fn own_process_id(&self) -> i32 {
        OWN
    }

    fn process_table(&self) -> Result<HashMap<i32, ProcessEntry>, String> {
        Ok(self.table.lock().unwrap().clone())
    }

    fn sound_sessions(&self) -> Result<Vec<i32>, String> {
        Ok(self.sessions.lock().unwrap().clone())
    }

    fn excluding_self(&self) -> Result<Box<dyn PcmCapture>, String> {
        Ok(Box::new(FakeCapture { label: "clock".into(), live: self.live.clone() }))
    }

    fn only_process(&self, process_id: i32) -> Result<Box<dyn PcmCapture>, String> {
        self.opened.lock().unwrap().push(process_id);
        if self.refuse.lock().unwrap().contains(&process_id) {
            return Err("o Windows recusou".into());
        }
        Ok(Box::new(FakeCapture { label: process_id.to_string(), live: self.live.clone() }))
    }
}

impl FakeSystem {
    fn process(&self, id: i32, exe: &str, started_at: i64) {
        self.table.lock().unwrap().insert(id, ProcessEntry { id, parent_id: 1, exe: exe.into(), started_at });
    }

    fn feed(&self, label: &str, frames: usize, value: f32) {
        let bytes: Vec<u8> = std::iter::repeat_n(value, frames * 2).flat_map(|s| s.to_ne_bytes()).collect();
        let sink = self.live.lock().unwrap().get(label).map(|(data, _)| data.clone());
        (sink.expect(label).lock().unwrap())(&bytes);
    }

    fn fail(&self, label: &str, error: &str) {
        let stopped = self.live.lock().unwrap().get(label).map(|(_, stopped)| stopped.clone());
        (stopped.expect(label).lock().unwrap())(error.into());
    }

    fn capturing(&self, label: &str) -> bool {
        self.live.lock().unwrap().contains_key(label)
    }
}

type Mixed = (Arc<Mutex<Vec<f32>>>, Arc<Mutex<Vec<String>>>, PcmSink, StoppedSink);

fn mixed() -> Mixed {
    let (out, errors) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let (o, e) = (out.clone(), errors.clone());
    let data: PcmSink = Box::new(move |bytes: &[u8]| {
        o.lock().unwrap().extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
    });
    let stopped: StoppedSink = Box::new(move |error| e.lock().unwrap().push(error));
    (out, errors, data, stopped)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn apps_are_mixed_at_the_pace_of_the_pc_sound() {
    let system = Arc::new(FakeSystem::default());
    system.process(OWN, "screenflow.exe", 1);
    system.process(200, "spotify.exe", 1);
    system.process(300, "game.exe", 1);
    system.process(400, "discord.exe", 1);
    *system.sessions.lock().unwrap() = vec![OWN, 200, 300, 400];
    let mut mixer = AppAudioMixer::open(system.clone(), &["Discord.exe".into()]).unwrap();
    assert_eq!(mixer.format(), PcmFormat { sample_rate: 48_000, channels: 2, bits: 32, float: true });
    let (out, errors, data, stopped) = mixed();
    mixer.start(data, stopped).unwrap();
    // O Discord (tirado) e o próprio ScreenFlow ficam fora.
    assert_eq!(*system.opened.lock().unwrap(), [200, 300]);
    assert_eq!(mixer.captured_apps(), ["game.exe", "spotify.exe"]);

    // Um app só toca depois de 20 ms guardados; o relógio manda o ritmo, com silêncio no lugar do que falta.
    system.feed("200", 480, 0.25);
    system.feed("clock", 480, 0.9);
    assert_eq!(*out.lock().unwrap(), vec![0.0; 960], "o relógio não entra na mistura");
    out.lock().unwrap().clear();
    system.feed("200", 480, 0.25);
    system.feed("300", 960, 0.5);
    system.feed("clock", 480, 0.0);
    assert!(out.lock().unwrap().iter().all(|s| *s == 0.75), "os dois apps somados");
    out.lock().unwrap().clear();
    // Sobraram 10 ms de cada. Mais 10 ms do Spotify (0,8) e 5 ms do jogo: um pacote de 20 ms do relógio leva a sobra
    // (0,75), depois a soma que passa de 1 (fica em 1) e por fim só o Spotify, com o jogo já sem nada guardado.
    system.feed("200", 480, 0.8);
    system.feed("300", 240, 0.5);
    system.feed("clock", 960, 0.0);
    let got = out.lock().unwrap().clone();
    assert_eq!(got.len(), 1920);
    assert!(got[..960].iter().all(|s| *s == 0.75), "{:?}", &got[..4]);
    assert!(got[960..1440].iter().all(|s| *s == 1.0), "{:?}", &got[960..964]);
    assert!(got[1440..].iter().all(|s| (*s - 0.8).abs() < 1e-6), "{:?}", &got[1440..1444]);

    // Um app que parou de tocar sai na próxima revisão; um que começou entra.
    system.process(500, "chrome.exe", 1);
    *system.sessions.lock().unwrap() = vec![300, 500];
    wait_until("a revisão", || mixer.captured_apps() == ["chrome.exe", "game.exe"]);
    assert!(!system.capturing("200"));
    assert!(errors.lock().unwrap().is_empty());

    // O relógio parou com erro: a mistura avisa quem a usa.
    system.fail("clock", "o dispositivo sumiu");
    assert_eq!(*errors.lock().unwrap(), ["o dispositivo sumiu"]);

    // Fechar a mistura solta todas as capturas.
    drop(mixer);
    assert!(system.live.lock().unwrap().is_empty());
}

#[test]
fn a_failed_app_is_not_retried_until_its_number_is_another_app() {
    let system = Arc::new(FakeSystem::default());
    system.process(200, "spotify.exe", 7);
    system.process(300, "game.exe", 7);
    *system.sessions.lock().unwrap() = vec![200, 300];
    *system.refuse.lock().unwrap() = vec![200];
    let mut mixer = AppAudioMixer::open(system.clone(), &[]).unwrap();
    let (_out, _errors, data, stopped) = mixed();
    mixer.start(data, stopped).unwrap();
    assert_eq!(mixer.captured_apps(), ["game.exe"]);

    // A captura de um app parou com erro: sai, e o mesmo processo não é tentado de novo.
    system.fail("300", "o app fechou o som");
    std::thread::sleep(Duration::from_millis(2300));
    assert!(mixer.captured_apps().is_empty());
    assert_eq!(*system.opened.lock().unwrap(), [200, 300], "nenhuma nova tentativa");

    // O Windows deu o número 200 a outro app (outra hora de início): esse é tentado.
    system.refuse.lock().unwrap().clear();
    system.process(200, "music.exe", 9);
    wait_until("o app novo", || mixer.captured_apps() == ["music.exe"]);
    assert_eq!(*system.opened.lock().unwrap(), [200, 300, 200]);
}

#[test]
fn only_the_chosen_app_goes_to_the_music_party() {
    let system = Arc::new(FakeSystem::default());
    system.process(200, "spotify.exe", 1);
    system.process(300, "game.exe", 1);
    *system.sessions.lock().unwrap() = vec![200, 300];
    let mut mixer = AppAudioMixer::open_only(system.clone(), &["Spotify.exe".into()]).unwrap();
    let (out, _errors, data, stopped) = mixed();
    mixer.start(data, stopped).unwrap();
    assert_eq!(mixer.captured_apps(), ["spotify.exe"]);
    system.feed("200", 960, 0.5);
    system.feed("clock", 480, 0.3);
    assert!(out.lock().unwrap().iter().all(|s| *s == 0.5));
}
