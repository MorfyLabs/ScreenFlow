//! (2.0.3) Controle remoto de quem assiste pelo servidor. O servidor só repassa: cada pessoa abre com este PC um canal
//! cifrado próprio ([`screenflow_security::remote_link`]) e, para o controle, é tratada como quem assiste direto: pede,
//! quem transmite libera o que quiser, e tudo é solto quando ela sai, o canal cai ou para de dar sinal.

use super::{grant_message, lock, HostEvent, Inner, ViewerInfo, ViewerState};
use screenflow_control::event;
use screenflow_control::gate::RemoteControlScope;
use screenflow_control::requests::RemoteControlRequest;
use screenflow_net::conn::Conn;
use screenflow_protocol::control::{ControlGrant, ControlMessage, Pong, Tunnel};
use screenflow_room::{log, text};
use screenflow_security::remote_link::{Channel, Frame, Pending};
use screenflow_security::{b64, signer};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Quantas pessoas podem ter um canal (cada abertura custa uma assinatura).
const MAX_PEERS: usize = 64;
/// Aberturas por segundo, no máximo.
const MAX_OPENS_PER_SECOND: u32 = 4;
/// Quem não dá sinal há tanto tempo perde o canal (e solta o que estava apertado). Quem assiste manda um sinal a cada segundo.
const SILENCE: Duration = Duration::from_secs(4);
/// O tempo para terminar a abertura.
const OPENING: Duration = Duration::from_secs(10);

enum State {
    Opening(Box<Pending>),
    Open { channel: Box<Channel>, name: String, member: Option<Uuid>, key: Vec<u8> },
}

struct Peer {
    /// O número desta pessoa no controle remoto: daqui, e novo a cada abertura (nunca o do servidor).
    id: Uuid,
    state: State,
    heard: Instant,
}

#[derive(Default)]
pub(crate) struct RelayedControl {
    /// Pelo número que o servidor deu à pessoa.
    peers: HashMap<String, Peer>,
    conn: Option<Arc<Conn>>,
    opens: (u32, Option<Instant>),
}

pub(crate) type Shared = Mutex<RelayedControl>;

fn send(conn: &Conn, peer: &str, frame: &Frame) {
    conn.send(&ControlMessage::Tunnel(Tunnel { peer: peer.to_string(), data: frame.encode() }));
}

fn seal(channel: &mut Channel, message: &ControlMessage) -> Option<Frame> {
    channel.seal(&serde_json::to_vec(message).ok()?)
}

/// Solta o que a pessoa segurava e esquece a liberação dela.
fn forget(inner: &Inner, id: Uuid) {
    if let Some(control) = inner.remote_input() {
        control.forget(id);
    }
}

