//! O que o Monitoramento e a Visão geral mostram (`Telemetry.cs`, `MonitorPage.xaml.cs` e `OverviewPage.xaml.cs`).

use super::App;
use crate::model::Page;
use crate::pages::monitor::{Audience, Metric, SECONDS, Showing};
use crate::pages::overview::{Fact, OverviewAction, Picked};
use crate::pages::player::{decimal, thousands};
use crate::pages::settings::{CAMERA_QUALITIES, Nav};
use crate::ui::toast::ToastKind;
use egui::Context;
use screenflow_media::audio::MUSIC_BITRATES;
use screenflow_media::quality::{FRAME_RATES, Resolution, codec_label};
use screenflow_media::stream_mode::StreamMode;
use screenflow_net::local_networks::NetworkKind;
use screenflow_protocol::control::StreamMode as WireMode;
use screenflow_session::host::{HostStatistics, ViewerInfo, ViewerState};
use screenflow_session::viewer::ViewerStatistics;
use screenflow_settings::auto_config::HardwareProfile;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Um pouco menos de um segundo: as sessões contam de segundo em segundo.
const EVERY: Duration = Duration::from_millis(950);

/// Os últimos valores de uma medida, um por segundo.
#[derive(Default)]
struct Series(VecDeque<f64>);

impl Series {
    fn add(&mut self, value: f64) {
        if self.0.len() == SECONDS {
            self.0.pop_front();
        }
        self.0.push_back(if value.is_finite() { value } else { 0.0 });
    }

    fn last(&self) -> f64 {
        self.0.back().copied().unwrap_or(0.0)
    }

    fn max(&self) -> f64 {
        self.0.iter().copied().fold(0.0, f64::max)
    }

    fn points(&self) -> Vec<f64> {
        self.0.iter().copied().collect()
    }
}

#[derive(Default)]
struct HostHistory {
    fps: Series,
    video: Series,
    upload: Series,
    viewers: Series,
    audio: Series,
    ping: Series,
}

#[derive(Default)]
struct ViewerHistory {
    id: u64,
    fps: Series,
    rate: Series,
    latency: Series,
    ping: Series,
    loss: Series,
    buffer: Series,
}

#[derive(Default)]
pub(super) struct Telemetry {
    at: Option<Instant>,
    host: HostHistory,
    viewer: ViewerHistory,
    /// A placa de vídeo e os encoders (nada: ainda procurando).
    hardware: Option<HardwareProfile>,
    detecting: bool,
}

/// "0.#" ou "0.##", com a vírgula de sempre.
fn short(value: f64, places: usize) -> String {
    let text = decimal(value, places);
    if text.contains(',') { text.trim_end_matches('0').trim_end_matches(',').to_owned() } else { text }
}

fn number(value: Option<f64>, places: usize) -> String {
    value.filter(|value| value.is_finite()).map_or("—".into(), |value| short(value, places))
}

fn people(count: usize) -> String {
    match count {
        0 => "ninguém ainda".into(),
        1 => "1 pessoa".into(),
        n => format!("{n} pessoas"),
    }
}

fn mode_label(mode: WireMode) -> &'static str {
    match mode {
        WireMode::Camera => "Câmera",
        WireMode::AudioOnly => "Festa de música",
        _ => "Tela",
    }
}

fn metric(label: &'static str, glyph: &'static str, color: &'static str, series: &Series, (value, unit): (String, &'static str), note: impl Into<String>) -> Metric {
    Metric { label, glyph, color, value, unit, note: note.into(), points: series.points(), ceiling: 0.0 }
}

