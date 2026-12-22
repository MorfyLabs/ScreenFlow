//! (1.5.0) A porta da sala (UDP 47802, a que o instalador já libera no firewall) dividida entre a sala da rede e os
//! servidores por rede do Radmin (porta de `Infrastructure/Room/RoomHub.cs` da 1.8.5). Uma porta só para tudo: cada pacote
//! lacrado vai para a sala cuja chave tem a mesma etiqueta, e o resto (os anúncios das transmissões, a sala aberta e a
//! sala privada) vai para a sala da rede. Um pacote de um servidor nunca chega a outro.

use crate::room::{Inner, bind};
use screenflow_room::log;
use screenflow_room::packet::{self, RoomPacketType};
use screenflow_room::private_room;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::Instant;

/// (1.7.0) Quem recebe os pacotes da descoberta de servidores públicos (anúncio, pedido ou convite), com uma cópia só sua.
/// Chega pela thread da porta: quem escuta confere tudo e limita o abuso antes de fazer qualquer coisa.
pub type PublicPacketSink = Arc<dyn Fn(Vec<u8>, SocketAddr) + Send + Sync>;

struct Attached {
    room: Weak<Inner>,
    space: bool,
}

#[derive(Default)]
struct Rooms {
    list: Vec<Attached>,
    default: Option<Weak<Inner>>,
}

pub struct RoomHub {
    port: u16,
    rooms: Mutex<Rooms>,
    socket: Mutex<Option<Arc<UdpSocket>>>,
    receiver: Mutex<Option<JoinHandle<()>>>,
    disposed: Arc<AtomicBool>,
    error: Mutex<Option<String>>,
    public_packet: Mutex<Option<PublicPacketSink>>,
    relay: Mutex<Option<Arc<HubRelay>>>,
    /// O servidor configurado na sala da rede, mesmo antes de ela entrar nele.
    server: Mutex<Option<SocketAddr>>,
}

