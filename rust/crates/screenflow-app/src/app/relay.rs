//! O servidor ScreenFlow em uso (`ServerService.cs`): acha o endereço de quem entra num servidor, ou roda o servidor dentro
//! do ScreenFlow quando este PC é o servidor, e leva a sala da rede para ele.

use super::App;
use egui::Context;
use screenflow_net::firewall::{DEFAULT_SERVER_CONTROL_PORT, DEFAULT_SERVER_ROOM_PORT};
use screenflow_net::local_networks;
use screenflow_netroom::RoomServerState;
use screenflow_room::log;
use screenflow_server::options::ServerOptions;
use screenflow_server::server::ScreenFlowServer;
use screenflow_settings::settings::{AppSettings, ServerRole};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Quanto espera o nome do servidor virar um endereço, e quando tenta de novo.
const RESOLVE_WAIT: Duration = Duration::from_secs(8);
const RETRY: Duration = Duration::from_secs(20);
/// A sala do servidor fica duas portas acima do controle.
const ROOM_PORT_OFFSET: i32 = DEFAULT_SERVER_ROOM_PORT - DEFAULT_SERVER_CONTROL_PORT;

/// O que nas configurações muda o servidor.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Wanted {
    role: ServerRole,
    address: Option<String>,
    password: Option<String>,
    hosted_name: Option<String>,
    hosted_password: Option<String>,
}

impl Wanted {
    fn of(settings: &AppSettings) -> Self {
        Self {
            role: settings.server_role,
            address: settings.server_address.clone(),
            password: settings.server_password.clone(),
            hosted_name: settings.hosted_server_name.clone(),
            hosted_password: settings.hosted_server_password.clone(),
        }
    }
}

/// O servidor em uso.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub host: String,
    pub port: u16,
    pub password: Option<String>,
    pub this_pc: bool,
}

impl Target {
    pub(super) fn label(&self) -> &str {
        if self.this_pc { "este PC" } else { &self.host }
    }
}

/// O servidor deste PC, com o nome e a senha com que abriu.
struct Hosted {
    server: ScreenFlowServer,
    name: Option<String>,
    password: Option<String>,
}

type Slot = Arc<Mutex<Option<Hosted>>>;

#[derive(Default)]
pub(super) struct Relay {
    applied: Option<Wanted>,
    /// O número da última troca: a resposta de uma anterior não conta.
    turn: Arc<AtomicU64>,
    target: Option<Target>,
    problem: Option<String>,
    /// Quem abre e fecha o servidor deste PC segura isto o tempo todo: um novo só abre com as portas do antigo já livres.
    hosted: Slot,
    hosting: bool,
    retry_at: Option<Instant>,
    /// As portas do servidor no firewall já foram conferidas nesta vez que o app abriu.
    firewall_asked: bool,
}

impl Relay {
    pub(super) fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// O servidor está rodando dentro deste ScreenFlow.
    pub(super) fn hosting(&self) -> bool {
        self.hosting
    }

    /// Quem está no servidor deste PC e o que passa por ele (vazio enquanto ele abre ou fecha).
    pub(super) fn describe(&self) -> Option<String> {
        self.hosted.try_lock().ok()?.as_ref().map(|hosted| hosted.server.describe())
    }
}

fn stop(slot: &mut Option<Hosted>) {
    if let Some(hosted) = slot.take() {
        hosted.server.stop();
    }
}

/// Abre o servidor deste PC (o antigo fecha antes). Devolve se ele ficou rodando aqui e o problema, se houve.
fn host(slot: &Slot, turn: (&AtomicU64, u64), wanted: &Wanted, machine: &str, data: &Path) -> Option<(bool, Option<String>)> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if turn.0.load(Ordering::SeqCst) != turn.1 {
        return None;
    }
    if slot.as_ref().is_some_and(|open| open.name == wanted.hosted_name && open.password == wanted.hosted_password) {
        return Some((true, None));
    }
    stop(&mut slot);
    let options = ServerOptions {
        name: wanted.hosted_name.clone().unwrap_or_else(|| machine.to_owned()),
        password: wanted.hosted_password.clone(),
        data_directory: Some(data.join("servidor")),
        ..ServerOptions::new(machine)
    };
    let server = ScreenFlowServer::new(options);
    match server.start() {
        Ok(()) => {
            *slot = Some(Hosted { server, name: wanted.hosted_name.clone(), password: wanted.hosted_password.clone() });
            Some((true, None))
        }
        Err(error) if matches!(error.kind(), io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied) => {
            // Outro servidor já está aberto neste PC (o programa do servidor, por exemplo): o app entra nele.
            let ports = format!("{DEFAULT_SERVER_CONTROL_PORT} a {DEFAULT_SERVER_ROOM_PORT}");
            log::warn(&format!("Servidor deste PC: as portas {ports} já estão em uso."));
            Some((false, Some(format!("As portas {ports} deste PC já estão em uso (o programa do servidor já está aberto aqui?). O ScreenFlow entra no servidor que já está aberto."))))
        }
        Err(error) => {
            log::error(&format!("Servidor deste PC não abriu: {error}"));
            Some((false, Some(format!("O servidor deste PC não abriu: {error}"))))
        }
    }
}

