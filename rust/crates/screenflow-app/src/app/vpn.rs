//! Os cartões do Tailscale e do Radmin VPN nas Configurações: o que se sabe agora, instalar e ligar (`TailscaleSetup` e
//! `RadminSetup`). Nada é instalado nem ligado sem a pessoa clicar.

use super::{App, Command};
use crate::pages::settings::VpnCard;
use crate::ui::toast::ToastKind;
use screenflow_net::tailscale::{self, TailscaleStatus};
use screenflow_net::local_networks::{LocalNetworkAddress, NetworkKind};
use screenflow_net::tailscale_cli;
use screenflow_settings::settings::ServerRole;
use screenflow_update::vendor::{Step, VendorError};
use screenflow_update::{SERVER_GUIDE_URL, radmin, tailscale as setup};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const NETWORKS_EVERY: Duration = Duration::from_secs(2);
const READ_EVERY: Duration = Duration::from_secs(5);
/// Depois de instalar, o serviço do Tailscale leva um pouco para responder.
const AFTER_INSTALL: Duration = Duration::from_secs(3);

/// Um trabalho em andamento.
pub(super) struct Busy {
    pub step: Step,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Vpn {
    installed: bool,
    status: Option<TailscaleStatus>,
    read_at: Option<Instant>,
    reading: bool,
    busy: Option<Busy>,
    pub networks: Vec<LocalNetworkAddress>,
    networks_at: Option<Instant>,
    /// O que ficou escrito da última tentativa.
    result: String,
}

impl Vpn {
    fn running(&self) -> bool {
        self.status.as_ref().is_some_and(TailscaleStatus::running)
    }

    fn needs_login(&self) -> bool {
        self.status.as_ref().is_some_and(TailscaleStatus::needs_login)
    }

    /// Como o Tailscale está; `adapter`: o endereço da placa dele, quando o programa não responde.
    fn describe(&self, adapter: Option<String>) -> String {
        if !self.installed {
            return "O Tailscale não está instalado neste PC. Ele junta os PCs numa rede só, até pela internet, sem abrir portas no roteador.".into();
        }
        let Some(status) = &self.status else {
            return match adapter {
                Some(address) => format!("Ligado: {address}."),
                None => "O Tailscale está instalado, mas não respondeu. Abra o Tailscale pelo ícone perto do relógio.".into(),
            };
        };
        if status.running() {
            let address = status.self_address.map(|address| address.to_string()).unwrap_or_default();
            let name = status.self_name.as_ref().map(|name| format!(" ({name})")).unwrap_or_default();
            let others = match status.peers.iter().filter(|peer| peer.online).count() {
                0 => "nenhum outro PC da rede ligado agora".to_owned(),
                1 => "1 PC da rede ligado".to_owned(),
                n => format!("{n} PCs da rede ligados"),
            };
            return format!("Ligado: {address}{name} · {others}.");
        }
        match status.backend_state.as_str() {
            _ if status.needs_login() => "O Tailscale está instalado, mas falta entrar na conta (a mesma conta ou rede dos outros PCs).",
            "Starting" => "O Tailscale está ligando…",
            _ => "O Tailscale está instalado, mas desligado.",
        }
        .into()
    }
}

impl App {
    /// Lê o estado do Tailscale de tempos em tempos (com a aba Servidor aberta) ou agora.
    pub(super) fn read_tailscale(&mut self, now: bool) {
        let fresh = self.vpn.read_at.is_some_and(|at| at.elapsed() < READ_EVERY);
        if !self.online || self.vpn.reading || (fresh && !now) {
            return;
        }
        self.vpn.reading = true;
        self.jobs.run(
            "estado do Tailscale",
            || (tailscale_cli::find().is_some(), tailscale_cli::status()),
            |app, _, (installed, status)| {
                app.vpn.reading = false;
                app.vpn.read_at = Some(Instant::now());
                app.vpn.installed = installed;
                app.vpn.status = status;
            },
        );
    }

    /// As redes ligadas e se o Radmin VPN está instalado, de tempos em tempos ou agora.
    pub(super) fn read_networks(&mut self, now: bool) {
        if now || self.vpn.networks_at.is_none_or(|at| at.elapsed() >= NETWORKS_EVERY) {
            self.vpn.networks_at = Some(Instant::now());
            self.vpn.networks = self.platform.networks();
            self.look_for_radmin();
        }
    }

    pub(super) fn network_on(&self, kind: NetworkKind) -> Option<&LocalNetworkAddress> {
        self.vpn.networks.iter().find(|n| n.is_up && n.kind == kind)
    }

    pub(super) fn has_radmin(&self) -> bool {
        self.transmit.vpn_installed
    }

    /// Pedido no instalador: instala, ou entra na conta se nunca entrou (desligado de propósito continua desligado).
    pub(super) fn request_tailscale(&mut self) {
        self.jobs.run("estado do Tailscale", || (tailscale_cli::find().is_some(), tailscale_cli::status()), |app, _, (installed, status)| {
            (app.vpn.installed, app.vpn.status) = (installed, status);
            app.vpn.read_at = Some(Instant::now());
            if !installed || app.vpn.needs_login() {
                app.tailscale_main();
            }
        });
    }