/// Um quadro que o servidor repassou.
pub(crate) fn on_tunnel(inner: &Arc<Inner>, conn: &Arc<Conn>, tunnel: Tunnel) {
    let Some(frame) = Frame::decode(&tunnel.data) else { return };
    let peer = tunnel.peer;
    let mut relayed = lock(&inner.relayed);
    relayed.conn = Some(conn.clone());
    match frame {
        Frame::Open(open) => {
            let (Some(me), Some(server)) = (inner.identity.clone(), inner.options().server.clone()) else { return };
            if inner.remote_input().is_none() || peer.is_empty() || peer.len() > 64 {
                return;
            }
            let now = Instant::now();
            if relayed.opens.1.is_none_or(|at| now - at >= Duration::from_secs(1)) {
                relayed.opens = (0, Some(now));
            }
            relayed.opens.0 += 1;
            if relayed.opens.0 > MAX_OPENS_PER_SECOND || (relayed.peers.len() >= MAX_PEERS && !relayed.peers.contains_key(&peer)) {
                return;
            }
            let Some((pending, accept)) = Pending::accept(&open, &server.stream_id.simple().to_string(), &me) else { return };
            // Abrir de novo solta o canal antigo da mesma pessoa.
            if let Some(old) = relayed.peers.insert(peer.clone(), Peer { id: Uuid::new_v4(), state: State::Opening(Box::new(pending)), heard: now }) {
                forget(inner, old.id);
            }
            send(conn, &peer, &Frame::Accept(accept));
        }
        Frame::Confirm(confirm) => {
            let Some(Peer { id, state: State::Opening(pending), .. }) = relayed.peers.remove(&peer) else { return };
            let Some((channel, key)) = pending.confirm(&confirm) else { return };
            // Só quem este PC já conhece por aquela chave tem o nome e o cargo; os outros aparecem com o código da chave,
            // para conferir com a pessoa antes de liberar.
            let known = inner.options().remote_identity.as_ref().and_then(|find| find(&key));
            let (member, name) = match known {
                Some((member, name)) => (Some(member), name),
                None => {
                    let claimed = text::clean_name(Some(&confirm.name));
                    let claimed = if claimed.is_empty() { "Alguém".to_string() } else { claimed };
                    (None, format!("{claimed} (código {})", signer::fingerprint(&key)))
                }
            };
            relayed.peers.insert(peer, Peer { id, state: State::Open { channel: Box::new(channel), name, member, key }, heard: Instant::now() });
            drop(relayed);
            inner.emit(HostEvent::ViewersChanged);
        }
        Frame::Sealed { sequence, data } => {
            let Some(entry) = relayed.peers.get_mut(&peer) else { return };
            let State::Open { channel, name, member, key } = &mut entry.state else { return };
            let Some(message) = channel.open(sequence, &data).and_then(|plain| serde_json::from_slice::<ControlMessage>(&plain).ok()) else {
                log::warn(&format!("Controle remoto de {name} encerrado: quadro recusado."));
                let id = entry.id;
                relayed.peers.remove(&peer);
                drop(relayed);
                forget(inner, id);
                send(conn, &peer, &Frame::Close);
                return inner.emit(HostEvent::ViewersChanged);
            };
            entry.heard = Instant::now();
            let (id, member, name, key) = (entry.id, *member, name.clone(), key.clone());
            let Some(control) = inner.remote_input() else { return };
            match message {
                ControlMessage::Ping(ping) => {
                    let pong = ControlMessage::Pong(Pong { viewer_time_us: ping.viewer_time_us, host_time_us: 0 });
                    if let Some(frame) = seal(channel, &pong) {
                        send(conn, &peer, &frame);
                    }
                }
                ControlMessage::ControlRequest(ask) => {
                    if !control.may_request(member) {
                        if let Some(frame) = seal(channel, &grant_message(RemoteControlScope::NONE, Some(ControlGrant::NOTE_NOT_ALLOWED))) {
                            send(conn, &peer, &frame);
                        }
                        return;
                    }
                    drop(relayed);
                    inner.emit(HostEvent::ControlRequested(RemoteControlRequest {
                        viewer_id: id,
                        name,
                        scopes: RemoteControlScope(ask.requested_scope() as u8),
                        at: super::viewer::epoch_ms(),
                        address: None,
                        identity_verified: member.is_some(),
                        key: Some(key),
                    }));
                }
                ControlMessage::ControlClipboard(input) => {
                    if !control.scope_of(id).is_none()
                        && let Some(chunk) = b64::decode(&input.data)
                    {
                        control.clipboard(id, &chunk, super::tick_ms(), member);
                    }
                }
                ControlMessage::ControlInput(input) => {
                    if control.scope_of(id).is_none() {
                        return;
                    }
                    // O canal já garantiu quem mandou e a ordem: aqui vêm só os eventos.
                    let Some(events) = b64::decode(&input.data).and_then(|plain| event::try_read(&plain)) else { return };
                    control.apply(id, &events, super::tick_ms(), member);
                    if control.scope_of(id).is_none()
                        && let Some(frame) = seal(channel, &grant_message(RemoteControlScope::NONE, None))
                    {
                        send(conn, &peer, &frame);
                    }
                }
                _ => {}
            }
        }
        Frame::Close => {
            if let Some(old) = relayed.peers.remove(&peer) {
                drop(relayed);
                forget(inner, old.id);
                inner.emit(HostEvent::ViewersChanged);
            }
        }
        Frame::Accept(_) => {}
    }
}