/// O endereço de um nome (ou de um IP), sem esperar mais que [`RESOLVE_WAIT`].
fn resolve(host: &str) -> Option<IpAddr> {
    if let Ok(address) = host.parse() {
        return Some(address);
    }
    let (sender, found) = channel();
    let name = host.to_owned();
    std::thread::spawn(move || {
        let addresses: Vec<IpAddr> = (name.as_str(), 0).to_socket_addrs().map(|list| list.map(|a| a.ip()).collect()).unwrap_or_default();
        let _ = sender.send(addresses.iter().find(|a| a.is_ipv4()).copied());
    });
    found.recv_timeout(RESOLVE_WAIT).ok().flatten()
}

fn port(control: i32) -> u16 {
    control.clamp(1, 65535) as u16
}

impl App {
    /// Segue o que está nas configurações (não faz nada se o servidor não mudou nelas).
    pub(super) fn update_relay(&mut self) {
        let wanted = Wanted::of(&self.store.current);
        if !self.online || self.relay.applied.as_ref() == Some(&wanted) {
            return;
        }
        self.relay.applied = Some(wanted.clone());
        let turn = self.relay.turn.fetch_add(1, Ordering::SeqCst) + 1;
        self.relay.retry_at = None;
        match wanted.role {
            ServerRole::Host => self.host_here(wanted, turn),
            ServerRole::Join => {
                self.stop_hosting();
                match self.store.current.server_endpoint() {
                    Some((host, port)) => self.find_server(host, port, turn),
                    None => {
                        let problem = match &wanted.address {
                            None => "Coloque o endereço do servidor em Configurações › Servidor.".into(),
                            Some(address) => format!(
                                "O endereço \"{address}\" não parece um endereço de servidor. Use o IP (100.x do Tailscale ou 26.x do Radmin) ou o nome do PC no Tailscale."
                            ),
                        };
                        self.set_target(None, None, Some(problem));
                    }
                }
            }
            ServerRole::None => {
                self.stop_hosting();
                self.set_target(None, None, None);
            }
        }
    }

    /// Procura o servidor de novo agora.
    pub(super) fn retry_relay(&mut self) {
        self.relay.applied = None;
        self.update_relay();
    }

    fn stop_hosting(&mut self) {
        self.relay.hosting = false;
        let slot = self.relay.hosted.clone();
        self.jobs.run("fechar o servidor deste PC", move || stop(&mut slot.lock().unwrap_or_else(PoisonError::into_inner)), |_, _, ()| {});
    }

    fn host_here(&mut self, wanted: Wanted, turn: u64) {
        let (slot, current) = (self.relay.hosted.clone(), self.relay.turn.clone());
        let (name, data) = (self.store.current.device_name.clone(), self.data.clone());
        let password = wanted.hosted_password.clone();
        self.jobs.run(
            "servidor deste PC",
            move || host(&slot, (&current, turn), &wanted, &name, &data),
            move |app, _, opened| {
                let Some((running, problem)) = opened.filter(|_| app.relay.turn.load(Ordering::SeqCst) == turn) else { return };
                app.relay.hosting = running;
                let target = Target { host: Ipv4Addr::LOCALHOST.to_string(), port: port(DEFAULT_SERVER_CONTROL_PORT), password, this_pc: true };
                app.set_target(Some(target), Some(Ipv4Addr::LOCALHOST.into()), problem);
                if running {
                    app.open_server_ports();
                }
            },
        );
    }

    fn find_server(&mut self, host: String, control: i32, turn: u64) {
        let password = self.store.current.server_password.clone();
        let name = host.clone();
        self.jobs.run(
            "procurar o servidor",
            move || resolve(&name),
            move |app, _, address| {
                if app.relay.turn.load(Ordering::SeqCst) != turn {
                    return;
                }
                match address {
                    Some(address) => {
                        log::info(&format!("Servidor: {host} é {address} (porta {control})."));
                        app.set_target(Some(Target { host, port: port(control), password, this_pc: false }), Some(address), None);
                    }
                    None => {
                        let problem = format!("Não achei o servidor {host}. Confira o endereço e se o Tailscale (ou o Radmin VPN) está ligado. Tentando de novo…");
                        app.set_target(None, None, Some(problem));
                        app.relay.retry_at = Some(Instant::now() + RETRY);
                    }
                }
            },
        );
    }

