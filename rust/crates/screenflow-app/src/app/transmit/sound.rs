//! O som da transmissão e a música que está tocando no PC: o que vai para quem assiste, o que cada pessoa pode mexer pelo
//! player e os pedidos que chegam de lá.

use super::super::App;
use super::{Live, camera_qualities};
use crate::pages::transmit::{AppRow, AppsPopup, AudioCard, Choice, MediaCard};
use crate::pictures;
use crate::studio::MediaRemote;
use crate::ui::toast::ToastKind;
use base64::Engine;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use screenflow_media::app_audio::{self, MutedApp, RunningApp};
use screenflow_media::media_apps::{self, MediaKey, MediaSession};
use screenflow_media::quality::{FRAME_RATES, Resolution};
use screenflow_media::stream_mode::StreamMode;
use screenflow_protocol::control::{
    AudioApps, AudioAppsRequest, ControlMessage, MediaCommand, MediaCommandResult, MediaState, QualityRequest, RemoteAudioApp, RemoteQuality, RemoteState,
};
use screenflow_protocol::remote;
use screenflow_protocol::seek::{self, SeekPhase, SeekRange, SeekTracker};
use screenflow_session::host::RemoteRequest;
use screenflow_session::tick_ms;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

const POLL: Duration = Duration::from_millis(500);
const APPS_EVERY: Duration = Duration::from_secs(6);

/// A capa: o arquivo de onde veio, o JPEG pequeno que vai para quem assiste e a textura daqui.
struct Cover {
    source: Arc<Vec<u8>>,
    small: Option<String>,
    texture: Option<TextureHandle>,
}

/// Quem pediu para mudar o ponto da música.
enum SeekFrom {
    Host(i64),
    Viewer { id: Uuid, command: MediaCommand, done: String },
}

#[derive(Default)]
pub(super) struct LiveMedia {
    remote: Option<Arc<dyn MediaRemote>>,
    sessions: Vec<MediaSession>,
    /// A sessão mostrada, e se é ela que a transmissão controla.
    shown: Option<MediaSession>,
    bound: bool,
    /// A escolhida por você na lista.
    pinned: Option<String>,
    /// Muda a cada música de outro app: um pedido feito para a de antes não mexe nesta.
    key: String,
    tracker: SeekTracker,
    seeking: bool,
    queue: VecDeque<(String, f64, SeekFrom)>,
    published: Option<MediaState>,
    published_at: Option<Instant>,
    cover: Option<Cover>,
    next_poll: Option<Instant>,
    next_apps: Option<Instant>,
}

fn seconds(time: chrono::TimeDelta) -> f64 {
    time.num_milliseconds() as f64 / 1000.0
}

fn clock(value: f64) -> String {
    media_apps::format_time(chrono::TimeDelta::milliseconds((value * 1000.0) as i64))
}

/// A capa em JPEG de até 160 px de largura, em base64 (nada se não abre ou passa do limite).
fn small_cover(data: &[u8]) -> Option<String> {
    let jpeg = pictures::cover(data)?;
    (jpeg.len() <= remote::MAX_COVER_BYTES).then(|| base64::engine::general_purpose::STANDARD.encode(jpeg))
}

impl App {
    /// O app que vai sozinho no som deste modo.
    pub(super) fn only_app(&self, mode: StreamMode) -> Option<&MutedApp> {
        let settings = &self.store.current;
        if mode == StreamMode::AudioOnly { settings.party_app.as_ref() } else { settings.stream_audio_app.as_ref() }
    }

    fn live_only_exe(&self) -> Option<String> {
        self.transmit.live.as_ref().and_then(|live| self.only_app(live.mode)).map(|app| app.exe.clone())
    }

    // ───────────────────────── A festa ─────────────────────────

    pub(super) fn load_party_apps(&mut self) {
        let Some(studio) = self.transmit.studio.clone() else { return };
        self.party_options(Vec::new());
        self.jobs.run("listar os apps com som", move || if studio.separates_apps() { studio.apps(false) } else { Vec::new() }, |app, _, running| app.party_options(running));
    }

