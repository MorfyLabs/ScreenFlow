//! O que a tela "Transmissão" mostra, montado a cada quadro em que ela está aberta.

use crate::room::server::Server;
use screenflow_room::governance::permission;
use super::super::App;
use super::{EFFECTS, Live, camera_qualities};
use crate::pages::transmit::{Asking, Badge, Choice, RemoteTone, VpnMissing, ViewerRow};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use screenflow_media::app_audio::{CaptureKind, SmallImage, StreamSound};
use screenflow_media::audio::MUSIC_BITRATES;
use screenflow_media::fmt;
use screenflow_media::quality::{self, FRAME_RATES, Resolution, VideoCodec};
use screenflow_media::stream_mode::StreamMode;
use screenflow_net::local_networks::NetworkKind;
use screenflow_session::host::{ServerLinkState, ViewerInfo, ViewerState};
use screenflow_settings::settings::{AppSettings, ServerRole};

pub(super) fn texture(ctx: &Context, name: &str, image: &SmallImage) -> TextureHandle {
    let size = [image.width as usize, image.height as usize];
    ctx.load_texture(name, ColorImage::from_rgba_unmultiplied(size, &image.rgba), TextureOptions::LINEAR)
}

pub(super) fn resolution_label(resolution: &Resolution) -> String {
    format!("{} · {} × {}", resolution.label, resolution.width, resolution.height)
}

pub(super) fn frame_rates(current: i32) -> Choice {
    Choice { options: FRAME_RATES.iter().map(|f| format!("{f} FPS")).collect(), selected: FRAME_RATES.iter().position(|f| *f == current).unwrap_or(1) }
}

pub(super) fn camera_quality(settings: &AppSettings) -> Choice {
    let qualities = camera_qualities();
    let selected = qualities.iter().position(|(r, fps, _)| r.label == settings.camera_resolution && *fps == settings.camera_fps).unwrap_or(1);
    Choice { options: qualities.iter().map(|q| q.2.to_owned()).collect(), selected }
}

/// Uma opção da festa. `playing`: tocando agora, ou fechado (nada: não se sabe).
pub(super) fn party_label(sound: &StreamSound, running: Option<Option<bool>>) -> String {
    let Some(app) = &sound.only_app else { return "Todo o som do PC".into() };
    let state = match running {
        Some(Some(true)) => " · tocando agora",
        Some(None) => " · fechado agora",
        _ => "",
    };
    format!("Só {}{state}", app.name)
}

fn people(count: i32) -> String {
    if count == 1 { "1 pessoa".into() } else { format!("{count} pessoas") }
}