impl App {
    /// Guarda os números da transmissão e do que você assiste, um por segundo.
    pub(super) fn sync_telemetry(&mut self) {
        let host = self.live_numbers();
        let viewer = self.watched_numbers().filter(|w| w.1).map(|(id, _, stats, _)| (id, stats));
        let history = &mut self.telemetry;
        if host.is_none() {
            history.host = HostHistory::default();
        }
        match &viewer {
            Some((id, _)) if history.viewer.id == *id => {}
            other => history.viewer = ViewerHistory { id: other.as_ref().map_or(0, |(id, _)| *id), ..Default::default() },
        }
        if history.at.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        history.at = Some(Instant::now());
        if let Some((Some(s), audience)) = host {
            let h = &mut history.host;
            let watched = |value: f64| if s.viewers == 0 { 0.0 } else { value };
            h.fps.add(watched(s.encode_fps));
            h.video.add(watched(s.bitrate_mbps));
            h.upload.add(s.upload_mbps);
            h.viewers.add(s.viewers as f64);
            h.audio.add(s.audio_kbps);
            h.ping.add(audience.iter().map(|v| v.round_trip_ms).fold(0.0, f64::max));
        }
        if let Some((_, Some(s))) = viewer {
            let v = &mut history.viewer;
            v.fps.add(s.fps);
            v.rate.add(if s.mode == WireMode::AudioOnly { s.audio_kbps / 1000.0 } else { s.bitrate_mbps });
            v.latency.add(s.latency_ms);
            v.ping.add(s.round_trip_ms);
            v.loss.add(s.loss_rate * 100.0);
            v.buffer.add(s.audio_buffer_ms);
        }
    }

    /// Os números da transmissão no ar e quem está assistindo.
    fn live_numbers(&self) -> Option<(Option<HostStatistics>, Vec<ViewerInfo>)> {
        let (statistics, session) = self.transmit.numbers()?;
        Some((statistics, session.viewers().into_iter().filter(|v| v.state == ViewerState::Streaming).collect()))
    }

    // ───────────────────────── Monitoramento ─────────────────────────

    pub(super) fn fill_monitor(&mut self) {
        let host = self.live_numbers();
        let viewer = self.watched_numbers().map(|(_, _, stats, name)| (stats, name));
        let view = &mut self.model.settings.monitor;
        view.both = host.is_some() && viewer.is_some();
        (view.metrics, view.details, view.people) = Default::default();
        match (host, viewer) {
            (host, Some((stats, name))) if host.is_none() || view.prefer_viewer => {
                view.showing = Showing::Viewer;
                view.subtitle = match &stats {
                    None => "Os números aparecem assim que a conexão abrir.".into(),
                    Some(s) if s.mode == WireMode::AudioOnly => format!("Festa de música de {name} · Opus"),
                    Some(s) => format!("{name} · {} {} × {} · {}", s.codec, s.width, s.height, s.decoder),
                };
                view.metrics = viewer_metrics(&self.telemetry.viewer, stats.as_ref());
                view.details = stats.map(|s| viewer_details(&s, name)).unwrap_or_default();
            }
            (Some((stats, audience)), _) => {
                view.showing = Showing::Host;
                let party = stats.as_ref().is_some_and(|s| s.mode == WireMode::AudioOnly);
                view.subtitle = match &stats {
                    None => "Os números aparecem em instantes.".into(),
                    Some(s) if party => format!("Festa de música · {} · {}", s.encoder, people(s.viewers.max(0) as usize)),
                    Some(s) => format!("{} · {} · {} · {}", mode_label(s.mode), s.target, s.encoder, people(s.viewers.max(0) as usize)),
                };
                view.metrics = host_metrics(&self.telemetry.host, stats.as_ref());
                view.details = stats.map(host_details).unwrap_or_default();
                view.people_text = people(audience.len());
                view.people = audience
                    .into_iter()
                    .map(|v| {
                        let loss = decimal(v.loss_rate * 100.0, 1);
                        let detail = if party {
                            format!("ping {:.0} ms · perda {loss}%", v.round_trip_ms)
                        } else {
                            format!("{} Mbps · ping {:.0} ms · latência {:.0} ms · perda {loss}%", short(v.received_mbps, 1), v.round_trip_ms, v.latency_ms)
                        };
                        Audience { name: v.name, address: v.address, detail, warn: v.loss_rate > 0.03 || v.round_trip_ms > 150.0 }
                    })
                    .collect();
            }
            _ => {
                view.showing = Showing::Nothing;
                view.subtitle = "Desempenho ao vivo, segundo a segundo, dos últimos 90 segundos.".into();
            }
        }
    }

