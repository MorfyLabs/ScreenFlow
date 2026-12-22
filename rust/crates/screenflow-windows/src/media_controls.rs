//! Os controles de mídia do Windows (`MediaControls.cs`), os mesmos das teclas de mídia e do painel de volume: quem está
//! tocando, e voltar, pausar, pular ou ir para um ponto da música ou do vídeo. Uma thread relê a lista a cada meio segundo.

use chrono::{DateTime, TimeDelta, Utc};
use screenflow_media::media_apps::{self, MediaKey, MediaSession, PlaybackTimeline};
use screenflow_protocol::seek::{self, SeekRange};
use screenflow_room::log;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status, GlobalSystemMediaTransportControlsSessionTimelineProperties as Timeline,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};

const EVERY: Duration = Duration::from_millis(500);
/// Maior capa lida de um app.
const MAX_COVER: u64 = 8_000_000;

type Answer = Box<dyn FnOnce(&'static str) + Send>;

enum Order {
    Key(String, MediaKey),
    Seek(String, f64, Answer),
}

#[derive(Default)]
struct Shared {
    sessions: Vec<MediaSession>,
    current: Option<String>,
}

pub struct MediaControls {
    shared: Arc<Mutex<Shared>>,
    orders: Sender<Order>,
}

impl MediaControls {
    /// Começa a olhar; para quando for solto.
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (orders, receiver) = channel();
        let state = shared.clone();
        let spawned = std::thread::Builder::new().name("ScreenFlow mídia do Windows".into()).spawn(move || run(&state, &receiver));
        if let Err(error) = spawned {
            log::warn(&format!("Controles de mídia do Windows indisponíveis: {error}"));
        }
        MediaControls { shared, orders }
    }

    /// Quem está tocando (ou pausado) agora, e o que as teclas de mídia controlariam.
    pub fn sessions(&self) -> (Vec<MediaSession>, Option<String>) {
        let shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        (shared.sessions.clone(), shared.current.clone())
    }

    pub fn key(&self, id: &str, key: MediaKey) {
        let _ = self.orders.send(Order::Key(id.to_owned(), key));
    }

    /// Vai para `position` (em segundos do começo da mídia) e confere: só diz que deu certo se o app chegou perto do pedido.
    /// `done` recebe um dos `seek::OUTCOME_*`, em outra thread.
    pub fn seek(&self, id: &str, position: f64, done: Answer) {
        if let Err(error) = self.orders.send(Order::Seek(id.to_owned(), position, done))
            && let Order::Seek(_, _, done) = error.0
        {
            done(seek::OUTCOME_UNAVAILABLE);
        }
    }
}

