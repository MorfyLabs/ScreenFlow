//! Log em arquivo, para várias threads, com um arquivo por dia e no máximo 14 arquivos. Porta de
//! `Diagnostics/Log.cs`: as mesmas linhas (`HH:mm:ss.fff [INFO] [001] mensagem`) no mesmo arquivo
//! `screenflow-AAAA-MM-DD.log`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum LogLevel {
    Debug = 0,
    Info = 1,
    Warning = 2,
    Error = 3,
}

impl LogLevel {
    fn tag(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBU",
            LogLevel::Info => "INFO",
            LogLevel::Warning => "WARN",
            LogLevel::Error => "ERRO",
        }
    }
}

type Listener = Arc<dyn Fn(LogLevel, &str) + Send + Sync>;

struct State {
    directory: Mutex<Option<PathBuf>>,
    listeners: Mutex<Vec<(u64, Listener)>>,
    sender: Mutex<Option<SyncSender<String>>>,
    pending: AtomicU64,
}

static MINIMUM: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);
static NEXT_LISTENER: AtomicU64 = AtomicU64::new(1);
static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| State {
        directory: Mutex::new(None),
        listeners: Mutex::new(Vec::new()),
        sender: Mutex::new(None),
        pending: AtomicU64::new(0),
    })
}

thread_local! {
    static THREAD_ID: u64 = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
}

pub fn minimum_level() -> LogLevel {
    match MINIMUM.load(Ordering::Relaxed) {
        0 => LogLevel::Debug,
        1 => LogLevel::Info,
        2 => LogLevel::Warning,
        _ => LogLevel::Error,
    }
}

pub fn set_minimum_level(level: LogLevel) {
    MINIMUM.store(level as u8, Ordering::Relaxed);
}

/// A pasta dos arquivos de log (antes da primeira linha; sem ela, o log só vai para quem escuta).
pub fn configure(directory: impl Into<PathBuf>) {
    *state().directory.lock().unwrap() = Some(directory.into());
}

/// Recebe cada linha escrita (o console do servidor, a tela do app). Devolve um número para `unsubscribe`.
pub fn subscribe(listener: impl Fn(LogLevel, &str) + Send + Sync + 'static) -> u64 {
    let id = NEXT_LISTENER.fetch_add(1, Ordering::Relaxed);
    state().listeners.lock().unwrap().push((id, Arc::new(listener)));
    id
}

pub fn unsubscribe(id: u64) {
    state().listeners.lock().unwrap().retain(|(i, _)| *i != id);
}

pub fn debug(message: &str) {
    write(LogLevel::Debug, message);
}

pub fn info(message: &str) {
    write(LogLevel::Info, message);
}

pub fn warn(message: &str) {
    write(LogLevel::Warning, message);
}

pub fn error(message: &str) {
    write(LogLevel::Error, message);
}

pub fn write(level: LogLevel, message: &str) {
    if level < minimum_level() {
        return;
    }
    let now = chrono::Local::now();
    let thread = THREAD_ID.with(|id| *id);
    let line = format!("{} [{}] [{thread:03}] {message}", now.format("%H:%M:%S%.3f"), level.tag());
    let s = state();
    if let Some(sender) = writer(s) {
        s.pending.fetch_add(1, Ordering::Relaxed);
        if sender.try_send(line).is_err() {
            s.pending.fetch_sub(1, Ordering::Relaxed);
        }
    }
    let listeners: Vec<Listener> = s.listeners.lock().unwrap().iter().map(|(_, l)| l.clone()).collect();
    for listener in listeners {
        listener(level, message);
    }
}

/// A hora local agora em `HH:mm:ss` (o console do servidor põe na frente de cada linha).
pub fn clock_text() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// Espera o arquivo receber o que está na fila (no máximo 2 segundos).
pub fn flush() {
    let deadline = Instant::now() + Duration::from_secs(2);
    while state().pending.load(Ordering::Relaxed) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn writer(s: &'static State) -> Option<SyncSender<String>> {
    let directory = s.directory.lock().unwrap().clone()?;
    let mut sender = s.sender.lock().unwrap();
    if sender.is_none() {
        let (tx, rx) = mpsc::sync_channel(10_000);
        let started = std::thread::Builder::new().name("ScreenFlow log".into()).spawn(move || writer_loop(directory, rx, s));
        if started.is_err() {
            return None;
        }
        *sender = Some(tx);
    }
    sender.clone()
}

fn writer_loop(directory: PathBuf, queue: Receiver<String>, s: &'static State) {
    if fs::create_dir_all(&directory).is_ok() {
        prune(&directory);
    }
    while let Ok(first) = queue.recv() {
        let mut text = String::new();
        let mut taken = 1;
        text.push_str(&first);
        text.push_str(NEW_LINE);
        while text.len() < 64 * 1024 {
            match queue.try_recv() {
                Ok(next) => {
                    text.push_str(&next);
                    text.push_str(NEW_LINE);
                    taken += 1;
                }
                Err(_) => break,
            }
        }
        let file = directory.join(format!("screenflow-{}.log", chrono::Local::now().format("%Y-%m-%d")));
        if let Ok(mut out) = fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = out.write_all(text.as_bytes());
        }
        s.pending.fetch_sub(taken, Ordering::Relaxed);
    }
}

const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

fn prune(directory: &PathBuf) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("screenflow-") && n.ends_with(".log"))
        .collect();
    names.sort_by(|a, b| b.cmp(a));
    for name in names.into_iter().skip(14) {
        let _ = fs::remove_file(directory.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_lines_to_the_daily_file_and_to_listeners() {
        let dir = std::env::temp_dir().join(format!("sf-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for day in 1..=20 {
            fs::write(dir.join(format!("screenflow-2020-01-{day:02}.log")), "velho").unwrap();
        }
        configure(&dir);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let copy = seen.clone();
        let id = subscribe(move |level, message| copy.lock().unwrap().push((level, message.to_string())));
        set_minimum_level(LogLevel::Info);
        debug("não aparece");
        info("olá");
        warn("cuidado");
        flush();
        unsubscribe(id);
        info("depois");
        flush();
        assert_eq!(*seen.lock().unwrap(), vec![(LogLevel::Info, "olá".to_string()), (LogLevel::Warning, "cuidado".to_string())]);
        let today = dir.join(format!("screenflow-{}.log", chrono::Local::now().format("%Y-%m-%d")));
        let text = fs::read_to_string(today).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].ends_with("] olá") && lines[0].contains(" [INFO] ["), "{}", lines[0]);
        assert!(lines[1].contains(" [WARN] ") && lines[2].ends_with("depois"));
        assert_eq!(lines[0].as_bytes()[2], b':');
        // Como no C#, a limpeza roda ao abrir o log: ficam os 14 mais novos dos velhos, mais o de hoje.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 15);
        let _ = fs::remove_dir_all(dir);
    }
}
