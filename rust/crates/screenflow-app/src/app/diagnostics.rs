//! O que as Configurações sabem deste PC: a detecção do hardware, a configuração automática, o firewall e o texto do
//! diagnóstico (`AppServices.cs` e o começo de `MainWindow.xaml.cs`).

use super::{App, Command};
use crate::pages::settings::{EncoderChoice, Nav, auto_result};
use crate::studio::Studio;
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::quality::codec_label;
use screenflow_net::firewall::{self, FirewallRule};
use screenflow_net::local_networks::{self, NetworkKind};
use screenflow_room::log;
use screenflow_room::notifications::{NotificationKind, NotificationRecord};
use screenflow_settings::auto_config::{self, AutoConfigResult, HardwareProfile, NetworkProfile};
use screenflow_settings::settings::AppSettings;
use screenflow_settings::startup::StartupOptions;
use screenflow_update::radmin;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const FIREWALL_NOTICE: &str = "firewall";

#[derive(Default)]
pub(super) struct Diagnostics {
    /// As portas do ScreenFlow estão liberadas (nada: ainda não conferido).
    pub firewall: Option<bool>,
    firewall_busy: bool,
    configuring: bool,
    /// "Pronto: …" ou o problema da última configuração automática.
    configured: String,
    text: String,
    writing: bool,
}

/// As regras das portas das configurações.
pub(super) fn firewall_rules(settings: &AppSettings) -> Vec<FirewallRule> {
    firewall::app(settings.media_port, settings.control_port, settings.discovery_port, settings.file_port)
}

/// O que precisa ser lido na thread da tela para o diagnóstico.
struct Facts {
    settings: AppSettings,
    logs: PathBuf,
    monitors: Vec<String>,
    capture: &'static str,
    firewall: Option<crate::platform::FirewallTools>,
}

fn number(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded:.1}").replace('.', ",") }
}

fn network_profile(settings: &AppSettings) -> NetworkProfile {
    let radmin = local_networks::list().into_iter().find(|n| n.is_up && n.kind == NetworkKind::Radmin);
    NetworkProfile {
        radmin_address: radmin.map(|n| n.address.to_string()),
        link_speed_mbps: 0,
        measured_mbps: (settings.upload_mbps > 0.0).then_some(settings.upload_mbps),
    }
}

/// "1080p a 60 FPS em H.264 (h264_nvenc)".
fn summary(result: &AutoConfigResult) -> String {
    format!("{} a {} FPS em {} ({})", result.resolution.label, result.fps, codec_label(result.codec), result.encoder)
}

fn list(items: impl Iterator<Item = String>, empty: &str) -> String {
    let items: Vec<String> = items.collect();
    if items.is_empty() { empty.to_owned() } else { items.join(", ") }
}

