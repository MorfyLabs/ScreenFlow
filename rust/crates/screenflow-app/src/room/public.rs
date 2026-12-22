//! Servidores públicos (`PublicServerService.cs`): o dono anuncia o servidor dele para quem está na mesma rede, quem quer
//! entrar pede, e o PC do dono responde sozinho com o convite cifrado só para essa pessoa.

use super::service::{Event, News, RoomService};
use super::spaces::Link;
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::{self, RoomPacketType};
use screenflow_room::private_room;
use screenflow_room::public_servers::{self as wire, EphemeralKey, PublicServerAd, PublicServerBook, PublicServerLimiter};
use screenflow_settings::settings::SettingsStore;
use std::net::SocketAddr;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Quanto um pedido espera a resposta do dono.
const PENDING_FOR_MS: i64 = 20_000;
const MAX_PENDING: usize = 4;

struct Pending {
    key: String,
    mine: EphemeralKey,
    ad: PublicServerAd,
    until: i64,
}

/// Um servidor que aparece em "Descobrir servidores".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub key: String,
    pub name: String,
    pub members: i32,
    /// O endereço do dono ("26.1.2.3:47802").
    pub source: String,
    /// Você já está nele.
    pub mine: bool,
    /// O pedido foi e a resposta não chegou.
    pub asked: bool,
}

#[derive(Default)]
pub struct PublicServers {
    book: PublicServerBook,
    pending: Vec<Pending>,
}

/// Quem lê os pacotes abertos na thread da porta: segura quem manda demais e passa o resto adiante.
pub(super) fn reader(events: Sender<Event>) -> Arc<dyn Fn(Vec<u8>, SocketAddr) + Send + Sync> {
    let limits = Mutex::new((PublicServerLimiter::new(8, 300, 10_000), PublicServerLimiter::new(2, 20, 60_000)));
    Arc::new(move |data, from| {
        let Some((kind, _)) = packet::read_header(&data) else { return };
        let (source, now) = (from.ip().to_string(), NetTime::now().to_unix_ms());
        let allowed = limits.lock().is_ok_and(|mut limits| match kind {
            RoomPacketType::PublicServerAd => limits.0.allow(&source, now),
            RoomPacketType::PublicServerInvite => limits.0.allow(&format!("invite:{source}"), now),
            RoomPacketType::PublicServerJoin => limits.1.allow(&source, now),
            _ => false,
        });
        if allowed {
            let _ = events.send(Event::Public(data, from));
        }
    })
}

impl RoomService {
    fn has_tag(&self, tag: &str) -> bool {
        self.spaces.iter().filter_map(|server| server.space()).any(|space| space.info.tag().eq_ignore_ascii_case(tag))
    }

    /// Os servidores públicos vistos agora.
    pub fn listings(&mut self) -> Vec<Listing> {
        let me = self.self_id();
        let found = self.public.book.current(NetTime::now().to_unix_ms());
        found
            .into_iter()
            .filter(|(ad, _)| ad.owner != me)
            .map(|(ad, source)| Listing {
                mine: self.has_tag(&ad.tag_text()),
                asked: self.public.pending.iter().any(|p| p.key == ad.key()),
                key: ad.key(),
                name: ad.name,
                members: i32::from(ad.members),
                source,
            })
            .collect()
    }

    /// Pede ao dono para entrar. A resposta chega em [`News::Public`].
    pub fn ask_to_join(&mut self, key: &str) -> Result<(), String> {
        let Some(hub) = self.hub.clone() else { return Err("A sala da rede está parada.".into()) };
        let now = NetTime::now().to_unix_ms();
        let Some((ad, source)) = self.public.book.find(key, now) else {
            return Err("Esse servidor parou de aparecer. Tente de novo em alguns segundos.".into());
        };
        if self.public.pending.iter().any(|p| p.key == key) {
            return Err("O pedido já foi enviado. Aguarde a resposta do dono.".into());
        }
        if self.public.pending.len() >= MAX_PENDING {
            return Err("Aguarde os pedidos anteriores terminarem.".into());
        }
        if self.has_tag(&ad.tag_text()) {
            return Err("Você já está neste servidor.".into());
        }
        let target: SocketAddr = source.parse().map_err(|_| "Não deu para achar o endereço do dono.".to_owned())?;
        let mine = EphemeralKey::new();
        if let Some(packet) = wire::join(self.self_id(), &ad.tag, mine.public_key(), now) {
            hub.send_to(&packet, target);
        }
        self.public.pending.push(Pending { key: key.to_owned(), mine, ad, until: now + PENDING_FOR_MS });
        Ok(())
    }

