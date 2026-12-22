//! As três linhas do mixer do ScreenFlow nas sessões de som do app: o volume de uma é o mesmo número que aparece no
//! misturador do Windows, nos dois sentidos. O Windows guarda o volume de cada sessão; quem manda ao abrir uma saída é o
//! que está no ScreenFlow.

use crate::com::{self, Shared};
use screenflow_session::speaker_output::AudioRole;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use windows::Win32::Media::Audio::ISimpleAudioVolume;

type Volume = Shared<ISimpleAudioVolume>;

#[derive(Default)]
struct Mixer {
    /// O que cada função deve ter: a porcentagem e o mudo.
    wanted: [Option<(i32, bool)>; 3],
    /// As saídas abertas agora.
    live: Vec<(AudioRole, Weak<Volume>)>,
}

static MIXER: Mutex<Option<Mixer>> = Mutex::new(None);

fn mixer() -> MutexGuard<'static, Option<Mixer>> {
    MIXER.lock().unwrap_or_else(PoisonError::into_inner)
}

fn index(role: AudioRole) -> usize {
    match role {
        AudioRole::Voice => 0,
        AudioRole::Streams => 1,
        AudioRole::Notifications => 2,
    }
}

fn apply(volume: &Volume, (percent, muted): (i32, bool)) {
    // SAFETY: interface válida; sem contexto de evento.
    unsafe {
        let _ = volume.0.SetMasterVolume(percent.clamp(0, 100) as f32 / 100.0, std::ptr::null());
        let _ = volume.0.SetMute(muted, std::ptr::null());
    }
}

fn read(volume: &Volume) -> Option<(i32, bool)> {
    // SAFETY: interface válida.
    unsafe { Some(((volume.0.GetMasterVolume().ok()? * 100.0).round() as i32, volume.0.GetMute().ok()?.as_bool())) }
}

/// Uma saída abriu: recebe o volume da linha dela e passa a segui-lo.
pub(crate) fn opened(role: AudioRole, volume: &Arc<Volume>) {
    let mut guard = mixer();
    let mixer = guard.get_or_insert_default();
    if let Some(wanted) = mixer.wanted[index(role)] {
        apply(volume, wanted);
    }
    mixer.live.retain(|(_, volume)| volume.strong_count() > 0);
    mixer.live.push((role, Arc::downgrade(volume)));
}

fn live(mixer: &Mixer, role: AudioRole) -> impl Iterator<Item = Arc<Volume>> {
    mixer.live.iter().filter(move |(of, _)| *of == role).filter_map(|(_, volume)| volume.upgrade())
}

/// O ScreenFlow escolheu o volume de uma linha.
pub fn set(role: AudioRole, percent: i32, muted: bool) {
    com::ensure();
    let mut guard = mixer();
    let mixer = guard.get_or_insert_default();
    mixer.wanted[index(role)] = Some((percent, muted));
    for volume in live(mixer, role) {
        apply(&volume, (percent, muted));
    }
}

/// O volume de uma linha que a pessoa mudou no misturador do Windows desde a última olhada (nada: igual).
pub fn changed(role: AudioRole) -> Option<(i32, bool)> {
    com::ensure();
    let mut guard = mixer();
    let mixer = guard.get_or_insert_default();
    let wanted = mixer.wanted[index(role)]?;
    let now = live(mixer, role).filter_map(|volume| read(&volume)).find(|now| *now != wanted)?;
    mixer.wanted[index(role)] = Some(now);
    for volume in live(mixer, role) {
        apply(&volume, now);
    }
    Some(now)
}