/// O texto para mandar a quem está ajudando, com o mesmo formato da 1.8.5.
fn write(facts: &Facts, hardware: &HardwareProfile, cameras: Vec<String>) -> String {
    let (s, mut t) = (&facts.settings, String::new());
    let now = chrono::Local::now().format("%d/%m/%Y %H:%M:%S");
    let _ = writeln!(t, "ScreenFlow {}: diagnóstico gerado em {now}", super::current_version().display());
    let _ = writeln!(t, "Sistema: {}\n\nREDE", hardware.os_version);
    let adapters = local_networks::adapters();
    let is_radmin = |a: &&local_networks::AdapterAddress| local_networks::kind_of(a) == NetworkKind::Radmin;
    let _ = match adapters.iter().find(is_radmin) {
        Some(a) => writeln!(t, "  Radmin VPN: {} (máscara {})", a.address, a.mask.map_or_else(|| "desconhecida".into(), |mask| mask.to_string())),
        None if radmin::installed().is_some() => writeln!(t, "  Radmin VPN instalado, mas sem IP 26.x ativo (entre numa rede no Radmin)."),
        None => writeln!(t, "  Radmin VPN não encontrado."),
    };
    for a in &adapters {
        let _ = writeln!(t, "  {} {}: {}{}", if a.is_up { "●" } else { "○" }, a.adapter, a.address, if is_radmin(&a) { " [Radmin]" } else { "" });
    }
    let _ = writeln!(t, "  Portas: mídia UDP {}, controle TCP {}, descoberta UDP {}, arquivos TCP {}", s.media_port, s.control_port, s.discovery_port, s.file_port);
    if let Some(tools) = facts.firewall {
        let _ = writeln!(t, "  Firewall: {}", if (tools.exist)(&firewall_rules(s)) { "regras criadas" } else { "regras NÃO encontradas" });
    }
    let upload = if s.upload_mbps > 0.0 { format!("{:.0} Mbps", s.upload_mbps) } else { "ainda não medido (use 'Testar banda' com alguém conectado)".into() };
    let _ = writeln!(t, "  Upload medido: {upload}\n\nHARDWARE");
    if hardware.gpus.is_empty() {
        let _ = writeln!(t, "  GPU: nenhuma placa de vídeo encontrada pelo DXGI nem no Gerenciador de Dispositivos.");
    }
    let main = hardware.main_gpu();
    for gpu in &hardware.gpus {
        let driver = gpu.driver.as_ref().map(|d| format!(", driver {d}")).unwrap_or_default();
        let chosen = if main.is_some_and(|main| std::ptr::eq(main, gpu)) { " [principal]" } else { "" };
        let problem = gpu.problem.as_ref().map(|p| format!(" · PROBLEMA: {p}")).unwrap_or_default();
        let _ = writeln!(t, "  GPU: {} ({:?}, {} MB{driver}){chosen}{problem}", gpu.name, gpu.vendor, gpu.dedicated_video_memory_mb);
    }
    let memory = format!("{:.1}", hardware.memory_mb as f64 / 1024.0).replace('.', ",");
    let _ = writeln!(t, "  CPU: {} núcleos lógicos · RAM: {memory} GB", hardware.cpu_cores);
    for monitor in &facts.monitors {
        let _ = writeln!(t, "  {monitor}");
    }
    let _ = writeln!(t, "  Câmeras: {}\n", list(cameras.into_iter(), "nenhuma"));
    let ffmpeg = match screenflow_ffmpeg::ensure_loaded() {
        Ok(_) => screenflow_ffmpeg::version(),
        Err(error) => format!("não carregado: {error}"),
    };
    let _ = writeln!(t, "CODECS (FFmpeg {ffmpeg})\n  Encoders disponíveis: {}", list(hardware.encoders.iter().map(|e| e.label()), "nenhum"));
    for (name, messages) in &hardware.encoder_failures {
        let why = if messages.is_empty() { "o FFmpeg não disse o motivo.".into() } else { messages.iter().take(4).cloned().collect::<Vec<_>>().join(" | ") };
        let _ = writeln!(t, "  {name} não abriu: {why}");
    }
    if let Some(hint) = hardware.main_gpu_encoder_hint() {
        let _ = writeln!(t, "  • Placa principal sem encoder: {hint}.");
    }
    let _ = writeln!(t, "  Decoders por hardware (D3D11): {}", list(hardware.hardware_decoders.iter().map(|c| codec_label(*c).to_string()), "nenhum"));
    let _ = writeln!(t, "  Captura: {}", facts.capture);
    let _ = writeln!(t, "  Player: {}\n", if s.gpu_video_renderer { "vídeo direto na GPU (D3D11)" } else { "pela CPU" });
    let best = auto_config::recommend(hardware, &network_profile(s));
    let _ = writeln!(
        t,
        "PERFIL RECOMENDADO\n  {} · {} FPS · {} ({}) · {} Mbps",
        best.resolution.label,
        best.fps,
        codec_label(best.codec),
        best.encoder,
        number(f64::from(best.bitrate_kbps) / 1000.0)
    );
    for note in &best.notes {
        let _ = writeln!(t, "  • {note}");
    }
    let _ = writeln!(t, "\nLogs: {}", facts.logs.display());
    t
}

/// Detecta e escolhe. Sem nenhum encoder não há o que configurar.
fn detect(studio: &dyn Studio, refresh: bool, settings: &AppSettings) -> Result<(HardwareProfile, AutoConfigResult), String> {
    let hardware = studio.hardware(refresh);
    if hardware.encoders.is_empty() {
        return Err("nenhum encoder de vídeo foi encontrado. Confira se a pasta 'ffmpeg' está junto do ScreenFlow.exe.".into());
    }
    let result = auto_config::recommend(&hardware, &network_profile(settings));
    Ok((hardware, result))
}

impl App {
    /// O que acontece uma vez, quando o app abre (depois das salas).
    pub(super) fn start_setup(&mut self, startup: StartupOptions) {
        if let Some(copy) = self.store.recovered_copy.clone() {
            let text = format!("As configurações não abriram e voltaram ao padrão. O arquivo antigo foi guardado em {}.", copy.display());
            self.toasts.push(ToastKind::Warning, text);
        }
        if !self.online {
            return;
        }
        self.update_relay();
        self.check_firewall();
        if self.store.current.auto_configured {
            self.load_encoders();
        } else {
            self.configure(false);
        }
        self.installer_requests(&startup);
    }