    /// A cada 5 segundos: anuncia os seus servidores públicos e esquece os pedidos sem resposta.
    pub(super) fn public_tick(&mut self, news: &mut Vec<News>) {
        let now = NetTime::now().to_unix_ms();
        let before = self.public.pending.len();
        self.public.pending.retain(|pending| pending.until >= now);
        if self.public.pending.len() < before {
            news.push(News::Public("O dono não respondeu ao pedido. Ele precisa estar com o ScreenFlow aberto e o servidor público ligado.".into(), false));
        }
        let Some(hub) = &self.hub else { return };
        for (server, info) in self.public_spaces().filter(|(_, info)| info.connected) {
            let Some(secret) = &info.secret else { continue };
            let tag = private_room::room_tag(secret);
            if let Some(packet) = wire::ad(self.self_id(), &self.signer(), &tag, server.title(), server.online_count() as i32, now) {
                hub.broadcast_open(&packet);
            }
        }
    }

    pub(super) fn public_packet(&mut self, store: &mut SettingsStore, data: &[u8], from: SocketAddr, news: &mut Vec<News>) {
        let now = NetTime::now().to_unix_ms();
        match packet::read_header(data) {
            Some((RoomPacketType::PublicServerAd, _)) => {
                if let Some(ad) = wire::read_ad(data, now) {
                    self.public.book.accept(&ad, &from.to_string(), now);
                }
            }
            Some((RoomPacketType::PublicServerJoin, _)) => self.answer_join(data, from, now),
            Some((RoomPacketType::PublicServerInvite, _)) => news.extend(self.open_public_invite(store, data, now)),
            _ => {}
        }
    }

    /// Alguém pediu para entrar num servidor público seu: responde com o convite cifrado só para essa pessoa.
    fn answer_join(&self, data: &[u8], from: SocketAddr, now: i64) {
        let Some(request) = wire::read_join(data, now).filter(|request| request.requester != self.self_id()) else { return };
        let Some(hub) = &self.hub else { return };
        let wanted = self.public_spaces().find(|(_, info)| info.secret.as_ref().is_some_and(|secret| private_room::room_tag(secret) == request.tag));
        let Some((server, _)) = wanted else { return };
        // Quem foi expulso ou banido não recebe o convite de novo.
        if server.rules().is_none_or(|rules| rules.is_excluded(request.requester, now)) {
            return;
        }
        let Some(code) = server.space().and_then(|space| space.invite_code()) else { return };
        if let Some(packet) = wire::invite(self.self_id(), &self.signer(), request.requester, &request.tag, &request.ephemeral_key, &code, now) {
            hub.send_to(&packet, from);
        }
    }

    /// Chegou a resposta de um dono: se é a de um pedido nosso e tudo confere, entra no servidor.
    fn open_public_invite(&mut self, store: &mut SettingsStore, data: &[u8], now: i64) -> Option<News> {
        let me = self.self_id();
        let (index, code) = self.public.pending.iter().enumerate().find_map(|(index, pending)| {
            let (_, code) = wire::open_invite(data, now, &pending.ad, me, &pending.mine)?;
            Some((index, code))
        })?;
        self.public.pending.remove(index);
        Some(match self.join_invite_server(store, &code, Link::default()) {
            Ok(id) => {
                let name = self.server(Some(id)).map(|server| server.title().to_owned()).unwrap_or_default();
                News::Public(format!("Você entrou em {name}. Quem estiver nele aparece em alguns segundos."), true)
            }
            Err(problem) => News::Public(problem, false),
        })
    }
}