    fn party_options(&mut self, running: Vec<RunningApp>) {
        let per_app = self.transmit.studio.as_ref().is_some_and(|s| s.separates_apps());
        let mut apps: Vec<(MutedApp, bool)> = running.iter().map(|a| (MutedApp::new(&a.exe, &a.name), a.playing)).collect();
        if let Some(saved) = &self.store.current.party_app
            && !apps.iter().any(|(app, _)| app.exe == saved.exe)
        {
            apps.push((saved.clone(), false));
        }
        let state = |exe: &str| running.iter().find(|a| a.exe == exe).map(|a| a.playing);
        self.transmit.party = app_audio::sound_options(&apps, per_app, false)
            .into_iter()
            .map(|sound| {
                let running = sound.only_app.as_ref().map_or(Some(false), |app| state(&app.exe));
                (sound, running)
            })
            .collect();
    }

    pub(super) fn choose_party_app(&mut self, index: usize) {
        let Some((sound, _)) = self.transmit.party.get(index).cloned() else { return };
        self.store.current.party_app = sound.only_app;
        self.save("o app da festa");
        if self.transmit.live.as_ref().is_some_and(|live| live.mode == StreamMode::AudioOnly) {
            self.audio_options_changed();
            let text = match &self.store.current.party_app {
                Some(app) => format!("A festa agora toca só o som de {}.", app.name),
                None => "A festa agora toca todo o som do PC.".into(),
            };
            self.toasts.push(ToastKind::Success, text);
        }
    }

    // ───────────────────────── O som que vai ─────────────────────────

    /// As opções do som mudaram (aqui ou nas Configurações): vale na hora para a transmissão no ar.
    pub(in crate::app) fn audio_options_changed(&mut self) {
        let Some(live) = &self.transmit.live else { return };
        if let Some(studio) = &self.transmit.studio {
            studio.set_sound(self.sound_options(live.mode));
        }
        self.publish_remote_state();
        self.republish_audio_apps();
        self.media_again();
    }

