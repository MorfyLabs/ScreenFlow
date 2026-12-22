//! Os apps dos controles de mídia do Windows: o id deles ligado ao executável transmitido, o nome mostrado, a minutagem e
//! qual sessão fica ligada à transmissão. Porta de `Media/MediaApps.cs` e `Media/MediaBindingRules.cs`.

use crate::app_audio::upper_first;
use chrono::{DateTime, TimeDelta, Utc};
use screenflow_room::text;

const NAMES: [(&str, &str); 16] = [
    ("spotify", "Spotify"),
    ("chrome", "Google Chrome"),
    ("msedge", "Microsoft Edge"),
    ("firefox", "Firefox"),
    ("308046b0af4a39cb", "Firefox"),
    ("opera", "Opera"),
    ("brave", "Brave"),
    ("vivaldi", "Vivaldi"),
    ("vlc", "VLC"),
    ("discord", "Discord"),
    ("deezer", "Deezer"),
    ("tidal", "TIDAL"),
    ("applemusic", "Apple Music"),
    ("microsoft.zunemusic", "Reprodutor de Mídia"),
    ("microsoft.zunevideo", "Filmes e TV"),
    ("spotifyab.spotifymusic", "Spotify"),
];

/// Ids que não dizem o executável: o Firefox usa um hash do lugar onde foi instalado.
const EXECUTABLES: [(&str, &str); 4] =
    [("308046b0af4a39cb", "firefox"), ("6f193ccc56814779", "firefox"), ("spotifyab.spotifymusic", "spotify"), ("appleinc.applemusicwin", "applemusic")];

fn lookup(table: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    let upper = crate::fmt::ordinal_upper(key);
    table.iter().find(|(k, _)| crate::fmt::ordinal_upper(k) == upper).map(|(_, v)| *v)
}

/// A parte que identifica o app, em minúsculas: "Spotify.exe" → "spotify"; "C:\Apps\vlc.exe" → "vlc";
/// "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic" → "microsoft.zunemusic".
pub fn key(app_id: Option<&str>) -> String {
    let mut id = text::trim(app_id.unwrap_or("")).to_string();
    if let Some(bang) = id.find('!') {
        id.truncate(bang);
    }
    let id = id.replace('/', "\\");
    let mut id = match id.rfind('\\') {
        Some(slash) => id[slash + 1..].to_string(),
        None => id,
    };
    if let Some(underscore) = id.rfind('_') {
        let publisher = &id[underscore + 1..];
        if underscore > 0 && publisher.len() == 13 && publisher.bytes().all(|b| b.is_ascii_alphanumeric()) {
            id.truncate(underscore);
        }
    }
    let n = id.len();
    if n >= 4 && id.is_char_boundary(n - 4) && id[n - 4..].eq_ignore_ascii_case(".exe") {
        id.truncate(n - 4);
    }
    text::lower_invariant(&id)
}

/// Nome para mostrar: "Spotify", "Google Chrome", ou o id arrumado.
pub fn display_name(app_id: Option<&str>) -> String {
    let key = key(app_id);
    if key.is_empty() {
        return "Mídia".into();
    }
    if let Some(name) = lookup(&NAMES, &key) {
        return name.into();
    }
    let last = match key.rfind('.') {
        Some(dot) => &key[dot + 1..],
        None => key.as_str(),
    };
    let mut chars = last.chars();
    match chars.next() {
        None => key.clone(),
        Some(first) => format!("{}{}", upper_first(first), chars.as_str()),
    }
}

/// O app dos controles de mídia é o executável `exe` ("Chrome" e "chrome.exe", por exemplo)?
pub fn matches(app_id: Option<&str>, exe: Option<&str>) -> bool {
    let mut key = key(app_id);
    let name = self::key(exe);
    if key.is_empty() || name.is_empty() {
        return false;
    }
    if let Some(known) = lookup(&EXECUTABLES, &key) {
        key = known.into();
    }
    key == name || key.starts_with(&format!("{name}."))
}

const TICKS_PER_SECOND: i64 = 10_000_000;

fn ticks(time: TimeDelta) -> i64 {
    time.num_nanoseconds().map_or(if time < TimeDelta::zero() { i64::MIN } else { i64::MAX }, |ns| ns / 100)
}