impl App {
    /// Preenche a tela. Na volta em que ela abre, procura também o que mudou neste PC.
    pub(in crate::app) fn fill_transmit(&mut self, ctx: &Context) {
        if !std::mem::replace(&mut self.transmit.shown, true) {
            self.transmit_opened();
        }
        let settings = &self.store.current;
        let camera = self.camera().map(|c| c.id.clone());
        let party_hint = party_hint(settings);
        let t = &mut self.transmit;
        let live = t.live.as_ref();
        let v = &mut t.view;
        v.badge = t.badge;
        v.state.clone_from(&t.state);
        v.live = live.is_some();
        v.starting = t.starting;
        v.mode = live.map_or(settings.mode, |live| live.mode);
        v.sources = Choice {
            options: t.sources.iter().map(|s| s.label.clone()).collect(),
            selected: t.sources.iter().position(|s| Some(&s.id) == t.source.as_ref()).unwrap_or(0),
        };
        let resolutions = Resolution::all();
        let chosen = Resolution::from_label(Some(&settings.resolution));
        v.resolutions = Choice { options: resolutions.iter().map(resolution_label).collect(), selected: resolutions.iter().position(|r| r.label == chosen.label).unwrap_or(1) };
        v.frame_rates = frame_rates(settings.fps);
        let window = match live {
            Some(live) => live.target.kind == CaptureKind::Window,
            None => t.sources.iter().any(|s| Some(&s.id) == t.source.as_ref() && s.kind == CaptureKind::Window),
        };
        v.area = settings.capture_area_now().describe();
        if settings.capture_region.is_some() && window {
            v.area += " A parte escolhida é da janela.";
        }
        v.area_chosen = settings.capture_region.is_some();
        v.area_changed = settings.capture_region.is_some() || !settings.capture_masks.is_empty();
        v.cursor = settings.capture_show_cursor;
        v.hide_notifications = settings.mask_notifications;
        v.camera_with = settings.camera_with_screen;
        v.cameras = if t.cameras.is_empty() {
            let text = if t.cameras_known { "Nenhuma câmera encontrada" } else { "Procurando câmeras…" };
            Choice { options: vec![text.into()], selected: 0 }
        } else {
            let selected = t.cameras.iter().position(|c| Some(&c.id) == camera.as_ref()).unwrap_or(0);
            Choice { options: t.cameras.iter().map(|c| c.name.clone()).collect(), selected }
        };
        v.camera_qualities = camera_quality(settings);
        let effect = EFFECTS.iter().position(|(id, _)| *id == settings.camera_effect).unwrap_or(0);
        v.effects = Choice { options: EFFECTS.iter().map(|(_, text)| (*text).to_owned()).collect(), selected: effect };
        v.background = (effect == 2).then(|| {
            let path = settings.camera_background_image.as_deref().unwrap_or_default();
            path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned()
        });
        v.party_apps = Choice {
            options: t.party.iter().map(|(sound, running)| party_label(sound, Some(*running))).collect(),
            selected: t.party.iter().position(|(s, _)| s.only_app.as_ref().map(|a| &a.exe) == settings.party_app.as_ref().map(|a| &a.exe)).unwrap_or(0),
        };
        v.music = Choice {
            options: MUSIC_BITRATES.iter().map(|k| music_label(*k)).collect(),
            selected: MUSIC_BITRATES.iter().position(|k| *k == settings.music_bitrate_kbps).unwrap_or(2),
        };
        v.party_hint = party_hint;
        v.fixed = !settings.adaptive_quality;
        v.sound = settings.audio_enabled;
        v.hint = profile_hint(settings, v.mode);

        let adapter = t.networks.iter().find(|n| Some(n.address) == t.network);
        v.ip_caption = match adapter.map(|n| n.kind) {
            Some(NetworkKind::Tailscale) => "Seu IP do Tailscale",
            Some(NetworkKind::Radmin) => "Seu IP do Radmin",
            _ => "Seu IP",
        };
        v.ip = adapter.map_or("—".into(), |n| n.address.to_string());
        v.ip_hint = match adapter.map(|n| n.kind) {
            None => "Nenhuma rede ativa encontrada.",
            Some(NetworkKind::Tailscale | NetworkKind::Radmin) => "Passe este IP para quem vai assistir.",
            Some(_) => "Este IP não é do Radmin VPN nem do Tailscale: só funciona para quem está na mesma rede local.",
        };
        v.networks = Choice {
            options: t.networks.iter().map(|n| format!("{} · {} · {}", n.label(), n.address, n.adapter)).collect(),
            selected: t.networks.iter().position(|n| Some(n.address) == t.network).unwrap_or(0),
        };
        let has_vpn = t.networks.iter().any(|n| matches!(n.kind, NetworkKind::Radmin | NetworkKind::Tailscale));
        v.vpn = (!has_vpn && settings.server_role != ServerRole::Join).then(|| {
            if let Some(status) = &t.vpn_status {
                VpnMissing { text: status.text.clone(), button: "Instalar o Radmin VPN" }
            } else if t.vpn_installed {
                VpnMissing {
                    text: "Nenhuma VPN conectada. O Radmin VPN está instalado, mas sem rede ativa: abra o Radmin, entre na mesma rede que os outros e clique em Tentar de novo. Quem usa o Tailscale: ligue o Tailscale.".into(),
                    button: "Abrir o Radmin VPN",
                }
            } else {
                VpnMissing {
                    text: "Nenhuma VPN conectada (nem o Radmin VPN nem o Tailscale). O ScreenFlow baixa o Radmin VPN do site oficial e instala para você (o Windows vai pedir permissão). Quem usa o Tailscale: ligue o Tailscale e clique em Tentar de novo.".into(),
                    button: "Instalar o Radmin VPN",
                }
            }
        });
        let label = match settings.server_role {
            ServerRole::Host => "deste PC".to_owned(),
            _ => settings.server_endpoint().map_or_else(|| "do ScreenFlow".into(), |(host, _)| host),
        };
        v.server = (settings.server_role != ServerRole::None).then(|| {
            let text = if settings.transmit_via_server {
                format!("Uma cópia só vai para o servidor {label}, e quem está nele assiste por lá (economiza o seu upload). Fora de um servidor seu, o PIN cifra a cópia; com aprovação, ela não é mandada.")
            } else {
                format!("Desligado: só quem entra direto no seu IP assiste. Quem está no servidor {label} não vê esta transmissão.")
            };
            (settings.transmit_via_server, text)
        });
        let choices: Vec<&Server> = self.rooms.scopes().collect();
        let scope = choices.iter().position(|server| server.id() == settings.transmit_server);
        let mut options = vec!["Qualquer pessoa que alcançar o seu IP".to_owned()];
        options.extend(choices.iter().map(|server| format!("Só quem está em {}", server.title())));
        v.audience_hint = match scope.map(|index| choices[index]) {
            None => "Aparece em Assistir para quem está na mesma rede (Radmin VPN, Tailscale) ou nos seus servidores.".into(),
            Some(server) if server.can(permission::STREAM) => format!(
                "Só quem está em {} vê e consegue assistir (o ScreenFlow confere a chave do servidor e quem é a pessoa). Sem PIN nem aprovação, e cifrada quando passa pelo servidor ScreenFlow.",
                server.title()
            ),
            Some(server) => format!("Os cargos de {} não deixam você transmitir nele.", server.title()),
        };
        v.audience = Choice { options, selected: scope.map_or(0, |index| index + 1) };
        v.approve = settings.approve_each_viewer;
        v.viewer_controls = settings.viewer_controls;

        v.asking = t.approvals.iter().map(|(who, _)| Asking { ..who.clone() }).collect();
        numbers(v, live);
        self.fill_audience();
        self.fill_audio(ctx);
        self.fill_media(ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }

    fn fill_audience(&mut self) {
        let requests = self.transmit.control.pending();
        let t = &mut self.transmit;
        let v = &mut t.view;
        let Some(live) = &t.live else {
            v.viewers.clear();
            v.viewer_count.clear();
            (v.server_live, v.remote) = (None, None);
            return;
        };
        let mut viewers: Vec<ViewerInfo> = live.session.viewers();
        viewers.retain(|viewer| viewer.state != ViewerState::Authenticating);
        viewers.sort_by_key(|viewer| !viewer.is_server);
        let party = live.mode == StreamMode::AudioOnly;
        v.viewers = viewers
            .iter()
            .map(|viewer| ViewerRow {
                id: viewer.id,
                name: viewer.name.clone(),
                address: viewer.address.clone(),
                details: details(viewer, party),
                server: viewer.is_server,
                testing: live.testing.contains(&viewer.id),
            })
            .collect();
        let count: i32 = viewers.iter().filter(|v| v.state == ViewerState::Streaming).map(ViewerInfo::people).sum();
        v.viewer_count = if count == 0 { String::new() } else { people(count) };
        v.server_live = live.server.as_ref().map(|label| {
            let status = live.session.server_status();
            let color = match live.session.server_state() {
                ServerLinkState::NeedsPassword | ServerLinkState::Refused => "Danger",
                ServerLinkState::Live => "Text",
                _ => "Amber",
            };
            (if status.is_empty() { format!("Conectando ao servidor {label}…") } else { status }, color)
        });
        v.remote = live.control.as_ref().map(|control| {
            if requests > 0 {
                (format!("Controle remoto · {requests} {}", if requests == 1 { "pedido" } else { "pedidos" }), RemoteTone::Asked)
            } else if !control.host.all_grants().is_empty() {
                ("Controle remoto · em uso".into(), RemoteTone::InUse)
            } else {
                ("Controle remoto".into(), RemoteTone::Quiet)
            }
        });
    }
}

fn details(viewer: &ViewerInfo, party: bool) -> String {
    let link = format!("ping {:.0} ms · {}perda {}", viewer.round_trip_ms, if party || viewer.is_server { String::new() } else { format!("latência {:.0} ms · ", viewer.latency_ms) }, fmt::percent(viewer.loss_rate, 1));
    if viewer.is_server {
        let audience = if viewer.audience <= 0 {
            "Ninguém assistindo por lá ainda".to_owned()
        } else {
            let names = &viewer.audience_names;
            let shown = names.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
            let shown = if shown.is_empty() { String::new() } else { format!(" ({shown}{})", if names.len() > 4 { "…" } else { "" }) };
            format!("{} assistindo por lá{shown}", people(viewer.audience))
        };
        return format!("{audience} · o servidor recebe {} Mbps · {link}", fmt::one_decimal(viewer.received_mbps));
    }
    if viewer.state != ViewerState::Streaming || viewer.round_trip_ms <= 0.0 {
        return "Conectando…".into();
    }
    if party { format!("Ouvindo · {link}") } else { format!("Recebendo {} Mbps · {link}", fmt::one_decimal(viewer.received_mbps)) }
}

/// Os quatro números e a linha embaixo deles.
fn numbers(v: &mut crate::pages::transmit::TransmitView, live: Option<&Live>) {
    let party = v.mode == StreamMode::AudioOnly;
    let none = || "—".to_owned();
    let mut values = [none(), none(), none(), none()];
    v.details = "Os números aparecem quando alguém entra.".into();
    if let Some(live) = live {
        let viewers = live.session.watching_count();
        values[0] = viewers.to_string();
        match live.statistics.as_ref().filter(|_| viewers > 0) {
            None if party => v.details = "O som fica pronto e é enviado assim que alguém entra.".into(),
            None => v.details = "Captura e encoder ficam pausados até alguém entrar (vídeo e upload em Mbps).".into(),
            Some(s) => {
                values[1] = if party { format!("{}k", live.session.audio_profile().bitrate_kbps) } else { format!("{:.0}", s.encode_fps) };
                values[2] = if party { format!("{:.0}k", s.audio_kbps) } else { fmt::one_decimal(s.bitrate_mbps) };
                values[3] = fmt::one_decimal(s.upload_mbps);
                v.details = if party {
                    format!("{} · {} · upload em Mbps", s.encoder, live.session.audio_description().unwrap_or_else(|| "Som do PC".into()))
                } else {
                    format!("{} · {} · alvo {} · {} · vídeo e upload em Mbps", s.encoder, s.capture, s.target, s.reason)
                };
                if !s.camera.is_empty() {
                    v.details += &format!("\n{}", s.camera);
                }
            }
        }
    }
    if v.badge == Badge::Stopped && live.is_none() {
        values[0] = none();
    }
    let labels = if party { ["Assistindo", "Opus", "Áudio enviado", "Upload total"] } else { ["Assistindo", "FPS", "Vídeo", "Upload total"] };
    let mut values = values.into_iter();
    v.stats = labels.map(|label| (label, values.next().unwrap_or_default()));
}

fn music_label(kbps: i32) -> String {
    let word = match kbps {
        320.. => "máxima",
        256.. => "excelente",
        192.. => "muito boa",
        _ => "boa",
    };
    format!("{kbps} kbps · {word}")
}

fn party_hint(settings: &AppSettings) -> String {
    const COPY: &str = "Opus estéreo 48 kHz, com cópia de cada pacote no seguinte: se um se perder na rede, ninguém percebe.";
    match &settings.party_app {
        Some(app) => format!("Toca só o som de {}: notificações, jogos e o resto do PC ficam de fora. Dá para trocar com a festa no ar. {COPY}", app.name),
        None => format!("Toca tudo o que sai no som do PC (Spotify, YouTube, jogos). Para tocar só a música, escolha o app dela aqui em cima. {COPY}"),
    }
}

/// Quanto cada pessoa gasta do seu upload.
fn profile_hint(settings: &AppSettings, mode: StreamMode) -> String {
    let codec = settings.preferred_codec.and_then(|c| VideoCodec::from_i64(i64::from(c))).unwrap_or(VideoCodec::Hevc);
    let name = quality::codec_label(codec);
    let fixed = !settings.adaptive_quality;
    const FIXED: &str = " Qualidade fixa: ela não baixa sozinha, então se a rede não aguentar a imagem pode travar.";
    let mut text;
    match mode {
        StreamMode::AudioOnly => {
            let each = settings.music_bitrate_kbps * 2;
            return format!(
                "Cerca de {each} kbps por pessoa (o dobro do Opus por causa da cópia de segurança). Cabe muita gente: 20 pessoas usam uns {} Mbps de upload.",
                fmt::one_decimal(f64::from(each) * 20.0 / 1000.0)
            );
        }
        StreamMode::Camera => {
            let kbps = quality::target_bitrate_kbps(&Resolution::from_label(Some(&settings.camera_resolution)), settings.camera_fps, codec);
            text = format!("Cerca de {} Mbps por pessoa em {name}. A câmera usa o formato mais próximo que ela suportar.", fmt::one_decimal(f64::from(kbps) / 1000.0));
        }
        StreamMode::Screen => {
            let resolution = Resolution::from_label(Some(&settings.resolution));
            let target = if settings.bitrate_kbps > 0 { settings.bitrate_kbps } else { quality::target_bitrate_kbps(&resolution, settings.fps, codec) };
            text = format!("Perfil {}: cerca de {:.0} Mbps por pessoa em {name}.", quality::tier_label(&resolution, settings.fps), f64::from(target) / 1000.0);
            if settings.camera_with_screen {
                let camera = quality::camera_overlay_bitrate_kbps(1280, 720, 30, codec);
                text += &format!(" A câmera junto usa mais uns {} Mbps por pessoa.", fmt::one_decimal(f64::from(camera) / 1000.0));
            }
            let upload = settings.upload_mbps;
            if upload > 0.0 {
                let fits = ((upload * 0.8 * 1000.0 / f64::from(target.max(1))) as i32).max(1);
                text += &format!(" Com o seu upload ({upload:.0} Mbps) cabem umas {fits} pessoas nessa qualidade");
                text += if fixed { "." } else { "; acima disso a qualidade se ajusta sozinha." };
            } else if !fixed {
                text += " Com mais gente assistindo, o upload é dividido e a qualidade se ajusta sozinha.";
            }
        }
    }
    if fixed {
        text += FIXED;
    }
    text
}