    fn set_target(&mut self, target: Option<Target>, address: Option<IpAddr>, problem: Option<String>) {
        let room = target.as_ref().zip(address).map(|(target, address)| SocketAddr::new(address, port(i32::from(target.port) + ROOM_PORT_OFFSET)));
        let password = target.as_ref().and_then(|target| target.password.clone());
        self.relay.target = target;
        self.relay.problem = problem;
        self.rooms.use_server(&self.store.current, room, password.as_deref());
    }

    /// As portas do servidor só abrem no firewall quando ele liga. Se faltarem, o Windows pede permissão no máximo uma vez
    /// por vez que o app abre.
    fn open_server_ports(&mut self) {
        let Some(tools) = self.platform.firewall().filter(|_| !self.relay.firewall_asked) else { return };
        self.relay.firewall_asked = true;
        let rules = super::diagnostics::firewall_rules(&self.store.current);
        self.jobs.run(
            "portas do servidor",
            move || {
                let server = screenflow_net::firewall::default_server();
                if (tools.exist)(&server) && !(tools.legacy)() {
                    return;
                }
                log::info("Servidor deste PC: liberando as portas do servidor no firewall.");
                (tools.create)(&rules, Some(&server));
            },
            |app, _, ()| app.check_firewall(),
        );
    }

    /// A cada volta: tenta achar de novo o servidor que não foi achado.
    pub(super) fn sync_relay(&mut self, ctx: &Context) {
        let Some(at) = self.relay.retry_at else { return };
        let now = Instant::now();
        if now >= at {
            self.retry_relay();
        } else {
            ctx.request_repaint_after(at - now);
        }
    }

    pub(super) fn close_relay(&mut self) {
        self.relay.turn.fetch_add(1, Ordering::SeqCst);
        stop(&mut self.relay.hosted.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Onde e com que senha entrar no servidor em uso, para assistir por ele.
    pub(super) fn server_access(&self) -> Option<(String, i32, Option<String>)> {
        if let Some(target) = self.relay.target() {
            return Some((target.host.clone(), i32::from(target.port), target.password.clone()));
        }
        let settings = &self.store.current;
        match settings.server_role {
            ServerRole::None => None,
            ServerRole::Host => Some((Ipv4Addr::LOCALHOST.to_string(), DEFAULT_SERVER_CONTROL_PORT, settings.hosted_server_password.clone())),
            ServerRole::Join => settings.server_endpoint().map(|(host, port)| (host, port, settings.server_password.clone())),
        }
    }

    /// "Como está": o texto e a cor da bolinha. `chosen` é o que está marcado na tela, ainda sem salvar.
    pub(super) fn relay_text(&self, chosen: ServerRole) -> (String, &'static str) {
        let (mut text, color) = if self.store.current.server_role == ServerRole::None {
            ("Sem servidor: a sala e as transmissões vão direto de um PC para o outro.".to_owned(), "TextSubtle")
        } else if let Some(target) = self.relay.target() {
            let status = self.rooms.server_status();
            let color = match status.as_ref().map(|status| status.state) {
                Some(RoomServerState::Connected) => "Accent",
                Some(RoomServerState::NeedsPassword | RoomServerState::WrongPassword) => "Danger",
                _ => "Amber",
            };
            let mut text = status.map_or_else(|| format!("Conectando ao servidor {}…", target.label()), |status| status.text);
            if let Some(problem) = self.relay.problem() {
                text = format!("{text}\n{problem}");
            }
            (text, color)
        } else {
            match self.relay.problem() {
                Some(problem) => (problem.to_owned(), "Danger"),
                None => ("Procurando o servidor…".to_owned(), "Amber"),
            }
        };
        if chosen != self.store.current.server_role {
            text.push_str("\nA escolha nova vale quando você salvar.");
        }
        (text, color)
    }

    /// Os endereços em que os outros PCs alcançam este (Tailscale e Radmin VPN primeiro).
    pub(super) fn reachable_networks(&self) -> Vec<local_networks::LocalNetworkAddress> {
        self.vpn.networks.iter().filter(|network| network.is_up && network.kind != local_networks::NetworkKind::Other).cloned().collect()
    }
}