/// O servidor ScreenFlow em que a sala da rede está agora e quem está nele com uma versão que entende o caminho: os
/// servidores criados também falam por ele, sempre lacrados com a chave de cada um (ele repassa sem conseguir ler).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HubRelay {
    pub server: SocketAddr,
    pub members: Vec<uuid::Uuid>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RoomHub {
    pub fn new(port: u16) -> Arc<RoomHub> {
        Arc::new(RoomHub {
            port,
            rooms: Mutex::new(Rooms::default()),
            socket: Mutex::new(None),
            receiver: Mutex::new(None),
            disposed: Arc::new(AtomicBool::new(false)),
            error: Mutex::new(None),
            public_packet: Mutex::new(None),
            relay: Mutex::new(None),
            server: Mutex::new(None),
        })
    }

    /// A porta aberta (a pedida, ou a que o sistema deu quando se pediu 0).
    pub fn port(&self) -> u16 {
        lock(&self.socket).as_ref().and_then(|s| s.local_addr().ok()).map_or(self.port, |a| a.port())
    }

    /// Por que a porta não abriu (nada quando abriu).
    pub fn error(&self) -> Option<String> {
        lock(&self.error).clone()
    }

    pub fn is_running(&self) -> bool {
        lock(&self.socket).is_some() && !self.disposed.load(Ordering::SeqCst)
    }

    /// Abre a porta (exclusiva; ou compartilhada, quando outro programa já está nela) e começa a receber.
    pub fn start(self: &Arc<Self>) {
        if lock(&self.socket).is_some() || self.disposed.load(Ordering::SeqCst) {
            return;
        }
        let port = self.port;
        let socket = match bind(port, true) {
            Ok(socket) => socket,
            Err(first) => match bind(port, false) {
                Ok(socket) => {
                    log::warn(&format!("Porta {port} da sala já estava em uso ({first}); abrindo compartilhada."));
                    socket
                }
                Err(error) => {
                    let text = format!("A porta {port} (UDP) está em uso por outro programa: a sala da rede e os servidores ficaram desligados.");
                    log::warn(&format!("{text} ({error})"));
                    *lock(&self.error) = Some(text);
                    return;
                }
            },
        };
        let socket = Arc::new(socket);
        *lock(&self.socket) = Some(socket.clone());
        // A thread só guarda uma referência fraca ao hub: largar o hub fecha a porta.
        let hub = Arc::downgrade(self);
        let disposed = self.disposed.clone();
        let receiver = std::thread::Builder::new()
            .name("ScreenFlow porta da sala".into())
            .spawn(move || receive_loop(&hub, &socket, &disposed));
        *lock(&self.receiver) = receiver.ok();
        log::info(&format!("Porta da sala aberta (UDP {}), dividida entre a sala da rede e os servidores.", self.port()));
    }

    /// (1.7.0) Quem recebe os pacotes da descoberta de servidores públicos.
    pub fn set_public_packet_handler(&self, sink: Option<PublicPacketSink>) {
        *lock(&self.public_packet) = sink;
    }

    /// (1.7.0) Manda um pacote aberto para todas as redes que a sala da rede usa (broadcast e quem já foi visto).
    pub fn broadcast_open(&self, packet: &[u8]) {
        let default = lock(&self.rooms).default.as_ref().and_then(Weak::upgrade);
        if let Some(room) = default {
            room.broadcast_open(packet);
        }
    }

    /// (1.7.0) Manda um pacote direto para um endereço (a resposta de um pedido).
    pub fn send_to(&self, packet: &[u8], target: SocketAddr) {
        self.send(packet, target);
    }

    pub(crate) fn relay(&self) -> Option<Arc<HubRelay>> {
        lock(&self.relay).clone()
    }

    pub(crate) fn server_address(&self) -> Option<SocketAddr> {
        *lock(&self.server)
    }

    pub(crate) fn set_server_address(&self, server: Option<SocketAddr>) {
        *lock(&self.server) = server;
    }

    pub(crate) fn set_relay(&self, relay: Option<HubRelay>) {
        let mut current = lock(&self.relay);
        if current.as_deref() != relay.as_ref() {
            *current = relay.map(Arc::new);
        }
    }

    /// A sala passa a receber os pacotes dela. A sala que não é servidor recebe o resto.
    pub(crate) fn attach(&self, room: &Arc<Inner>, space: bool) {
        let mut rooms = lock(&self.rooms);
        if rooms.list.iter().any(|a| std::ptr::eq(a.room.as_ptr(), Arc::as_ptr(room))) {
            return;
        }
        rooms.list.push(Attached { room: Arc::downgrade(room), space });
        if !space {
            rooms.default = Some(Arc::downgrade(room));
        }
    }

    pub(crate) fn detach(&self, room: &Inner) {
        let mut rooms = lock(&self.rooms);
        rooms.list.retain(|a| !std::ptr::eq(a.room.as_ptr(), room));
        if rooms.default.as_ref().is_some_and(|d| std::ptr::eq(d.as_ptr(), room)) {
            rooms.default = None;
            drop(rooms);
            self.set_relay(None);
            self.set_server_address(None);
        }
    }

    pub(crate) fn send(&self, data: &[u8], target: SocketAddr) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        let socket = lock(&self.socket).clone();
        if let Some(socket) = socket {
            let _ = socket.send_to(data, target);
        }
    }

    /// Para qual sala vai: lacrado, para a sala com a mesma etiqueta; o resto, para a sala da rede.
    pub(crate) fn dispatch(&self, data: &[u8], from: SocketAddr) {
        let ours = data.len() >= packet::HEADER_SIZE && data[0] == 0x53 && data[1] == 0x52;
        if ours && (RoomPacketType::PublicServerAd as u8..=RoomPacketType::PublicServerInvite as u8).contains(&data[3]) {
            let sink = lock(&self.public_packet).clone();
            if let Some(sink) = sink {
                sink(data.to_vec(), from);
            }
            return;
        }
        let (rooms, default) = {
            let rooms = lock(&self.rooms);
            let list: Vec<(Weak<Inner>, bool)> = rooms.list.iter().map(|a| (a.room.clone(), a.space)).collect();
            (list, rooms.default.clone())
        };
        if ours
            && data[3] == RoomPacketType::Sealed as u8
            && let Some((tag, _)) = private_room::read_prefix(data)
        {
            let now = Instant::now();
            for (room, _) in &rooms {
                let Some(room) = room.upgrade() else { continue };
                if !room.keys_match(&tag, now) {
                    continue;
                }
                room.deliver(data, from);
                return;
            }
        }
        if let Some(room) = default.as_ref().and_then(Weak::upgrade) {
            room.deliver(data, from);
        }
    }

    /// Fecha a porta (as salas presas a ela param de receber e de mandar).
    pub fn dispose(&self) {
        if self.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        let receiver = lock(&self.receiver).take();
        if let Some(receiver) = receiver
            && receiver.thread().id() != std::thread::current().id()
        {
            let _ = receiver.join();
        }
        lock(&self.socket).take();
    }
}

impl Drop for RoomHub {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn receive_loop(hub: &Weak<RoomHub>, socket: &UdpSocket, disposed: &AtomicBool) {
    let mut buffer = [0u8; 2048];
    while !disposed.load(Ordering::SeqCst) {
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(_) => continue,
        };
        if length == 0 {
            continue;
        }
        let Some(hub) = hub.upgrade() else { break };
        hub.dispatch(&buffer[..length], from);
    }
}