    /// O que foi marcado no instalador: o modo do servidor já está nas configurações; aqui ficam as VPNs, com o andamento
    /// em Configurações › Servidor.
    fn installer_requests(&mut self, startup: &StartupOptions) {
        if startup.role.is_some() || startup.install_tailscale {
            self.open_settings(Nav::Server);
        }
        self.look_for_radmin();
        if startup.install_tailscale {
            self.request_tailscale();
        }
        if startup.install_radmin && !self.has_radmin() {
            self.open_radmin();
        }
    }

    // ───────────────────────── Configuração automática ─────────────────────────

    /// "Detectar e configurar de novo".
    pub(super) fn auto_configure(&mut self) {
        self.configure(true);
    }

    fn configure(&mut self, asked: bool) {
        let Some(studio) = self.platform.studio().filter(|_| !self.setup.configuring) else { return };
        self.setup.configuring = true;
        self.setup.configured = "Detectando GPU, codecs, monitor e rede…".into();
        let settings = self.store.current.clone();
        self.jobs.run("configuração automática", move || detect(&*studio, asked, &settings), move |app, _, result| {
            app.setup.configuring = false;
            match result {
                Ok((hardware, result)) => {
                    app.show_encoders(&hardware);
                    app.configured(&result, asked);
                }
                Err(problem) => {
                    log::error(&format!("Configuração automática falhou: {problem}"));
                    app.setup.configured = format!("Não foi possível configurar automaticamente: {problem}");
                    if !asked {
                        app.toasts.push(ToastKind::Warning, format!("A configuração automática falhou: {problem}"));
                    }
                }
            }
        });
    }

    fn configured(&mut self, result: &AutoConfigResult, asked: bool) {
        auto_config::apply(result, &mut self.store.current);
        self.save("a configuração automática");
        log::info(&format!("Configuração automática: {} {} FPS {} {} kbps", result.resolution.label, result.fps, result.encoder, result.bitrate_kbps));
        // As escolhas novas aparecem no rascunho aberto; o resto que a pessoa mexeu continua como estava.
        let (view, saved) = (&mut self.model.settings, &self.store.current);
        view.draft.resolution = saved.resolution.clone();
        view.draft.fps = saved.fps;
        view.draft.preferred_encoder = saved.preferred_encoder.clone();
        view.draft.bitrate_kbps = saved.bitrate_kbps;
        view.draft.fec_group_size = saved.fec_group_size;
        view.bitrate.clear();
        if asked {
            let mbps = f64::from(result.bitrate_kbps) / 1000.0;
            self.setup.configured = format!("Pronto: {}, cerca de {mbps:.0} Mbps por pessoa. {}", summary(result), result.notes.join(" ")).trim_end().to_owned();
            self.toasts.push(ToastKind::Success, "Configuração automática concluída.");
        } else {
            self.setup.configured.clear();
            self.toasts.push_with(ToastKind::Success, format!("Configurado para este PC: {}.", summary(result)), "Ver detalhes", Command::Settings(Nav::Stream));
        }
        if self.transmit.is_live() {
            self.quality_changed(None);
        }
    }

    pub(super) fn auto_view(&self) -> (String, bool) {
        let text = if self.setup.configured.is_empty() { auto_result(&self.store.current) } else { self.setup.configured.clone() };
        (text, self.setup.configuring)
    }

    /// Detecta em segundo plano: a lista de encoders e a transmissão usam o que ficou guardado.
    fn load_encoders(&mut self) {
        let Some(studio) = self.platform.studio() else { return };
        self.jobs.run("detectar o hardware", move || studio.hardware(false), |app, _, hardware| app.show_encoders(&hardware));
    }

    fn show_encoders(&mut self, hardware: &HardwareProfile) {
        let found = hardware.encoders.iter().map(|e| EncoderChoice { ffmpeg_name: Some(e.ffmpeg_name.clone()), label: e.label() });
        self.model.settings.encoders = std::iter::once(EncoderChoice { ffmpeg_name: None, label: "Automático (o melhor disponível)".into() }).chain(found).collect();
    }

    // ───────────────────────── Firewall ─────────────────────────

