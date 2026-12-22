//! O som por app: os apps tirados da transmissão, quais processos capturar e o som escolhido em "O que transmitir". Porta
//! de `Media/AppAudio.cs` (menos a `MixQueue`, que está em [`crate::audio`]) e `Media/StreamPick.cs`.

use screenflow_room::culture;
use screenflow_room::text;
use std::collections::{HashMap, HashSet};

/// O que está sendo capturado. Porta de `CaptureTarget.cs` (`CaptureKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureKind {
    Monitor,
    Window,
    Camera,
}

/// Um app cujo som fica fora da transmissão: o executável (é o que identifica) e o nome mostrado.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MutedApp {
    pub exe: String,
    pub name: String,
}

pub const MUTED_APPS_MAX: usize = 24;

impl MutedApp {
    pub fn new(exe: &str, name: &str) -> Self {
        MutedApp { exe: exe.to_string(), name: name.to_string() }
    }

    /// "C:\Apps\Spotify.EXE" → "spotify.exe".
    pub fn normalize_exe(exe: Option<&str>) -> String {
        let replaced = text::trim(exe.unwrap_or("")).replace('/', "\\");
        let last = replaced.rsplit('\\').next().unwrap_or("");
        text::lower_invariant(text::trim(windows_file_name(last)))
    }

    /// Nome para mostrar quando o app não diz o próprio nome: "spotify.exe" → "Spotify".
    pub fn default_name(exe: &str) -> String {
        let normalized = Self::normalize_exe(Some(exe));
        let name = match normalized.rfind('.') {
            Some(dot) => &normalized[..dot],
            None => normalized.as_str(),
        };
        let mut chars = name.chars();
        match chars.next() {
            None => exe.to_string(),
            Some(first) => format!("{}{}", upper_first(first), chars.as_str()),
        }
    }

    /// Limpa a lista salva: sem vazios, sem repetidos, nomes preenchidos e no máximo [`MUTED_APPS_MAX`].
    pub fn normalize(apps: &[Option<MutedApp>]) -> Vec<MutedApp> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for app in apps.iter().flatten() {
            let exe = Self::normalize_exe(Some(&app.exe));
            let length = text::utf16_len(&exe);
            if length == 0 || length > 260 {
                continue;
            }
            let name = if text::is_null_or_white_space(Some(&app.name)) { Self::default_name(&app.exe) } else { text::trim(&app.name).to_string() };
            if seen.insert(exe.clone()) {
                result.push(MutedApp { exe, name });
                if result.len() == MUTED_APPS_MAX {
                    break;
                }
            }
        }
        result
    }

    /// "Spotify", "Spotify e Discord", "Spotify, Discord e Chrome".
    pub fn join_names(names: &[String]) -> String {
        match names {
            [] => String::new(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} e {last}", rest.join(", ")),
        }
    }
}

/// O `char.ToUpperInvariant` de uma letra (uma letra fora do plano básico, que no C# é meio par, fica como está).
pub(crate) fn upper_first(c: char) -> char {
    crate::fmt::upper_char(c)
}

/// O `Path.GetFileName` do Windows num nome sem barras: "C:spotify.exe" perde o "C:".
fn windows_file_name(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() { &name[2..] } else { name }
}

/// Um processo do Windows: id, pai, executável (em minúsculas) e quando começou (0 = não deu para ler).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    pub id: i32,
    pub parent_id: i32,
    pub exe: String,
    pub started_at: i64,
}

/// Ids abaixo disso são do próprio Windows (0 = sons do sistema, 4 = System).
const FIRST_USER_PROCESS_ID: i32 = 8;

/// "Todo o som do PC menos estes apps e o ScreenFlow": quais processos capturar (cada um com a árvore dele).
pub fn choose_processes(session_processes: &[i32], processes: &HashMap<i32, ProcessEntry>, own_process_id: i32, muted_exes: &HashSet<String>) -> Vec<i32> {
    let mut muted = vec![own_process_id];
    muted.extend(processes.values().filter(|p| muted_exes.contains(&p.exe)).map(|p| p.id));
    let mut blocked: HashSet<i32> = muted.iter().copied().collect();
    for id in &muted {
        blocked.extend(ancestors(*id, processes));
    }
    let candidates: HashSet<i32> =
        session_processes.iter().copied().filter(|id| *id >= FIRST_USER_PROCESS_ID && !blocked.contains(id) && processes.contains_key(id)).collect();
    not_covered(candidates, processes)
}