fn run(shared: &Mutex<Shared>, orders: &Receiver<Order>) {
    let manager = match Manager::RequestAsync().and_then(|operation| operation.join()) {
        Ok(manager) => manager,
        Err(error) => {
            log::warn(&format!("Controles de mídia do Windows indisponíveis: {}", error.message()));
            // Quem pedir algo recebe "não dá" pelo canal fechado.
            return;
        }
    };
    let mut covers = Covers::new();
    let mut known: HashMap<String, Session> = HashMap::new();
    loop {
        match read(&manager, &mut covers) {
            Ok((sessions, current, by_id)) => {
                known = by_id;
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = Shared { sessions, current };
            }
            Err(error) => log::debug(&format!("Controles de mídia: {}", error.message())),
        }
        match orders.recv_timeout(EVERY) {
            Ok(Order::Key(id, key)) => {
                if let Some(session) = known.get(&id) {
                    let sent = match key {
                        MediaKey::Previous => session.TrySkipPreviousAsync(),
                        MediaKey::Next => session.TrySkipNextAsync(),
                        MediaKey::PlayPause => session.TryTogglePlayPauseAsync(),
                    };
                    if let Err(error) = sent.and_then(|operation| operation.join()) {
                        log::warn(&format!("Comando de mídia {key:?} falhou: {}", error.message()));
                    }
                }
            }
            Ok(Order::Seek(id, position, done)) => {
                let outcome = match known.get(&id) {
                    None => seek::OUTCOME_UNAVAILABLE,
                    Some(session) => move_to(session, position).unwrap_or_else(|error| {
                        log::warn(&format!("Mudar a posição da mídia falhou: {}", error.message()));
                        seek::OUTCOME_REJECTED
                    }),
                };
                done(outcome);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

const TICKS: f64 = 10_000_000.0;

fn seconds(ticks: i64) -> f64 {
    ticks as f64 / TICKS
}

/// A hora do Windows (100 ns desde 1601); sem hora (alguns apps não mandam), agora.
fn updated_at(timeline: &Timeline) -> DateTime<Utc> {
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
    let ticks = timeline.LastUpdatedTime().map_or(0, |t| t.UniversalTime);
    let year_2000 = UNIX_EPOCH + 946_684_800 * 10_000_000;
    if ticks < year_2000 { Utc::now() } else { DateTime::from_timestamp_micros((ticks - UNIX_EPOCH) / 10).unwrap_or_else(Utc::now) }
}

fn range_of(timeline: &Timeline) -> windows::core::Result<SeekRange> {
    let start = timeline.StartTime()?.Duration;
    Ok(seek::from_timeline(
        seconds(timeline.EndTime()?.Duration - start),
        seconds(timeline.MinSeekTime()?.Duration - start),
        seconds(timeline.MaxSeekTime()?.Duration - start),
    ))
}

fn move_to(session: &Session, position: f64) -> windows::core::Result<&'static str> {
    let timeline = session.GetTimelineProperties()?;
    let range = range_of(&timeline)?;
    if range.is_empty() {
        return Ok(seek::OUTCOME_UNAVAILABLE);
    }
    let target = range.clamp(position);
    let ticks = timeline.StartTime()?.Duration + (target * TICKS) as i64;
    if !session.TryChangePlaybackPositionAsync(ticks)?.join()? {
        return Ok(seek::OUTCOME_REJECTED);
    }
    // O app avisa a posição nova logo depois (o navegador e o Spotify, em menos de meio segundo).
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(250));
        let after = session.GetTimelineProperties()?;
        let mut observed = seconds(after.Position()?.Duration - after.StartTime()?.Duration);
        if session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing {
            observed += (Utc::now() - updated_at(&after)).as_seconds_f64().max(0.0);
        }
        if seek::confirms(target, observed) {
            return Ok(seek::OUTCOME_DONE);
        }
    }
    Ok(seek::OUTCOME_UNCONFIRMED)
}

/// As sessões, a das teclas de mídia e os objetos do Windows de cada uma.
type Reading = (Vec<MediaSession>, Option<String>, HashMap<String, Session>);
type Covers = HashMap<String, (String, Option<Arc<Vec<u8>>>)>;

fn read(manager: &Manager, covers: &mut Covers) -> windows::core::Result<Reading> {
    let sessions = manager.GetSessions()?;
    // Sem nada tocando, o Windows responde "nenhuma" como um erro.
    let current = manager.GetCurrentSession().and_then(|s| s.SourceAppUserModelId()).ok().map(|id| id.to_string());
    let (mut list, mut by_id, mut current_id) = (Vec::new(), HashMap::new(), None);
    for session in &sessions {
        let app_id = session.SourceAppUserModelId().map(|id| id.to_string()).unwrap_or_default();
        let mut id = app_id.clone();
        let mut n = 2;
        while by_id.contains_key(&id) {
            id = format!("{app_id}#{n}");
            n += 1;
        }
        if current_id.is_none() && current.as_deref() == Some(&app_id) {
            current_id = Some(id.clone());
        }
        match describe(&session, &id, &app_id, covers) {
            Ok(info) => list.push(info),
            Err(error) => log::debug(&format!("Sem os dados da mídia de {app_id}: {}", error.message())),
        }
        by_id.insert(id, session);
    }
    covers.retain(|id, _| by_id.contains_key(id));
    Ok((list, current_id, by_id))
}

fn describe(session: &Session, id: &str, app_id: &str, covers: &mut Covers) -> windows::core::Result<MediaSession> {
    let (mut title, mut artist, mut cover) = (String::new(), String::new(), None);
    if let Ok(properties) = session.TryGetMediaPropertiesAsync().and_then(|operation| operation.join()) {
        title = properties.Title().map(|t| t.to_string()).unwrap_or_default();
        artist = properties.Artist().map(|t| t.to_string()).unwrap_or_default();
        if artist.is_empty() {
            artist = properties.AlbumArtist().map(|t| t.to_string()).unwrap_or_default();
        }
        // A capa é lida só quando a música muda.
        let key = format!("{title}\n{artist}");
        cover = match covers.get(id) {
            Some((known, image)) if *known == key => image.clone(),
            _ => {
                let image = properties.Thumbnail().ok().and_then(|reference| read_cover(&reference)).map(Arc::new);
                covers.insert(id.to_owned(), (key, image.clone()));
                image
            }
        };
    }
    let playback = session.GetPlaybackInfo()?;
    let controls = playback.Controls().ok();
    let timeline = session.GetTimelineProperties()?;
    let start = timeline.StartTime()?.Duration;
    let duration = (timeline.EndTime()?.Duration - start).max(0);
    let range = range_of(&timeline)?;
    let on = |ask: fn(&windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackControls) -> windows::core::Result<bool>| {
        controls.as_ref().is_some_and(|c| ask(c).unwrap_or(false))
    };
    let can_seek = on(|c| c.IsPlaybackPositionEnabled()) && !range.is_empty();
    Ok(MediaSession {
        id: id.to_owned(),
        app_id: app_id.to_owned(),
        app_name: media_apps::display_name(Some(app_id)),
        title,
        artist,
        timeline: PlaybackTimeline {
            position: TimeDelta::microseconds((timeline.Position()?.Duration - start) / 10),
            duration: TimeDelta::microseconds(duration / 10),
            updated_at: updated_at(&timeline),
            playing: playback.PlaybackStatus().is_ok_and(|status| status == Status::Playing),
        },
        can_previous: on(|c| c.IsPreviousEnabled()),
        can_next: on(|c| c.IsNextEnabled()),
        can_play_pause: controls.is_none() || on(|c| c.IsPlayPauseToggleEnabled()) || on(|c| c.IsPlayEnabled()) || on(|c| c.IsPauseEnabled()),
        can_seek,
        cover,
        seek: if can_seek { (range.start, range.end) } else { (0.0, 0.0) },
        live: can_seek && duration <= 0,
    })
}

fn read_cover(reference: &IRandomAccessStreamReference) -> Option<Vec<u8>> {
    let read = || -> windows::core::Result<Option<Vec<u8>>> {
        let stream = reference.OpenReadAsync()?.join()?;
        let size = stream.Size()?;
        if size == 0 || size >= MAX_COVER {
            return Ok(None);
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let loaded = reader.LoadAsync(size as u32)?.join()?;
        let mut bytes = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut bytes)?;
        let _ = reader.Close();
        let _ = stream.Close();
        Ok(Some(bytes))
    };
    read().unwrap_or_else(|error| {
        log::debug(&format!("Sem a capa da mídia: {}", error.message()));
        None
    })
}
