//! O aviso "AO VIVO" por cima da tela transmitida: quem assiste, com a foto, e a conexão de cada um.

use super::super::App;
use crate::pictures;
use crate::studio::{BadgeFace, BadgeWindow, LiveBadge, Trouble};
use crate::ui::avatar;
use screenflow_control::area::ScreenRect;
use screenflow_media::app_audio::{CaptureKind, SmallImage};
use screenflow_media::link::LinkQuality;
use screenflow_media::stream_mode::StreamMode;
use screenflow_session::host::ViewerState;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(1);
const FACES: usize = 8;

#[derive(Default)]
pub(super) struct Overlay {
    window: Option<Box<dyn BadgeWindow>>,
    /// O Windows não deixou abrir: não tenta de novo nesta transmissão.
    refused: bool,
    next: Option<Instant>,
    last: LiveBadge,
    photos: HashMap<String, Option<Arc<SmallImage>>>,
}

impl App {
    pub(super) fn sync_badge(&mut self, away: bool) {
        let Some(live) = &mut self.transmit.live else { return };
        let now = Instant::now();
        if !away {
            // Com o ScreenFlow na frente, o "AO VIVO" flutuante sai na hora.
            live.badge.window = None;
            live.badge.next = None;
            return;
        }
        if live.badge.next.is_some_and(|next| now < next) {
            return;
        }
        live.badge.next = Some(now + EVERY);
        if live.mode != StreamMode::Screen || !self.store.current.live_overlay || !away {
            live.badge.window = None;
            return;
        }
        if live.badge.refused {
            return;
        }

        // Quem entra direto tem a conexão medida; pelo servidor, só o nome.
        let mut people: Vec<(String, Option<LinkQuality>)> = Vec::new();
        for viewer in live.session.viewers().into_iter().filter(|v| v.state == ViewerState::Streaming) {
            let named = if viewer.is_server {
                viewer.audience_names.into_iter().map(|name| (name, None)).collect()
            } else {
                vec![(viewer.name, Some(LinkQuality::from(viewer.loss_rate, viewer.round_trip_ms)))]
            };
            for (name, link) in named {
                let name = name.trim().to_owned();
                if !name.is_empty() && !people.iter().any(|(known, _)| known.to_lowercase() == name.to_lowercase()) {
                    people.push((name, link));
                }
            }
        }
        let count = (live.session.watching_count().max(0) as usize).max(people.len());
        let text = match count {
            0 => "ninguém ainda".to_owned(),
            1 => "1 pessoa".into(),
            n => format!("{n} pessoas"),
        };
        let room: Vec<_> = self.rooms.servers().flat_map(|server| server.people()).collect();
        let mut faces = Vec::new();
        for (name, link) in people.iter().take(FACES) {
            let person = room.iter().find(|p| p.name.trim().to_lowercase() == name.to_lowercase());
            let photo = person.and_then(|p| p.avatar.clone()).and_then(|file| {
                if !live.badge.photos.contains_key(&file) {
                    // Ainda não chegou: tenta de novo na próxima volta.
                    let data = self.rooms.blob(&file)?;
                    let image = pictures::decode(&data, pictures::AVATAR_SIDE)
                        .map(|image| Arc::new(SmallImage { width: image.width(), height: image.height(), rgba: image.into_raw() }));
                    live.badge.photos.insert(file.clone(), image);
                }
                live.badge.photos.get(&file).cloned().flatten()
            });
            let palette = person.map_or_else(|| name.to_lowercase().bytes().map(usize::from).sum(), |p| crate::room::rows::palette(p.id));
            let (color, _, _) = avatar::PALETTE[palette % avatar::PALETTE.len()];
            let trouble = match link {
                Some(link) if link.severe() => Trouble::Bad,
                Some(link) if link.poor() => Trouble::Weak,
                _ => Trouble::None,
            };
            faces.push(BadgeFace {
                initial: avatar::initial(name),
                color: [(color >> 16) as u8, (color >> 8) as u8, color as u8],
                photo,
                trouble,
                link: link.as_ref().map(LinkQuality::describe).unwrap_or_default(),
            });
        }
        let badge = LiveBadge { text, more: count.saturating_sub(faces.len()), faces };

        if live.badge.window.is_none() {
            let Some(studio) = self.transmit.studio.clone() else { return };
            let monitors = &self.transmit.monitors;
            let area_of = |m: &screenflow_media::display::DisplayMonitor| ScreenRect { x: m.x, y: m.y, width: m.width, height: m.height };
            let primary = || monitors.iter().find(|m| m.is_primary).or(monitors.first()).map(area_of);
            let area = if live.target.kind == CaptureKind::Window {
                // O monitor em que a janela está.
                studio.bounds(&live.target, None).and_then(|w| {
                    let (x, y) = (w.x + w.width / 2, w.y + w.height / 2);
                    monitors.iter().map(area_of).find(|m| x >= m.x && y >= m.y && x < m.x + m.width && y < m.y + m.height)
                })
            } else {
                monitors.iter().find(|m| m.device_name == live.target.id).map(area_of)
            };
            let Some(area) = area.or_else(primary) else { return };
            live.badge.window = studio.live_badge(area);
            if live.badge.window.is_none() {
                live.badge.refused = true;
                return;
            }
            live.badge.last = LiveBadge::default();
        }
        if badge != live.badge.last {
            if let Some(window) = &live.badge.window {
                window.update(badge.clone());
            }
            live.badge.last = badge;
        }
    }
}