/// "3:07" ou "1:02:45".
pub fn format_time(time: TimeDelta) -> String {
    let ticks = ticks(time).max(0);
    let seconds = ticks / TICKS_PER_SECOND;
    if ticks >= 3600 * TICKS_PER_SECOND {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60 % 60, seconds % 60)
    }
}

/// Onde a música ou o vídeo está agora: tocando, anda com o relógio a partir do último aviso, sem passar do fim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackTimeline {
    pub position: TimeDelta,
    pub duration: TimeDelta,
    pub updated_at: DateTime<Utc>,
    pub playing: bool,
}

impl PlaybackTimeline {
    pub fn position_at(&self, now: DateTime<Utc>) -> TimeDelta {
        let mut position = self.position;
        if self.playing && now > self.updated_at {
            position += now - self.updated_at;
        }
        if self.duration > TimeDelta::zero() && position > self.duration {
            position = self.duration;
        }
        position.max(TimeDelta::zero())
    }
}

/// Qual sessão de mídia do Windows fica ligada à transmissão (1.4.0). Os comandos de quem assiste só vão para uma sessão
/// ligada. Ligada: a escolhida por quem transmite (`pinned_id`); senão, transmitindo uma janela ou a festa de um app só
/// (`shared_exe`), a desse app; senão, uma das sessões cujo som vai junto (`shareable`): a única; se são várias, a que já
/// estava ligada enquanto toca, senão a que está tocando (a das teclas de mídia, se for uma delas), senão a das teclas de
/// mídia. Sem nenhuma ligada, devolve uma só para mostrar a quem transmite, com o segundo valor falso.
#[allow(clippy::too_many_arguments)]
pub fn bind<'a, T>(
    sessions: &'a [T],
    id_of: impl Fn(&T) -> &str,
    app_id_of: impl Fn(&T) -> &str,
    current_id: Option<&str>,
    shared_exe: Option<&str>,
    pinned_id: Option<&str>,
    shareable: impl Fn(&T) -> bool,
    playing: impl Fn(&T) -> bool,
    keep_id: Option<&str>,
) -> (Option<&'a T>, bool) {
    if sessions.is_empty() {
        return (None, false);
    }
    if let Some(pinned) = pinned_id.and_then(|p| sessions.iter().find(|s| id_of(s) == p)) {
        return (Some(pinned), true);
    }
    if let Some(exe) = shared_exe {
        if let Some(shared) = sessions.iter().find(|s| matches(Some(app_id_of(s)), Some(exe))) {
            return (Some(shared), true);
        }
    } else {
        let candidates: Vec<&T> = sessions.iter().filter(|s| shareable(s)).collect();
        if candidates.len() == 1 {
            return (Some(candidates[0]), true);
        }
        if candidates.len() > 1 {
            return (Some(pick_among(&candidates, &id_of, current_id, keep_id, &playing)), true);
        }
    }
    let shown = current_id
        .and_then(|c| sessions.iter().find(|s| id_of(s) == c))
        .or_else(|| sessions.iter().find(|s| playing(s)))
        .unwrap_or(&sessions[0]);
    (Some(shown), false)
}

fn pick_among<'a, T>(
    candidates: &[&'a T],
    id_of: &impl Fn(&T) -> &str,
    current_id: Option<&str>,
    keep_id: Option<&str>,
    playing: &impl Fn(&T) -> bool,
) -> &'a T {
    let active: Vec<&T> = candidates.iter().copied().filter(|s| playing(s)).collect();
    if let Some(kept) = keep_id.and_then(|k| candidates.iter().copied().find(|s| id_of(s) == k))
        && (playing(kept) || active.is_empty())
    {
        return kept;
    }
    let pool = if active.is_empty() { candidates.to_vec() } else { active };
    current_id.and_then(|c| pool.iter().copied().find(|s| id_of(s) == c)).unwrap_or(pool[0])
}

/// Um app tocando mídia no Windows (Spotify, YouTube no navegador…), como aparece nos controles de mídia.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSession {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub artist: String,
    pub timeline: PlaybackTimeline,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_play_pause: bool,
    pub can_seek: bool,
    /// A capa, como o app mandou (PNG ou JPEG).
    pub cover: Option<std::sync::Arc<Vec<u8>>>,
    /// O trecho em que dá para buscar, em segundos (igual nos dois: não dá).
    pub seek: (f64, f64),
    pub live: bool,
}

/// O que as teclas de mídia fazem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    Previous,
    Next,
}