    // ───────────────────────── Visão geral ─────────────────────────

    /// A tela acabou de aparecer: o que está nas configurações e o que há neste PC.
    pub(super) fn overview_shown(&mut self) {
        self.read_networks(true);
        self.check_firewall();
        let s = &self.store.current;
        let at = |found: Option<usize>, other: usize| found.unwrap_or(other);
        if !self.transmit.is_live() {
            let size = Resolution::from_label(Some(&s.resolution)).label;
            let camera = Resolution::from_label(Some(&s.camera_resolution)).label;
            let same = |label: &str| Resolution::from_label(Some(label)).label == camera;
            let qualities = CAMERA_QUALITIES.iter().position(|(label, fps, _)| same(label) && *fps == s.camera_fps);
            self.model.settings.overview.picked = Picked {
                mode: s.mode,
                resolution: at(Resolution::all().iter().position(|r| r.label == size), 1),
                fps: at(FRAME_RATES.iter().position(|fps| *fps == s.fps), 1),
                camera: 0,
                camera_quality: at(qualities, 1),
                music: at(MUSIC_BITRATES.iter().position(|kbps| *kbps == s.music_bitrate_kbps), 2),
                audio: s.audio_enabled,
                with_camera: s.camera_with_screen,
            };
        }
        let view = &mut self.model.settings.overview;
        view.recent = s.recent_hosts.iter().flatten().cloned().collect();
        if view.address.is_empty() {
            view.address = view.recent.first().cloned().unwrap_or_default();
        }
        if view.picked.mode == StreamMode::Camera {
            self.load_cameras();
        }
        let Some(studio) = self.transmit.studio() else {
            view_monitor(&mut self.model.settings.overview.monitor, &[]);
            return;
        };
        view_monitor(&mut self.model.settings.overview.monitor, &studio.monitors());
        if !self.telemetry.detecting && self.telemetry.hardware.is_none() {
            self.telemetry.detecting = true;
            self.jobs.run("detectar a placa de vídeo", move || studio.hardware(false), |app, _, hardware| {
                app.telemetry.detecting = false;
                app.telemetry.hardware = Some(hardware);
            });
        }
    }

    pub(super) fn fill_overview(&mut self) {
        self.read_networks(false);
        let radmin = self.network_on(NetworkKind::Radmin).map(|n| n.address.to_string());
        let installed = self.has_radmin();
        let open = self.setup.firewall.unwrap_or(self.store.current.firewall_configured);
        let step = self.transmit.vpn_status.clone();
        let live = self.live_summary().map(|(_, viewers)| match viewers {
            0 => "Ao vivo · esperando gente".into(),
            1 => "Ao vivo · 1 pessoa".into(),
            n => format!("Ao vivo · {n} pessoas"),
        });
        let (names, camera) = self.transmit.camera_names(self.store.current.camera_id.as_deref());
        let (gpu, tip) = gpu_fact(self.telemetry.hardware.as_ref(), self.telemetry.detecting, self.store.current.preferred_encoder.as_deref());
        let view = &mut self.model.settings.overview;
        view.live = live;
        if view.cameras != names {
            (view.cameras, view.picked.camera) = (names, camera);
        }
        (view.gpu, view.gpu_tip) = (gpu, tip);
        view.network_on = radmin.is_some();
        view.progress = step.as_ref().and_then(|step| step.progress);
        view.network_button = (radmin.is_none() && step.is_none()).then_some(if installed { "Abrir o Radmin VPN" } else { "Instalar o Radmin VPN" });
        let detail = match (&radmin, step) {
            (Some(_), _) if open => "Firewall liberado".into(),
            (Some(_), _) => "Portas fechadas no firewall".into(),
            (None, Some(step)) => step.text,
            (None, None) if installed => "Abra o Radmin VPN e entre numa rede".into(),
            (None, None) => "O ScreenFlow baixa e instala para você".into(),
        };
        view.network = Fact { value: radmin.unwrap_or_else(|| if installed { "Desconectado" } else { "Não instalado" }.into()), detail };
    }