    pub(super) fn tailscale_card(&self) -> VpnCard {
        let vpn = &self.vpn;
        let adapter = self.network_on(NetworkKind::Tailscale).map(|n| n.address.to_string());
        let text = match &vpn.busy {
            Some(busy) => busy.step.text.clone(),
            None if vpn.read_at.is_none() && self.online => "Lendo o estado do Tailscale…".into(),
            None if !vpn.result.is_empty() && !vpn.running() => vpn.result.clone(),
            None => vpn.describe(adapter),
        };
        let main = if !vpn.installed {
            "Instalar o Tailscale"
        } else if vpn.needs_login() {
            "Entrar no Tailscale"
        } else {
            "Ligar o Tailscale"
        };
        VpnCard {
            text,
            main: (!vpn.running() || vpn.busy.is_some()).then_some(main),
            busy: vpn.busy.is_some(),
            progress: vpn.busy.as_ref().and_then(|busy| busy.step.progress),
            open: vpn.installed,
        }
    }

    pub(super) fn radmin_card(&self) -> VpnCard {
        let on = self.network_on(NetworkKind::Radmin).is_some();
        let installed = self.transmit.vpn_installed;
        let busy = self.transmit.vpn_status.as_ref();
        VpnCard {
            text: match busy {
                Some(step) => step.text.clone(),
                None if on => "Ligado. Ele só é usado quando o Tailscale não está ligado (ou para falar com quem só tem o Radmin VPN).".into(),
                None if installed => "Instalado, mas sem rede ativa. Abra o Radmin VPN e entre na mesma rede dos seus amigos.".into(),
                None => "Não está instalado. O ScreenFlow baixa do site oficial, confere a assinatura digital da Famatech e instala para você (o Windows vai pedir permissão).".into(),
            },
            main: Some(if installed { "Abrir o Radmin VPN" } else { "Instalar o Radmin VPN" }),
            busy: busy.is_some(),
            progress: busy.and_then(|step| step.progress),
            open: false,
        }
    }

    /// O botão principal do cartão: instala, entra na conta ou liga.
    pub(super) fn tailscale_main(&mut self) {
        if self.vpn.busy.is_some() || !self.online {
            return;
        }
        // O PC servidor fica na rede mesmo sem ninguém logado no Windows.
        let unattended = self.model.settings.draft.server_role == ServerRole::Host;
        let install = !self.vpn.installed;
        let cancel = Arc::new(AtomicBool::new(false));
        self.vpn.result.clear();
        self.vpn.busy = Some(Busy { step: Step::text(if install { "Procurando a versão mais nova do Tailscale…" } else { "Ligando o Tailscale…" }), cancel: cancel.clone() });
        let (post, version) = (self.jobs.post(), super::current_version());
        self.jobs.run(
            "Tailscale",
            move || {
                let mut step = |step: Step| {
                    post.send(move |app, _| {
                        if let Some(busy) = &mut app.vpn.busy {
                            busy.step = step;
                        }
                    });
                };
                if install {
                    setup::install(version, unattended, &cancel, &mut step).map_err(|error| (error, true))?;
                    std::thread::sleep(AFTER_INSTALL);
                    step(Step::text("Ligando o Tailscale…"));
                }
                if !tailscale_cli::status().is_some_and(|status| status.running()) {
                    setup::up(unattended, &cancel, &mut |url| {
                        step(Step::text("Entre na sua conta do Tailscale no navegador que abriu (a mesma conta, ou rede, dos outros PCs). O ScreenFlow espera você terminar…"));
                        post.send(move |app, _| app.open_link(&url));
                    })
                    .map_err(|error| (error, false))?;
                }
                Ok(())
            },
            |app, _, result: Result<(), (VendorError, bool)>| {
                app.vpn.busy = None;
                match result {
                    Ok(()) => {
                        app.read_networks(true);
                        let text = match app.network_on(NetworkKind::Tailscale) {
                            Some(network) => format!("Tailscale ligado: {}. Os outros PCs da mesma conta (ou rede) já alcançam este.", network.address),
                            None => "Tailscale ligado.".into(),
                        };
                        app.toasts.push(ToastKind::Success, text);
                    }
                    Err((VendorError::Cancelled, installing)) => {
                        app.vpn.result = if installing { "Instalação do Tailscale cancelada." } else { "Cancelado." }.into();
                    }
                    Err((VendorError::Failed(problem), installing)) => {
                        app.vpn.result = problem.clone();
                        let (label, command) = if installing { ("Abrir o site", Command::Open(tailscale::HOME_PAGE)) } else { ("Abrir o Tailscale", Command::OpenTailscale) };
                        app.toasts.push_with(ToastKind::Warning, problem, label, command);
                    }
                }
                app.read_tailscale(true);
                app.refresh_networks();
            },
        );
    }

    pub(super) fn cancel_vpn(&mut self, tailscale: bool) {
        if tailscale {
            if let Some(busy) = &self.vpn.busy {
                busy.cancel.store(true, Ordering::SeqCst);
            }
        } else {
            self.transmit.vpn_cancel.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn open_tailscale(&mut self) {
        let opened = setup::app().is_some_and(|program| self.platform.open(&program.to_string_lossy()).is_ok());
        if !opened {
            self.toasts.push(ToastKind::Info, "Abra o Tailscale pelo menu Iniciar.");
        }
    }

    pub(super) fn open_server_guide(&self) {
        self.open_link(SERVER_GUIDE_URL);
    }

    pub(super) fn look_for_radmin(&mut self) {
        self.transmit.vpn_installed = radmin::installed().is_some();
    }
}