    pub(super) fn fill_audio(&mut self, ctx: &Context) {
        let settings = &self.store.current;
        let mode = self.transmit.view.mode;
        let party = mode == StreamMode::AudioOnly;
        let only = self.only_app(mode).map(|app| app.name.clone());
        let live = self.transmit.live.as_ref();
        let on = live.map_or(settings.audio_enabled || party, |live| live.session.audio_enabled());
        let sound = live.and(self.transmit.studio.as_ref()).and_then(|s| s.sound());
        let names: Vec<String> = settings.muted_apps.iter().map(|a| a.name.clone()).collect();
        let but = |name: &str| if party { format!("Tudo menos {name}: a festa toca só o som dele.") } else { format!("Tudo menos {name}: a transmissão leva só o som dele.") };
        let muted = match (&sound, &only) {
            (Some(s), _) if s.only_app.is_some() => but(s.only_app.as_deref().unwrap_or_default()),
            (None, Some(name)) if live.is_none() => but(name),
            (Some(s), _) if s.separated => format!("Agora vai o som do PC {}.", s.separation),
            (Some(_), _) if settings.separate_app_audio => "Agora vai todo o som do PC, com a voz da rede junto: o Windows não deixou separar o som por app.".into(),
            (Some(_), _) => "Agora vai todo o som do PC, com a voz da rede junto (separar o som por app está desligado nas Configurações).".into(),
            _ if !settings.separate_app_audio => "Nada: separar o som por app está desligado nas Configurações, então vai todo o som do PC, até a voz da rede.".into(),
            _ if names.is_empty() => "A voz da rede e os sons do ScreenFlow. Dá para tirar outros apps também.".into(),
            _ => format!("A voz da rede, os sons do ScreenFlow, {}.", MutedApp::join_names(&names)),
        };
        let description = match live {
            None => "O visualizador mexe quando a transmissão começa.".to_owned(),
            Some(live) => live.session.audio_description().unwrap_or_else(|| if on { "Som do PC".into() } else { "Som desligado".into() }),
        };
        let level = sound.as_ref().map(|s| s.meter.level());
        let state = match level {
            _ if !on => "Desligado",
            None => "Sem som",
            Some(level) if level > 0.05 => "Tocando",
            Some(_) => "Silêncio",
        };
        let v = &mut self.transmit.view;
        v.meter = sound.map(|s| s.meter);
        v.audio = on.then_some(AudioCard { state, description, muted, can_choose: only.is_none() });
        if v.meter.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    // ───────────────────────── Apps que ficam fora ─────────────────────────

    pub(super) fn open_apps(&mut self, ctx: &Context) {
        let supported = self.transmit.studio.as_ref().is_some_and(|s| s.separates_apps());
        self.transmit.view.apps = Some(AppsPopup { supported, opened: ctx.cumulative_pass_nr(), ..Default::default() });
        self.load_apps();
    }

    pub(super) fn load_apps(&mut self) {
        let (Some(studio), Some(popup)) = (self.transmit.studio.clone(), &mut self.transmit.view.apps) else { return };
        popup.status = Some("Procurando os apps abertos…");
        self.jobs.run("listar os apps abertos", move || studio.apps(false), |app, ctx, running| {
            let Some(popup) = &mut app.transmit.view.apps else { return };
            // O que já foi marcado aqui continua marcado; da primeira vez, o que está salvo.
            let muted: Vec<MutedApp> = if popup.rows.is_empty() {
                app.store.current.muted_apps.clone()
            } else {
                popup.rows.iter().filter(|r| r.muted).map(|r| MutedApp::new(&r.exe, &r.name)).collect()
            };
            let mut rows: Vec<AppRow> = running
                .iter()
                .map(|a| AppRow {
                    exe: a.exe.clone(),
                    name: a.name.clone(),
                    detail: if a.playing { "Tocando som agora" } else { "Aberto" },
                    icon: a.icon.as_ref().map(|icon| super::fill::texture(ctx, &format!("app-{}", a.exe), icon)),
                    muted: muted.iter().any(|m| m.exe == a.exe),
                })
                .collect();
            let closed = muted.into_iter().filter(|m| running.iter().all(|a| a.exe != m.exe));
            rows.extend(closed.map(|m| AppRow { exe: m.exe, name: m.name, detail: "Fechado agora", icon: None, muted: true }));
            rows.sort_by_key(|row| !row.muted);
            popup.status = rows.is_empty().then_some("Nenhum app com janela ou som aberto agora. Abra o app e clique em atualizar.");
            popup.rows = rows;
        });
    }

    /// Fechou a janelinha: vale o que ficou marcado.
    pub(super) fn close_apps(&mut self) {
        let Some(popup) = self.transmit.view.apps.take() else { return };
        if popup.rows.is_empty() {
            return;
        }
        let chosen: Vec<_> = popup.rows.iter().filter(|r| r.muted).map(|r| Some(MutedApp::new(&r.exe, &r.name))).collect();
        let muted = MutedApp::normalize(&chosen);
        let exes = |apps: &[MutedApp]| apps.iter().map(|a| a.exe.clone()).collect::<HashSet<_>>();
        if exes(&muted) == exes(&self.store.current.muted_apps) {
            return;
        }
        let names: Vec<String> = muted.iter().map(|a| a.name.clone()).collect();
        self.store.current.muted_apps = muted;
        self.save("os apps fora do som");
        self.audio_options_changed();
        let text = if names.is_empty() {
            "Os outros apps voltam a ir no som da transmissão.".to_owned()
        } else {
            format!("O som de {} fica fora da transmissão.", MutedApp::join_names(&names))
        };
        self.toasts.push(ToastKind::Success, text);
    }

    // ───────────────────────── O que quem assiste pode fazer ─────────────────────────

    pub(super) fn viewer_controls_changed(&mut self, on: bool) {
        self.store.current.viewer_controls = on;
        self.save("os controles de quem assiste");
        if !self.transmit.is_live() {
            return;
        }
        self.publish_remote_state();
        self.republish_audio_apps();
        self.media_again();
        self.publish_audio_apps();
        self.toasts.push(
            ToastKind::Success,
            if on { "Quem assiste já pode trocar a qualidade, pausar e pular a música e tirar apps do som." } else { "Agora só você mexe na qualidade, na música e no som da transmissão." },
        );
    }

    /// Quem assiste pode tirar apps: só com o som do PC indo junto, separado por app.
    fn viewers_choose_apps(&self, live: &Live) -> bool {
        let settings = &self.store.current;
        settings.viewer_controls
            && live.session.audio_enabled()
            && settings.separate_app_audio
            && self.transmit.studio.as_ref().is_some_and(|s| s.separates_apps())
            && self.only_app(live.mode).is_none()
    }

    fn remote_state(&self, live: &Live) -> RemoteState {
        if !self.store.current.viewer_controls {
            return RemoteState::default();
        }
        let (video, camera) = (live.session.has_video(), live.mode == StreamMode::Camera);
        let options = live.session.options();
        let screen = video && !camera;
        RemoteState {
            can_change_quality: video,
            can_control_media: true,
            can_choose_apps: self.viewers_choose_apps(live),
            resolutions: if screen { Resolution::all().iter().map(|r| r.label.clone()).collect() } else { Vec::new() },
            frame_rates: if screen { FRAME_RATES.to_vec() } else { Vec::new() },
            camera_qualities: if camera { camera_qualities().into_iter().map(|(r, fps, _)| RemoteQuality { resolution: r.label, fps }).collect() } else { Vec::new() },
            resolution: if video { options.resolution.label.clone() } else { String::new() },
            fps: if video { options.fps } else { 0 },
            adaptive: live.session.adaptive_quality(),
        }
    }

    pub(super) fn publish_remote_state(&self) {
        if let Some(live) = &self.transmit.live {
            live.session.publish_remote_state(self.remote_state(live));
        }
    }

    /// Lê os apps com som e manda a lista, se mudou.
    pub(super) fn publish_audio_apps(&mut self) {
        let Some(live) = &self.transmit.live else { return };
        if !self.viewers_choose_apps(live) {
            return self.republish_audio_apps();
        }
        let (Some(studio), serial) = (self.transmit.studio.clone(), live.serial) else { return };
        self.jobs.run("apps com som", move || studio.apps(true), move |app, _, running| {
            let Some(live) = app.transmit.live.as_ref().filter(|live| live.serial == serial) else { return };
            if !app.viewers_choose_apps(live) {
                return;
            }
            let next = app.audio_apps(running.into_iter().map(|a| (a.exe, a.name, a.playing)).collect());
            if next != live.session.published_audio_apps() {
                live.session.publish_audio_apps(next);
            }
        });
    }

    /// A mesma lista de antes com o que está fora agora.
    fn republish_audio_apps(&self) {
        let Some(live) = &self.transmit.live else { return };
        let published = live.session.published_audio_apps();
        if self.viewers_choose_apps(live) {
            live.session.publish_audio_apps(self.audio_apps(published.apps.into_iter().map(|a| (a.exe, a.name, a.playing)).collect()));
        } else if !published.apps.is_empty() {
            live.session.publish_audio_apps(AudioApps::default());
        }
    }

    fn audio_apps(&self, running: Vec<(String, String, bool)>) -> AudioApps {
        let muted = &self.store.current.muted_apps;
        let is_muted = |exe: &str| muted.iter().any(|m| m.exe.eq_ignore_ascii_case(exe));
        let closed: Vec<_> = muted.iter().filter(|m| running.iter().all(|(exe, ..)| !exe.eq_ignore_ascii_case(&m.exe))).collect();
        let mut apps: Vec<RemoteAudioApp> = closed.into_iter().map(|m| RemoteAudioApp { exe: m.exe.clone(), name: m.name.clone(), excluded: true, playing: false }).collect();
        apps.extend(running.into_iter().map(|(exe, name, playing)| RemoteAudioApp { excluded: is_muted(&exe), exe, name, playing }));
        apps.sort_by_cached_key(|a| (!a.playing, !a.excluded, a.name.to_lowercase()));
        apps.truncate(remote::MAX_APPS);
        AudioApps { apps }
    }

    /// Um pedido feito pelo player de quem assiste (a sessão já conferiu se ele cabe no que foi liberado).
    pub(super) fn remote_requested(&mut self, request: RemoteRequest) {
        if !self.store.current.viewer_controls {
            return;
        }
        let who = request.viewer_name;
        match request.message {
            ControlMessage::QualityRequest(wanted) => self.quality_requested(&who, &wanted),
            ControlMessage::MediaCommand(command) => self.media_requested(request.viewer_id, &who, command),
            ControlMessage::AudioAppsRequest(wanted) => self.apps_requested(&who, &wanted),
            _ => {}
        }
    }

    fn quality_requested(&mut self, who: &str, wanted: &QualityRequest) {
        let Some(live) = &self.transmit.live else { return };
        let label = Resolution::from_label(Some(&wanted.resolution)).label;
        let settings = &mut self.store.current;
        match live.mode {
            StreamMode::AudioOnly => return,
            StreamMode::Camera => (settings.camera_resolution, settings.camera_fps) = (label, wanted.fps),
            StreamMode::Screen => (settings.resolution, settings.fps) = (label, wanted.fps),
        }
        settings.adaptive_quality = wanted.adaptive;
        self.quality_changed(Some(who));
    }

    fn apps_requested(&mut self, who: &str, wanted: &AudioAppsRequest) {
        let Some(live) = self.transmit.live.as_ref().filter(|live| self.viewers_choose_apps(live)) else { return };
        let published = live.session.published_audio_apps();
        let before = self.store.current.muted_apps.clone();
        let name_of = |exe: &str| {
            let saved = before.iter().find(|a| a.exe.eq_ignore_ascii_case(exe)).map(|a| a.name.clone());
            saved.or_else(|| published.apps.iter().find(|a| a.exe.eq_ignore_ascii_case(exe)).map(|a| a.name.clone())).unwrap_or_else(|| MutedApp::default_name(exe))
        };
        let wanted = remote::exclusion(&published, before.iter().map(|a| a.exe.as_str()), wanted);
        let muted = MutedApp::normalize(&wanted.iter().map(|exe| Some(MutedApp::new(exe, &name_of(exe)))).collect::<Vec<_>>());
        let missing = |from: &[MutedApp], other: &[MutedApp]| -> Vec<String> {
            from.iter().filter(|a| other.iter().all(|b| b.exe != a.exe)).map(|a| a.name.clone()).collect()
        };
        let (added, removed) = (missing(&muted, &before), missing(&before, &muted));
        if added.is_empty() && removed.is_empty() {
            return self.republish_audio_apps();
        }
        // A janelinha daqui, se estiver aberta, mostra o que mudou: senão, ao fechar, ela desfaria a troca.
        if let Some(popup) = self.transmit.view.apps.as_mut().filter(|p| !p.rows.is_empty()) {
            for row in &mut popup.rows {
                row.muted = muted.iter().any(|m| m.exe == row.exe);
            }
            for app in &muted {
                if popup.rows.iter().all(|r| r.exe != app.exe) {
                    popup.rows.push(AppRow { exe: app.exe.clone(), name: app.name.clone(), detail: "Tirado por quem assiste", icon: None, muted: true });
                }
            }
        }
        self.store.current.muted_apps = muted;
        self.save("os apps fora do som");
        self.audio_options_changed();
        let (out, back) = (MutedApp::join_names(&added), MutedApp::join_names(&removed));
        let text = match (added.is_empty(), removed.is_empty()) {
            (false, true) => format!("{who} tirou o som de {out} da transmissão."),
            (true, _) => format!("{who} devolveu o som de {back} à transmissão."),
            _ => format!("{who} tirou o som de {out} e devolveu o de {back}."),
        };
        self.toasts.push(ToastKind::Info, text);
    }

    // ───────────────────────── O que está tocando ─────────────────────────

    pub(super) fn start_media(&mut self) {
        let Some(studio) = self.transmit.studio.clone() else { return };
        let serial = self.transmit.serial;
        // Conversar com o Windows pela primeira vez demora um instante.
        self.jobs.run("controles de mídia", move || studio.media().map(Arc::from), move |app, _, media: Option<Arc<dyn MediaRemote>>| {
            if let Some(live) = app.transmit.live.as_mut().filter(|live| live.serial == serial) {
                live.sound.remote = media;
            }
        });
    }

    /// Lê de novo já na próxima volta, e manda mesmo sem mudança.
    fn media_again(&mut self) {
        if let Some(live) = &mut self.transmit.live {
            live.sound.next_poll = None;
            live.sound.published = None;
        }
    }

    pub(super) fn sync_media(&mut self) {
        let now = Instant::now();
        let Some(live) = &self.transmit.live else { return };
        if live.sound.next_apps.is_none_or(|at| now >= at) {
            if let Some(live) = &mut self.transmit.live {
                live.sound.next_apps = Some(now + APPS_EVERY);
            }
            self.publish_audio_apps();
        }
        let only = self.live_only_exe();
        let (muted, viewer_controls) = (self.store.current.muted_apps.clone(), self.store.current.viewer_controls);
        let Some(live) = &mut self.transmit.live else { return };
        let media = &mut live.sound;
        let Some(remote) = media.remote.clone().filter(|_| media.next_poll.is_none_or(|at| now >= at)) else { return };
        media.next_poll = Some(now + POLL);
        media.tracker.tick(tick_ms());

        let (sessions, current) = remote.sessions();
        let audio = live.session.audio_enabled();
        // O som do app vai junto: não foi tirado e, com um app só na transmissão, é ele.
        let goes = |s: &MediaSession| {
            audio
                && !muted.iter().any(|m| media_apps::matches(Some(&s.app_id), Some(&m.exe)))
                && only.as_ref().is_none_or(|exe| media_apps::matches(Some(&s.app_id), Some(exe)))
        };
        let keep = media.shown.as_ref().filter(|_| media.bound).map(|s| s.id.clone());
        let shared = only.as_deref().or(live.window_exe.as_deref());
        let (found, bound) =
            media_apps::bind(&sessions, |s| &s.id, |s| &s.app_id, current.as_deref(), shared, media.pinned.as_deref(), goes, |s| s.timeline.playing, keep.as_deref());
        let shown = found.cloned();
        if shown.as_ref().map(|s| &s.id) != media.shown.as_ref().map(|s| &s.id) || bound != media.bound {
            media.key = Uuid::new_v4().simple().to_string()[..12].to_owned();
            media.tracker.reset();
        }
        let share = viewer_controls && bound && shown.as_ref().is_some_and(goes);
        (media.sessions, media.bound) = (sessions, bound);
        media.shown = shown;
        let Some(info) = &media.shown else {
            media.cover = None;
            return publish(live, MediaState::default());
        };
        let position = seconds(info.timeline.position_at(chrono::Utc::now()));
        media.tracker.observe(position, tick_ms());
        match &info.cover {
            None => media.cover = None,
            Some(data) if media.cover.as_ref().is_none_or(|c| !Arc::ptr_eq(&c.source, data)) => {
                media.cover = Some(Cover { source: data.clone(), small: small_cover(data), texture: None });
            }
            Some(_) => {}
        }
        if !share {
            return publish(live, MediaState::default());
        }
        let duration = seconds(info.timeline.duration);
        let (start, end) = if info.can_seek { info.seek } else { (0.0, 0.0) };
        let next = MediaState {
            app_name: info.app_name.clone(),
            title: info.title.clone(),
            artist: info.artist.clone(),
            playing: info.timeline.playing,
            position_seconds: position,
            duration_seconds: duration,
            can_previous: info.can_previous,
            can_next: info.can_next,
            can_play_pause: info.can_play_pause,
            can_seek: info.can_seek,
            cover: media.cover.as_ref().and_then(|c| c.small.clone()),
            session_key: Some(media.key.clone()),
            seek_start_seconds: start,
            seek_end_seconds: end,
            live: info.live,
            no_seek: (!info.can_seek).then(|| if duration > 0.0 { seek::NO_SEEK_UNSUPPORTED } else { seek::NO_SEEK_NO_TIMELINE }.to_owned()),
            // O volume da transmissão é fixo: cada pessoa ajusta só o que ouve.
            volume: None,
        };
        publish(live, next);
    }

    pub(super) fn fill_media(&mut self, ctx: &Context) {
        let only = self.live_only_exe();
        let t = &mut self.transmit;
        let Some(live) = &mut t.live else {
            t.view.media = None;
            return;
        };
        let media = &mut live.sound;
        let Some(info) = &media.shown else {
            t.view.media = None;
            return;
        };
        if let Some(cover) = &mut media.cover
            && cover.texture.is_none()
            && let Some(image) = pictures::decode(&cover.source, 160)
        {
            let size = [image.width() as usize, image.height() as usize];
            cover.texture = Some(ctx.load_texture("capa", ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR));
        }
        let position = seconds(info.timeline.position_at(chrono::Utc::now()));
        let duration = seconds(info.timeline.duration);
        let range = if info.can_seek { SeekRange::new(info.seek.0, info.seek.1) } else { SeekRange::EMPTY };
        let state = match (info.live, info.timeline.playing) {
            (true, true) => "ao vivo",
            (_, true) => "tocando agora",
            _ => "pausado",
        };
        let pending = media.tracker.phase == SeekPhase::Pending;
        let note = if !media.bound {
            Some(if only.is_some() || live.window_exe.is_some() {
                format!("{} não é o app que você está transmitindo: quem assiste não vê nem controla. Escolha na lista para ligar.", info.app_name)
            } else {
                "Mais de um app está tocando. Escolha na lista qual a transmissão controla; até lá, só você vê e controla.".into()
            })
        } else if pending {
            Some(format!("Indo para {}…", clock(media.tracker.target)))
        } else if let (SeekPhase::Done | SeekPhase::Failed, Some(outcome)) = (media.tracker.phase, &media.tracker.outcome) {
            Some(seek::describe(outcome).to_owned())
        } else if range.is_empty() {
            Some(if duration > 0.0 {
                "Esse app não deixa mudar o ponto pelos controles de mídia do Windows.".into()
            } else {
                "Esse app não informa a posição e a duração, então não dá para mudar o ponto.".into()
            })
        } else if info.live {
            Some(format!("Ao vivo: dá para voltar até {}.", clock(range.start)))
        } else if range.start > 0.5 || (duration > 0.0 && range.end < duration - 0.5) {
            Some(format!("O app só deixa buscar entre {} e {}.", clock(range.start), clock(range.end)))
        } else {
            None
        };
        let sessions = (media.sessions.len() > 1 || !media.bound).then(|| {
            let mut options: Vec<String> = Vec::new();
            for (i, session) in media.sessions.iter().enumerate() {
                let repeated = media.sessions.iter().filter(|s| s.app_name == session.app_name).count() > 1;
                options.push(if repeated { format!("{} ({})", session.app_name, i + 1) } else { session.app_name.clone() });
            }
            let mut selected = media.sessions.iter().position(|s| s.id == info.id).unwrap_or(0);
            if !media.bound {
                options.insert(0, "Escolher o app…".into());
                selected = 0;
            }
            Choice { options, selected }
        });
        t.view.media = Some(MediaCard {
            app: format!("{} · {state}", info.app_name),
            title: if info.title.is_empty() { info.app_name.clone() } else { info.title.clone() },
            artist: info.artist.clone(),
            art: media.cover.as_ref().and_then(|c| c.texture.clone()),
            playing: info.timeline.playing,
            can_previous: info.can_previous,
            can_next: info.can_next,
            can_play_pause: info.can_play_pause,
            range: (!range.is_empty()).then_some((range.start, range.end)),
            position: if pending { media.tracker.target } else { position },
            duration: (duration > 0.0 || !range.is_empty()).then_some(if duration > 0.0 { duration } else { range.end }),
            live: info.live,
            pending,
            note,
            sessions,
        });
    }

    pub(super) fn choose_media(&mut self, index: usize) {
        let Some(live) = &mut self.transmit.live else { return };
        let media = &mut live.sound;
        let index = if media.bound { Some(index) } else { index.checked_sub(1) };
        if let Some(session) = index.and_then(|i| media.sessions.get(i)) {
            media.pinned = Some(session.id.clone());
            self.media_again();
        }
    }

    pub(super) fn media_key(&mut self, key: MediaKey) {
        let Some(live) = &self.transmit.live else { return };
        if let (Some(remote), Some(shown)) = (&live.sound.remote, &live.sound.shown) {
            remote.key(&shown.id, key);
        }
        self.media_again();
    }

    pub(super) fn media_skip(&mut self, delta: f64) {
        let shown = self.transmit.live.as_ref().and_then(|live| live.sound.shown.as_ref());
        let Some(position) = shown.map(|s| seconds(s.timeline.position_at(chrono::Utc::now()))) else { return };
        self.media_seek(position + delta);
    }

    pub(super) fn media_seek(&mut self, position: f64) {
        let Some(live) = &mut self.transmit.live else { return };
        let media = &mut live.sound;
        let Some(shown) = media.shown.as_ref().filter(|s| s.can_seek) else { return };
        let target = SeekRange::new(shown.seek.0, shown.seek.1).clamp(position);
        let Some(request) = media.tracker.begin(target, tick_ms()) else { return };
        media.queue.push_back((shown.id.clone(), target, SeekFrom::Host(request)));
        self.next_seek();
    }

    /// Uma busca por vez: duas juntas no mesmo app se atrapalham.
    fn next_seek(&mut self) {
        let post = self.jobs.post();
        let Some(live) = &mut self.transmit.live else { return };
        let media = &mut live.sound;
        let Some(remote) = media.remote.clone().filter(|_| !media.seeking) else { return };
        let Some((id, target, from)) = media.queue.pop_front() else { return };
        media.seeking = true;
        let serial = live.serial;
        remote.seek(&id, target, Box::new(move |outcome| post.send(move |app, _| app.sought(serial, target, from, outcome))));
    }

    fn sought(&mut self, serial: u64, target: f64, from: SeekFrom, outcome: &'static str) {
        let Some(live) = self.transmit.live.as_mut().filter(|live| live.serial == serial) else { return };
        live.sound.seeking = false;
        match from {
            SeekFrom::Host(request_id) => {
                let result = MediaCommandResult { request_id, command: MediaCommand::SEEK.into(), outcome: outcome.into(), position_seconds: target };
                if live.sound.tracker.resolve(&result, tick_ms()) && !seek::succeeded(outcome) {
                    self.toasts.push(ToastKind::Warning, seek::describe(outcome));
                }
            }
            SeekFrom::Viewer { id, command, done } => {
                live.session.send_media_result(id, MediaCommandResult { request_id: command.request_id, command: command.command, outcome: outcome.into(), position_seconds: target });
                if seek::succeeded(outcome) {
                    self.toasts.push(ToastKind::Info, done);
                }
            }
        }
        self.media_again();
        self.next_seek();
    }

    /// Alguém mexeu na música pelo player.
    fn media_requested(&mut self, id: Uuid, who: &str, command: MediaCommand) {
        let Some(live) = &mut self.transmit.live else { return };
        let media = &mut live.sound;
        let reply = |outcome: &str| {
            let result = MediaCommandResult { request_id: command.request_id, command: command.command.clone(), outcome: outcome.into(), position_seconds: 0.0 };
            live.session.send_media_result(id, result);
        };
        let published = media.published.clone().filter(|p| p.available() && media.bound);
        let (Some(published), Some(shown), Some(remote)) = (published, &media.shown, &media.remote) else { return reply(seek::OUTCOME_UNAVAILABLE) };
        if !seek::same_session(&published, &command) {
            return reply(seek::OUTCOME_STALE);
        }
        let what = match published.title.char_indices().nth(60) {
            _ if published.title.is_empty() => "o que está tocando".to_owned(),
            Some((cut, _)) => format!("“{}…”", &published.title[..cut]),
            None => format!("“{}”", published.title),
        };
        let key = |key| {
            remote.key(&shown.id, key);
            reply(seek::OUTCOME_DONE);
        };
        let text = match command.command.as_str() {
            MediaCommand::PLAY_PAUSE => {
                key(MediaKey::PlayPause);
                if published.playing { format!("{who} pausou {what}.") } else { format!("{who} deu play em {what}.") }
            }
            MediaCommand::PREVIOUS => {
                key(MediaKey::Previous);
                format!("{who} voltou para a anterior.")
            }
            MediaCommand::NEXT => {
                key(MediaKey::Next);
                format!("{who} pulou para a próxima.")
            }
            MediaCommand::SEEK | MediaCommand::SKIP_BY => {
                let position = seconds(shown.timeline.position_at(chrono::Utc::now()));
                let Some(target) = seek::target(&published, &command, position) else { return reply(seek::OUTCOME_UNAVAILABLE) };
                let done = if command.command == MediaCommand::SKIP_BY {
                    format!("{who} {} {:.0} s em {what}.", if command.delta_seconds > 0.0 { "avançou" } else { "voltou" }, command.delta_seconds.abs())
                } else {
                    format!("{who} levou {what} para {}.", clock(target))
                };
                let shown = shown.id.clone();
                media.queue.push_back((shown, target, SeekFrom::Viewer { id, command, done }));
                return self.next_seek();
            }
            // O volume de quem transmite não muda mais por aqui.
            _ => return reply(seek::OUTCOME_UNAVAILABLE),
        };
        self.toasts.push(ToastKind::Info, text);
        self.media_again();
    }
}

fn publish(live: &mut Live, next: MediaState) {
    let media = &mut live.sound;
    let ago = media.published_at.map_or(f64::MAX, |at| at.elapsed().as_secs_f64());
    if !remote::should_publish(media.published.as_ref(), ago, &next) {
        return;
    }
    media.published = Some(next.clone());
    media.published_at = Some(Instant::now());
    live.session.publish_media(next);
}