/// Só o som de alguns apps (a festa de música com "só o Spotify"): cada processo com som desses executáveis, nunca o
/// ScreenFlow nem um ancestral dele.
pub fn choose_only(session_processes: &[i32], processes: &HashMap<i32, ProcessEntry>, own_process_id: i32, only_exes: &HashSet<String>) -> Vec<i32> {
    let own_ancestors: HashSet<i32> = ancestors(own_process_id, processes).into_iter().collect();
    let candidates: HashSet<i32> = session_processes
        .iter()
        .copied()
        .filter(|id| *id >= FIRST_USER_PROCESS_ID && *id != own_process_id && !own_ancestors.contains(id))
        .filter(|id| processes.get(id).is_some_and(|entry| only_exes.contains(&entry.exe)))
        .collect();
    not_covered(candidates, processes)
}

/// Tira quem já é coberto pela árvore de um ancestral que entra (dois que parecem pai um do outro ficam os dois).
fn not_covered(candidates: HashSet<i32>, processes: &HashMap<i32, ProcessEntry>) -> Vec<i32> {
    let mut result: Vec<i32> = candidates
        .iter()
        .copied()
        .filter(|id| !ancestors(*id, processes).iter().any(|a| candidates.contains(a) && !ancestors(*a, processes).contains(id)))
        .collect();
    result.sort_unstable();
    result
}

/// Pai, avô e assim por diante. Um pai que começou depois do filho é outro processo que reaproveitou o id.
pub fn ancestors(id: i32, processes: &HashMap<i32, ProcessEntry>) -> Vec<i32> {
    let mut result = Vec::new();
    let mut seen = HashSet::from([id]);
    let Some(mut current) = processes.get(&id) else { return result };
    for _ in 0..64 {
        if current.parent_id < FIRST_USER_PROCESS_ID || !seen.insert(current.parent_id) {
            break;
        }
        let Some(parent) = processes.get(&current.parent_id) else { break };
        if parent.started_at != 0 && current.started_at != 0 && parent.started_at > current.started_at {
            break;
        }
        result.push(parent.id);
        current = parent;
    }
    result
}

/// (1.7.3) O som escolhido em "O que transmitir": sem som, o som do PC ou só o som de um app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamSound {
    pub on: bool,
    pub only_app: Option<MutedApp>,
}

impl StreamSound {
    pub fn off() -> Self {
        StreamSound { on: false, only_app: None }
    }

    pub fn whole_pc() -> Self {
        StreamSound { on: true, only_app: None }
    }

    pub fn app(app: MutedApp) -> Self {
        StreamSound { on: true, only_app: Some(app) }
    }

    pub fn label(&self) -> String {
        match (&self.only_app, self.on) {
            (_, false) => "Sem som".into(),
            (Some(app), true) => format!("Só o som de {}", app.name),
            (None, true) => "Som do PC (sem a voz da chamada)".into(),
        }
    }
}

fn same_exe(a: &str, b: &str) -> bool {
    crate::fmt::ordinal_upper(a) == crate::fmt::ordinal_upper(b)
}

/// O som que já vem marcado ao escolher uma fonte: numa janela, só o som do app dela (se ele está na lista e o Windows
/// separa som por app); num monitor, o som do PC. Sem som continua sem som.
pub fn default_sound(kind: CaptureKind, window_exe: Option<&str>, apps: &[MutedApp], per_app_supported: bool, sound_wanted: bool) -> StreamSound {
    if !sound_wanted {
        return StreamSound::off();
    }
    if kind == CaptureKind::Window
        && per_app_supported
        && let Some(exe) = window_exe
        && let Some(app) = apps.iter().find(|a| same_exe(&a.exe, &MutedApp::normalize_exe(Some(exe))))
    {
        return StreamSound::app(app.clone());
    }
    StreamSound::whole_pc()
}

/// As opções de som da lista: sem som (fora da festa), o PC e cada app (os que tocam agora primeiro, sem repetir).
pub fn sound_options(running: &[(MutedApp, bool)], per_app_supported: bool, allow_off: bool) -> Vec<StreamSound> {
    let mut list = Vec::new();
    if allow_off {
        list.push(StreamSound::off());
    }
    list.push(StreamSound::whole_pc());
    if !per_app_supported {
        return list;
    }
    let mut sorted: Vec<&(MutedApp, bool)> = running.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| culture::compare_ignore_case(&a.0.name, &b.0.name)));
    let mut seen = HashSet::new();
    for (app, _) in sorted {
        if seen.insert(crate::fmt::ordinal_upper(&app.exe)) {
            list.push(StreamSound::app(app.clone()));
        }
    }
    list
}

/// Uma imagem pequena em RGBA (o ícone de um app, a miniatura de uma janela).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmallImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Um app aberto que pode ficar fora do som, ou ir sozinho.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningApp {
    pub exe: String,
    pub name: String,
    /// Está tocando som agora.
    pub playing: bool,
    pub icon: Option<SmallImage>,
}