    pub(super) fn overview_action(&mut self, ctx: &Context, action: OverviewAction) {
        match action {
            OverviewAction::Mode(StreamMode::Camera) => self.load_cameras(),
            OverviewAction::Mode(_) => {}
            OverviewAction::Radmin => self.open_radmin(),
            OverviewAction::Connect(host) if host.is_empty() => {
                self.toasts.push(ToastKind::Warning, "Digite o IP do Radmin de quem está transmitindo, por exemplo 26.12.34.56.");
            }
            OverviewAction::Connect(host) => {
                self.open_watch();
                self.model.watch.address.clone_from(&host);
                self.connect_text(ctx, &host);
            }
            OverviewAction::Start => self.overview_start(ctx),
        }
    }

    fn overview_start(&mut self, ctx: &Context) {
        if self.transmit.is_live() {
            return self.open_transmit(ctx);
        }
        let view = &self.model.settings.overview;
        let picked = view.picked.clone();
        if picked.mode == StreamMode::Camera && view.cameras.is_empty() {
            self.toasts.push(ToastKind::Warning, "Nenhuma câmera encontrada. Conecte uma webcam e tente de novo.");
            return self.load_cameras();
        }
        let camera = self.transmit.camera_id(picked.camera);
        let s = &mut self.store.current;
        s.mode = picked.mode;
        if let Some(size) = Resolution::all().get(picked.resolution) {
            s.resolution.clone_from(&size.label);
        }
        s.fps = FRAME_RATES.get(picked.fps).copied().unwrap_or(s.fps);
        if let Some((label, fps, _)) = CAMERA_QUALITIES.get(picked.camera_quality) {
            s.camera_resolution = Resolution::from_label(Some(label)).label;
            s.camera_fps = *fps;
        }
        s.camera_id = camera.or(s.camera_id.take());
        s.music_bitrate_kbps = MUSIC_BITRATES.get(picked.music).copied().unwrap_or(s.music_bitrate_kbps);
        s.audio_enabled = picked.audio;
        s.camera_with_screen = picked.with_camera;
        self.save("as escolhas da transmissão");
        self.open_transmit(ctx);
        // Antes de entrar ao vivo aparece "O que transmitir", já com o que foi escolhido aqui.
        self.open_picker(ctx, picked.mode);
    }

    pub(super) fn open_watch(&mut self) {
        self.model.page = Some(Page::Watch);
        self.model.settings.open = false;
    }

    /// Preenche a tela aberta, se for uma destas duas.
    pub(super) fn fill_monitor_or_overview(&mut self, ctx: &Context, nav: Nav) {
        match nav {
            Nav::Monitor => self.fill_monitor(),
            Nav::Overview => self.fill_overview(),
            _ => return,
        }
        ctx.request_repaint_after(EVERY);
    }
}