    /// Confere as portas. O instalador já as libera; se faltar alguma regra (portas mudadas, instalação antiga), avisa
    /// pelo sininho.
    pub(super) fn check_firewall(&mut self) {
        let Some(tools) = self.platform.firewall().filter(|_| self.online) else { return };
        let rules = firewall_rules(&self.store.current);
        self.jobs.run(
            "conferir o firewall",
            move || {
                let exist = (tools.exist)(&rules);
                (exist, exist && (tools.legacy)())
            },
            |app, ctx, (exist, legacy)| {
                app.setup.firewall = Some(exist);
                let ok = exist && !legacy;
                if app.store.current.firewall_configured != ok {
                    app.store.current.firewall_configured = ok;
                    app.save("o firewall");
                }
                if ok {
                    return app.remove_notice(FIREWALL_NOTICE);
                }
                app.firewall_notice(ctx, legacy);
            },
        );
    }

    fn firewall_notice(&mut self, ctx: &Context, legacy: bool) {
        let (title, text, button) = if legacy {
            (
                "Regra antiga no firewall",
                "Uma regra de uma versão antiga libera qualquer porta para o ScreenFlow. Troque pelas regras de cada porta: o Windows pede permissão uma vez.",
                "Corrigir regras",
            )
        } else {
            (
                "Portas fechadas no firewall",
                "Sem liberar as portas, quem está na sua rede Radmin não consegue assistir. O Windows pede permissão uma vez.",
                "Liberar portas",
            )
        };
        let record = NotificationRecord { id: FIREWALL_NOTICE.into(), kind: NotificationKind::SYSTEM, title: title.into(), body: text.into(), ..Default::default() };
        self.notice(ctx, record, Some((button, Command::OpenFirewall)));
    }

    /// Libera as portas (o Windows pede permissão).
    pub(super) fn open_firewall(&mut self) {
        let Some(tools) = self.platform.firewall().filter(|_| !self.setup.firewall_busy) else { return };
        self.setup.firewall_busy = true;
        let rules = firewall_rules(&self.store.current);
        // As do servidor deste PC só entram (e continuam) com ele ligado.
        let server = self.relay.hosting().then(firewall::default_server);
        self.jobs.run(
            "liberar as portas",
            move || (tools.create)(&rules, server.as_deref()),
            |app, _, ok| {
                app.setup.firewall_busy = false;
                app.setup.firewall = Some(ok);
                app.store.current.firewall_configured = ok;
                app.save("o firewall");
                if ok {
                    app.remove_notice(FIREWALL_NOTICE);
                    app.toasts.push(ToastKind::Success, "Portas liberadas no firewall.");
                } else {
                    app.toasts.push(ToastKind::Warning, "As regras do firewall não foram criadas (a permissão foi recusada?).");
                }
            },
        );
    }

    pub(super) fn firewall_view(&self) -> (Option<bool>, bool) {
        (self.setup.firewall, self.setup.firewall_busy)
    }

    /// As portas mudaram: as regras são outras.
    pub(super) fn ports_changed(&mut self) {
        self.setup.firewall = None;
        self.check_firewall();
        self.toasts.push_with(
            ToastKind::Warning,
            "As portas mudaram. Libere as novas portas no firewall para quem assiste conseguir entrar.",
            "Liberar portas",
            Command::OpenFirewall,
        );
    }

    // ───────────────────────── Diagnóstico ─────────────────────────

    pub(super) fn diagnostics_text(&self) -> String {
        if self.setup.text.is_empty() { crate::i18n::tr("Carregando…").into_owned() } else { self.setup.text.clone() }
    }

    /// Escreve o diagnóstico; `refresh`: detecta o hardware de novo antes.
    pub(super) fn write_diagnostics(&mut self, refresh: bool) {
        let Some(studio) = self.platform.studio() else {
            self.setup.text = "Falha ao gerar o diagnóstico: este sistema não tem captura de vídeo.".into();
            return;
        };
        if self.setup.writing {
            return;
        }
        self.setup.writing = true;
        self.setup.text.clear();
        let facts = Facts {
            settings: self.store.current.clone(),
            logs: Path::new(&self.data).join("logs"),
            monitors: studio.monitors().iter().map(|monitor| monitor.display_label()).collect(),
            capture: self.platform.capture_name(),
            firewall: self.platform.firewall(),
        };
        self.jobs.run(
            "diagnóstico",
            move || {
                let hardware = studio.hardware(refresh);
                let cameras = studio.cameras().into_iter().map(|camera| camera.name).collect();
                (write(&facts, &hardware, cameras), hardware)
            },
            |app, _, (text, hardware)| {
                app.setup.writing = false;
                app.setup.text = text;
                app.show_encoders(&hardware);
            },
        );
    }

    pub(super) fn copy_diagnostics(&mut self, ctx: &Context) {
        ctx.copy_text(self.setup.text.clone());
        self.toasts.push(ToastKind::Success, "Diagnóstico copiado. Cole na conversa com quem está ajudando.");
    }
}
