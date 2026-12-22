//! Regras dos controles de quem assiste: o que o host aceita de cada pedido e o tamanho do que vai na rede.
//! Porta de `RemoteControl.cs`.

use crate::control::{AudioApps, AudioAppsRequest, MediaCommand, MediaState, QualityRequest, RemoteState};
use crate::seek;

pub const MAX_COVER_BYTES: usize = 64 * 1024;
pub const MAX_APPS: usize = 24;
pub const MAX_TEXT: usize = 160;

/// Igual ao `StringComparer.OrdinalIgnoreCase` do .NET (maiúsculas simples, letra por letra).
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b) || a.chars().flat_map(char::to_uppercase).eq(b.chars().flat_map(char::to_uppercase))
}

/// A qualidade pedida está entre as oferecidas e quem transmite deixa trocar.
pub fn accepts_quality(state: &RemoteState, request: &QualityRequest) -> bool {
    if !state.can_change_quality || request.fps <= 0 || request.resolution.is_empty() {
        return false;
    }
    if !state.camera_qualities.is_empty() {
        return state.camera_qualities.iter().any(|q| eq_ignore_case(&q.resolution, &request.resolution) && q.fps == request.fps);
    }
    state.resolutions.iter().any(|r| eq_ignore_case(r, &request.resolution)) && state.frame_rates.contains(&request.fps)
}

/// O comando é um dos conhecidos e o app que está tocando deixa.
pub fn accepts_command(state: &RemoteState, media: &MediaState, command: &MediaCommand) -> bool {
    if !state.can_control_media || !media.available() || !seek::same_session(media, command) {
        return false;
    }
    match command.command.as_str() {
        MediaCommand::PLAY_PAUSE => media.can_play_pause,
        MediaCommand::PREVIOUS => media.can_previous,
        MediaCommand::NEXT => media.can_next,
        MediaCommand::SEEK => command.position_seconds >= 0.0 && seek::range(media).contains(command.position_seconds),
        MediaCommand::SET_VOLUME => {
            media.volume.is_some() && command.position_seconds.is_finite() && (0.0..=1.0).contains(&command.position_seconds)
        }
        MediaCommand::SKIP_BY => {
            !seek::range(media).is_empty()
                && command.delta_seconds.is_finite()
                && command.delta_seconds != 0.0
                && command.delta_seconds.abs() <= seek::MAX_SKIP_SECONDS
        }
        _ => false,
    }
}

/// O pedido de apps tem um tamanho que faz sentido e quem transmite deixa escolher.
pub fn accepts_apps(state: &RemoteState, request: &AudioAppsRequest) -> bool {
    state.can_choose_apps
        && request.excluded.len() <= MAX_APPS
        && request.excluded.iter().all(|exe| !exe.trim().is_empty() && exe.encode_utf16().count() <= 260)
}

/// Os apps que ficam fora depois do pedido. Só os apps da lista que o host mandou mudam.
pub fn exclusion<'a>(published: &AudioApps, currently_excluded: impl IntoIterator<Item = &'a str>, request: &AudioAppsRequest) -> Vec<String> {
    let listed = |exe: &str| published.apps.iter().any(|a| eq_ignore_case(&a.exe, exe));
    let wanted = |exe: &str| request.excluded.iter().any(|w| eq_ignore_case(w, exe));
    let mut result: Vec<String> = Vec::new();
    let mut push = |exe: &str| {
        if !result.iter().any(|r| eq_ignore_case(r, exe)) {
            result.push(exe.to_string());
        }
    };
    for exe in currently_excluded {
        if !listed(exe) {
            push(exe);
        }
    }
    for app in &published.apps {
        if wanted(&app.exe) {
            push(&app.exe);
        }
    }
    result
}