fn host_metrics(h: &HostHistory, s: Option<&HostStatistics>) -> Vec<Metric> {
    let most = format!("máx {:.0}", h.viewers.max());
    let ping = number(Some(h.ping.last()), 0);
    let viewers = number(s.map(|s| s.viewers as f64), 0);
    let upload = |places| number(s.map(|s| s.upload_mbps), places);
    if s.is_some_and(|s| s.mode == WireMode::AudioOnly) {
        return vec![
            metric("Áudio enviado", "\u{E8D6}", "Pink", &h.audio, (number(s.map(|s| s.audio_kbps), 0), "kbps"), "por pessoa"),
            metric("Upload total", "\u{E898}", "Violet", &h.upload, (upload(2), "Mbps"), "todos juntos"),
            metric("Pessoas ouvindo", "\u{E716}", "Cyan", &h.viewers, (viewers, ""), most),
            metric("Pior ping", "\u{E7C0}", "Amber", &h.ping, (ping, "ms"), "entre quem ouve"),
        ];
    }
    let watched = s.filter(|s| s.viewers > 0);
    let target = s.map_or(0, |s| s.target.fps);
    let note = if target > 0 { format!("alvo {target}") } else { String::new() };
    let rate = s.map_or(String::new(), |s| format!("alvo {}", short(s.target.bitrate_kbps as f64 / 1000.0, 1)));
    let sound = s.filter(|s| s.audio_kbps > 0.0);
    vec![
        Metric { ceiling: target as f64, ..metric("FPS do encoder", "\u{E7F4}", "Accent", &h.fps, (number(watched.map(|s| s.encode_fps), 0), "FPS"), note) },
        metric("Vídeo", "\u{E714}", "Cyan", &h.video, (number(watched.map(|s| s.bitrate_mbps), 1), "Mbps"), rate),
        metric("Upload total", "\u{E898}", "Violet", &h.upload, (upload(1), "Mbps"), "todos juntos"),
        metric("Pessoas assistindo", "\u{E716}", "Pink", &h.viewers, (viewers, ""), most),
        metric("Pior ping", "\u{E7C0}", "Amber", &h.ping, (ping, "ms"), "entre quem assiste"),
        metric("Áudio", "\u{E767}", "Blue", &h.audio, (number(sound.map(|s| s.audio_kbps), 0), "kbps"), if sound.is_some() { "Opus" } else { "sem som" }),
    ]
}

fn host_details(s: HostStatistics) -> Vec<(&'static str, String)> {
    let party = s.mode == WireMode::AudioOnly;
    vec![
        ("Modo", mode_label(s.mode).into()),
        ("Encoder", s.encoder),
        (if party { "Som" } else { "Captura" }, s.capture),
        ("Alvo", if party { format!("Opus {:.0} kbps", s.audio_kbps) } else { s.target.to_string() }),
        ("Qualidade", s.reason),
        ("Pessoas", people(s.viewers.max(0) as usize)),
    ]
}

fn viewer_metrics(v: &ViewerHistory, s: Option<&ViewerStatistics>) -> Vec<Metric> {
    let of = |value: fn(&ViewerStatistics) -> f64, places: usize| number(s.map(value), places);
    let ping = metric("Ping", "\u{E7C0}", "Amber", &v.ping, (of(|s| s.round_trip_ms, 0), "ms"), "ida e volta");
    let buffer = metric("Atraso do som", "\u{E767}", "Blue", &v.buffer, (of(|s| s.audio_buffer_ms, 0), "ms"), "buffer");
    let loss = of(|s| s.loss_rate * 100.0, 2);
    if s.is_some_and(|s| s.mode == WireMode::AudioOnly) {
        return vec![
            metric("Áudio recebido", "\u{E8D6}", "Pink", &v.rate, (of(|s| s.audio_kbps, 0), "kbps"), "com cópia de segurança"),
            ping,
            metric("Perda", "\u{E7BA}", "Violet", &v.loss, (loss, "%"), "antes da recuperação"),
            buffer,
        ];
    }
    let drawn = if s.is_some_and(|s| s.gpu_rendering) { "desenho na GPU" } else { "desenho na CPU" };
    let latency = number(s.map(|s| s.latency_ms).filter(|ms| *ms > 0.0), 0);
    vec![
        metric("FPS recebido", "\u{E7F4}", "Accent", &v.fps, (of(|s| s.fps, 0), "FPS"), drawn),
        metric("Banda", "\u{E714}", "Cyan", &v.rate, (of(|s| s.bitrate_mbps, 1), "Mbps"), s.map_or(String::new(), |s| s.codec.clone())),
        metric("Latência", "\u{E916}", "Violet", &v.latency, (latency, "ms"), "captura até a tela"),
        ping,
        metric("Perda", "\u{E7BA}", "Pink", &v.loss, (loss, "%"), format!("FEC salvou {}", thousands(s.map_or(0, |s| s.fec_recovered)))),
        buffer,
    ]
}

