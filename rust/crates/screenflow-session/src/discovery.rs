//! Descoberta na rede (`DiscoveryService.cs`): quem transmite anuncia por broadcast UDP a cada segundo (e direto para os PCs
//! da sala no Tailscale, que não repassa broadcast); quem assiste escuta e guarda quem foi visto nos últimos 5 s.

use screenflow_net::local_networks;
use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_room::log;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// No máximo tantos PCs recebem o anúncio direto (além do broadcast).
pub const MAX_DIRECT_TARGETS: usize = 64;

pub type Snapshot = Arc<dyn Fn() -> DiscoveryAnnouncement + Send + Sync>;
pub type DirectTargets = Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>;

/// Quem transmite: anuncia a cada segundo até ser solto.
pub struct DiscoveryAnnouncer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DiscoveryAnnouncer {
    /// `direct_targets` (1.4.1): PCs que recebem o anúncio direto. Só valem os do Tailscale, e só com a transmissão no
    /// Tailscale (o anúncio diz o endereço da rede escolhida).
    pub fn start(bind: IpAddr, broadcast: IpAddr, port: u16, snapshot: Snapshot, direct_targets: Option<DirectTargets>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("ScreenFlow anúncio".into())
            .spawn(move || announce(bind, broadcast, port, &snapshot, direct_targets.as_ref(), &flag))
            .ok();
        Self { stop, thread }
    }
}

impl Drop for DiscoveryAnnouncer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn announce(bind: IpAddr, broadcast: IpAddr, port: u16, snapshot: &Snapshot, direct: Option<&DirectTargets>, stop: &AtomicBool) {
    let socket = match UdpSocket::bind(SocketAddr::new(bind, 0)).and_then(|s| s.set_broadcast(true).map(|_| s)) {
        Ok(socket) => socket,
        Err(error) => {
            log::debug(&format!("Anúncio de descoberta falhou: {error}"));
            return;
        }
    };
    let broadcasts = [SocketAddr::new(broadcast, port), SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port)];
    let mut targets: Vec<SocketAddr> = Vec::new();
    let mut targets_at: Option<Instant> = None;
    while !stop.load(Ordering::SeqCst) {
        let payload = snapshot().to_bytes();
        for target in broadcasts {
            if let Err(error) = socket.send_to(&payload, target) {
                log::debug(&format!("Anúncio de descoberta falhou: {error}"));
            }
        }
        if let Some(direct) = direct {
            if targets_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(5)) {
                targets_at = Some(Instant::now());
                targets = direct_targets(bind, port, direct);
            }
            for target in &targets {
                let _ = socket.send_to(&payload, target);
            }
        }
        // Em passos curtos, para parar logo.
        for _ in 0..10 {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Os PCs da sala no Tailscale, quando a transmissão está no Tailscale.
pub fn direct_targets(bind: IpAddr, port: u16, direct: &DirectTargets) -> Vec<SocketAddr> {
    if !local_networks::is_tailscale(bind) {
        return Vec::new();
    }
    let mut list: Vec<IpAddr> = Vec::new();
    for address in direct() {
        if local_networks::is_tailscale(address) && address != bind && !list.contains(&address) {
            list.push(address);
            if list.len() == MAX_DIRECT_TARGETS {
                break;
            }
        }
    }
    list.into_iter().map(|a| SocketAddr::new(a, port)).collect()
}

/// Uma transmissão vista na rede.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredHost {
    pub announcement: DiscoveryAnnouncement,
    pub source: IpAddr,
    pub last_seen: SystemTime,
    /// (1.6.0) O id na sala de quem transmite (quando veio pela presença).
    pub person: Option<uuid::Uuid>,
    /// (1.6.0) A etiqueta do servidor por onde a transmissão apareceu.
    pub space: Option<String>,
}

impl DiscoveredHost {
    pub fn display(&self) -> String {
        let a = &self.announcement;
        format!("{} · {}{}", a.host_name, a.address, if a.pin_required { " · PIN" } else { "" })
    }
}

/// Quem assiste: escuta os anúncios.
pub struct DiscoveryListener {
    hosts: Arc<Mutex<HashMap<String, DiscoveredHost>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub const STALE_AFTER: Duration = Duration::from_secs(5);

impl DiscoveryListener {
    /// Escuta em `port` (com reuso do endereço: outro app ScreenFlow no mesmo PC também escuta). `changed` é chamado
    /// quando aparece ou some alguém.
    pub fn start(port: u16, changed: Arc<dyn Fn() + Send + Sync>) -> Self {
        let hosts = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = match bind_listener(port) {
            Ok(socket) => {
                let (hosts, stop) = (hosts.clone(), stop.clone());
                std::thread::Builder::new().name("ScreenFlow descoberta".into()).spawn(move || listen(&socket, &hosts, &stop, &*changed)).ok()
            }
            Err(error) => {
                log::warn(&format!("Descoberta indisponível na porta {port}: {error}"));
                None
            }
        };
        Self { hosts, stop, thread }
    }

    /// Quem foi visto nos últimos 5 s, por nome.
    pub fn hosts(&self) -> Vec<DiscoveredHost> {
        let mut hosts = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut hosts, SystemTime::now());
        let mut list: Vec<DiscoveredHost> = hosts.values().cloned().collect();
        list.sort_by(|a, b| a.announcement.host_name.cmp(&b.announcement.host_name));
        list
    }
}

impl Drop for DiscoveryListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn bind_listener(port: u16) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    socket.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    Ok(socket)
}

/// Tira quem não é visto há mais de 5 s. Verdadeiro se tirou alguém.
pub fn prune(hosts: &mut HashMap<String, DiscoveredHost>, now: SystemTime) -> bool {
    let before = hosts.len();
    hosts.retain(|_, h| now.duration_since(h.last_seen).map_or(true, |age| age <= STALE_AFTER));
    hosts.len() != before
}

/// Guarda um anúncio. Verdadeiro se é uma transmissão nova.
pub fn record(hosts: &mut HashMap<String, DiscoveredHost>, data: &[u8], source: IpAddr, now: SystemTime) -> bool {
    let Some(announcement) = DiscoveryAnnouncement::parse(data) else { return false };
    let key = announcement.address.clone();
    let new = !hosts.contains_key(&key);
    hosts.insert(key, DiscoveredHost { announcement, source, last_seen: now, person: None, space: None });
    new
}

fn listen(socket: &UdpSocket, hosts: &Mutex<HashMap<String, DiscoveredHost>>, stop: &AtomicBool, changed: &(dyn Fn() + Send + Sync)) {
    let mut buffer = [0u8; 4096];
    let mut pruned_at = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        if let Ok((length, from)) = socket.recv_from(&mut buffer) {
            let new = record(&mut hosts.lock().unwrap_or_else(|e| e.into_inner()), &buffer[..length], from.ip(), SystemTime::now());
            if new {
                changed();
            }
        }
        if pruned_at.elapsed() >= Duration::from_secs(2) {
            pruned_at = Instant::now();
            if prune(&mut hosts.lock().unwrap_or_else(|e| e.into_inner()), SystemTime::now()) {
                changed();
            }
        }
    }
}