/// A mesma música, no mesmo estado (sem olhar a posição).
pub fn same_track(a: &MediaState, b: &MediaState) -> bool {
    a.app_name == b.app_name
        && a.title == b.title
        && a.artist == b.artist
        && a.playing == b.playing
        && a.can_previous == b.can_previous
        && a.can_next == b.can_next
        && a.can_play_pause == b.can_play_pause
        && a.can_seek == b.can_seek
        && (a.duration_seconds - b.duration_seconds).abs() < 1.0
        && a.cover == b.cover
        && a.session_key == b.session_key
        && a.live == b.live
        && a.no_seek == b.no_seek
        && a.volume.is_some() == b.volume.is_some()
        && (a.volume.unwrap_or(0.0) - b.volume.unwrap_or(0.0)).abs() < 0.02
        && (a.seek_start_seconds - b.seek_start_seconds).abs() < 2.0
        && (a.seek_end_seconds - b.seek_end_seconds).abs() < 2.0
}

/// Precisa mandar de novo: mudou a música ou o estado, a posição andou diferente do relógio, ou faz tempo.
pub fn should_publish(last: Option<&MediaState>, last_sent_ago_seconds: f64, next: &MediaState) -> bool {
    let Some(last) = last else { return true };
    if !same_track(last, next) {
        return true;
    }
    if !next.available() {
        return false;
    }
    let expected = last.position_seconds + if last.playing { last_sent_ago_seconds } else { 0.0 };
    (expected - next.position_seconds).abs() > 2.0 || last_sent_ago_seconds >= 15.0
}

/// Corta em `MAX_TEXT` unidades UTF-16, como o C#. (O C# pode partir um par substituto ao meio; aqui o corte para antes.)
fn cut(text: &str) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > MAX_TEXT {
            break;
        }
        end = i + c.len_utf8();
    }
    text[..end].to_string()
}

fn non_negative(value: f64) -> f64 {
    if value.is_finite() { value.max(0.0) } else { 0.0 }
}

/// Corta os textos e tira uma capa grande demais, para a mensagem ficar pequena.
pub fn trim(media: &MediaState) -> MediaState {
    MediaState {
        app_name: cut(&media.app_name),
        title: cut(&media.title),
        artist: cut(&media.artist),
        position_seconds: non_negative(media.position_seconds),
        duration_seconds: non_negative(media.duration_seconds),
        cover: media.cover.clone().filter(|c| !c.is_empty() && c.len() <= MAX_COVER_BYTES * 4 / 3 + 4),
        session_key: media.session_key.clone().filter(|k| (1..=64).contains(&k.encode_utf16().count())),
        seek_start_seconds: non_negative(media.seek_start_seconds),
        seek_end_seconds: non_negative(media.seek_end_seconds),
        no_seek: media.no_seek.clone().filter(|r| (1..=32).contains(&r.encode_utf16().count())),
        volume: media.volume.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0)),
        ..media.clone()
    }
}

/// A posição da música agora, a partir da que chegou e de quanto tempo passou.
pub fn position_at(media: &MediaState, seconds_since_received: f64) -> f64 {
    let position = media.position_seconds + if media.playing { seconds_since_received.max(0.0) } else { 0.0 };
    if media.duration_seconds > 0.0 { position.min(media.duration_seconds) } else { position }
}

/// Limita os pedidos de cada pessoa (balde de fichas): até `burst` seguidos, depois `per_second` por segundo.
#[derive(Clone, Debug)]
pub struct RequestLimiter {
    burst: i32,
    per_second: f64,
    tokens: f64,
    last_ms: Option<i64>,
}

impl Default for RequestLimiter {
    fn default() -> Self {
        Self::new(8, 2.0)
    }
}

impl RequestLimiter {
    pub fn new(burst: i32, per_second: f64) -> Self {
        Self { burst, per_second, tokens: burst as f64, last_ms: None }
    }

    pub fn try_take(&mut self, now_ms: i64) -> bool {
        match self.last_ms {
            Some(last) if now_ms > last => {
                self.tokens = (self.burst as f64).min(self.tokens + (now_ms - last) as f64 / 1000.0 * self.per_second);
                self.last_ms = Some(now_ms);
            }
            Some(_) => {}
            None => self.last_ms = Some(now_ms),
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}