fn viewer_details(s: &ViewerStatistics, host: String) -> Vec<(&'static str, String)> {
    if s.mode == WireMode::AudioOnly {
        return vec![
            ("Anfitrião", host),
            ("Modo", "Festa de música".into()),
            ("Som", "Opus 48 kHz estéreo".into()),
            ("Recuperados", format!("{} pacotes", thousands(s.audio_recovered))),
            ("Qualidade", s.quality_reason.clone()),
        ];
    }
    vec![
        ("Anfitrião", host),
        ("Modo", mode_label(s.mode).into()),
        ("Vídeo", format!("{} · {} × {}", s.codec, s.width, s.height)),
        ("Decoder", s.decoder.clone()),
        ("Desenho", if s.gpu_rendering { "Direto na GPU (D3D11)" } else { "Pela CPU" }.into()),
        ("FEC", format!("{} recuperados · {} frames perdidos", thousands(s.fec_recovered), thousands(s.frames_dropped))),
        ("Qualidade", s.quality_reason.clone()),
    ]
}

fn view_monitor(fact: &mut Fact, monitors: &[screenflow_media::display::DisplayMonitor]) {
    *fact = match monitors.iter().find(|m| m.is_primary).or(monitors.first()) {
        None => Fact { value: "—".into(), detail: "Nenhum monitor encontrado".into() },
        Some(m) => {
            let name = if m.is_primary { "Principal" } else { "Monitor" };
            let mut detail = format!("{name} · {} Hz", m.refresh_rate_hz);
            if monitors.len() > 1 {
                detail += &format!(" · {} monitores", monitors.len());
            }
            Fact { value: format!("{} × {}", m.width, m.height), detail }
        }
    };
}

/// O nome curto da placa e o encoder que ela usa, ou por que ela está sem um. E o nome inteiro, para a dica.
fn gpu_fact(hardware: Option<&HardwareProfile>, detecting: bool, preferred: Option<&str>) -> (Fact, String) {
    let Some(hardware) = hardware else {
        let fact = if detecting {
            Fact { value: "Detectando…".into(), detail: "Procurando o encoder…".into() }
        } else {
            Fact { value: "Não identificada".into(), detail: "A detecção falhou. Veja Configurações › Diagnóstico.".into() }
        };
        return (fact, String::new());
    };
    let gpu = hardware.main_gpu();
    let value = gpu.map_or("Não identificada".into(), |gpu| gpu.short_name());
    let tip = gpu.map(|gpu| gpu.driver.as_ref().map_or(gpu.name.clone(), |driver| format!("{} · driver {driver}", gpu.name))).unwrap_or_default();
    let own = hardware.main_gpu_encoder();
    // Com o encoder da placa abrindo, ela funciona, mesmo que o Windows aponte algo.
    if let Some(problem) = gpu.and_then(|gpu| gpu.problem.as_ref()).filter(|_| own.is_none()) {
        return (Fact { value, detail: format!("Com problema: {problem}.") }, tip);
    }
    let chosen = hardware.encoders.iter().find(|e| Some(e.ffmpeg_name.as_str()) == preferred);
    let encoder = chosen.or(own).or_else(|| hardware.encoders.iter().max_by_key(|e| (e.hardware, e.codec as i32)));
    let mut detail = encoder.map_or("Sem encoder de vídeo".into(), |e| {
        format!("Encoder {} · {}{}", codec_label(e.codec), e.ffmpeg_name, if e.hardware { "" } else { " (software)" })
    });
    if gpu.is_none() {
        detail += ". Nenhuma placa encontrada: veja Configurações › Diagnóstico";
    } else if let Some(hint) = hardware.main_gpu_encoder_hint() {
        detail += &format!(". Sem o encoder da placa: {hint}");
    }
    (Fact { value, detail }, tip)
}