/// Quem abriu o controle pelo servidor, para a janela de controle.
pub(crate) fn viewers(inner: &Inner) -> Vec<ViewerInfo> {
    let mut list: Vec<ViewerInfo> = lock(&inner.relayed)
        .peers
        .values()
        .filter_map(|peer| match &peer.state {
            State::Open { name, member, .. } => Some(ViewerInfo {
                id: peer.id,
                name: name.clone(),
                address: "pelo servidor".into(),
                state: ViewerState::Streaming,
                round_trip_ms: 0.0,
                loss_rate: 0.0,
                received_mbps: 0.0,
                latency_ms: 0.0,
                is_server: false,
                audience: 1,
                audience_names: Vec::new(),
                member: *member,
            }),
            State::Opening(_) => None,
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// O nome e o cargo de quem tem este número, se for alguém do servidor.
pub(crate) fn find(inner: &Inner, id: Uuid) -> Option<(String, Option<Uuid>)> {
    lock(&inner.relayed).peers.values().find_map(|peer| match &peer.state {
        State::Open { name, member, .. } if peer.id == id => Some((name.clone(), *member)),
        _ => None,
    })
}

/// Manda uma mensagem selada a quem tem este número, se for do controle pelo servidor.
pub(crate) fn send_to(inner: &Inner, id: Uuid, message: &ControlMessage) {
    let mut relayed = lock(&inner.relayed);
    let Some(conn) = relayed.conn.clone() else { return };
    for (number, peer) in relayed.peers.iter_mut() {
        if peer.id == id
            && let State::Open { channel, .. } = &mut peer.state
            && let Some(frame) = seal(channel, message)
        {
            send(&conn, number, &frame);
        }
    }
}

/// Conta a uma pessoa (ou a todas, sem número) o que está liberado para ela agora.
pub(crate) fn tell(inner: &Inner, id: Option<Uuid>, note: Option<&str>) {
    let control = inner.remote_input();
    let mut relayed = lock(&inner.relayed);
    let Some(conn) = relayed.conn.clone() else { return };
    for (number, peer) in relayed.peers.iter_mut() {
        if id.is_some_and(|id| id != peer.id) {
            continue;
        }
        let State::Open { channel, .. } = &mut peer.state else { continue };
        let scope = control.as_ref().map_or(RemoteControlScope::NONE, |c| c.scope_of(peer.id));
        if let Some(frame) = seal(channel, &grant_message(scope, note)) {
            send(&conn, number, &frame);
        }
    }
}

/// A conexão com o servidor caiu (ou a transmissão acabou): ninguém de lá continua controlando.
pub(crate) fn clear(inner: &Inner) {
    let peers = {
        let mut relayed = lock(&inner.relayed);
        relayed.conn = None;
        std::mem::take(&mut relayed.peers)
    };
    for peer in peers.values() {
        forget(inner, peer.id);
    }
    if !peers.is_empty() {
        inner.emit(HostEvent::ViewersChanged);
    }
}

/// Derruba quem parou de dar sinal. Roda enquanto a transmissão pelo servidor existir.
pub(crate) fn watch(inner: &Arc<Inner>) {
    while !inner.stopping.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(250));
        let (conn, silent) = {
            let mut relayed = lock(&inner.relayed);
            let now = Instant::now();
            let silent: Vec<String> = relayed
                .peers
                .iter()
                .filter(|(_, p)| now - p.heard > if matches!(p.state, State::Opening(_)) { OPENING } else { SILENCE })
                .map(|(number, _)| number.clone())
                .collect();
            let gone: Vec<(String, Uuid)> = silent.into_iter().filter_map(|n| relayed.peers.remove(&n).map(|p| (n, p.id))).collect();
            (relayed.conn.clone(), gone)
        };
        for (number, id) in &silent {
            forget(inner, *id);
            if let Some(conn) = &conn {
                send(conn, number, &Frame::Close);
            }
        }
        if !silent.is_empty() {
            inner.emit(HostEvent::ViewersChanged);
        }
    }
}
