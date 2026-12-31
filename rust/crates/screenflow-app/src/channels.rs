//! A coluna dos canais de um servidor aberto (`ChannelsCard` de `ChatPage.xaml`): o nome com o selo da rede, os canais
//! de texto, os canais de voz com quem está em cada um, e o painel da voz conectada em cima do seu cartão.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::model::{ServerView, VoiceDock, VoiceMember, unread_text};
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::{Gradients, fade};
use crate::ui::widgets::{self, glyph, solid};
use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

/// O que foi pedido na coluna dos canais.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelAction {
    ServerMenu,
    OpenText(String),
    TextMenu(String),
    JoinVoice(String),
    VoiceMenu(String),
    /// O menu de alguém na voz (o id da pessoa).
    MemberMenu(String),
    CreateText,
    CreateVoice,
}

/// O que foi pedido no painel da voz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockAction {
    /// O mixer rápido e a supressão de ruído.
    Mixer,
    Noise,
    Leave,
    OpenCall,
    Screen,
    Camera,
    Party,
    Remote,
}

/// A altura do painel da voz conectada (as duas linhas e a margem de baixo).
pub const VOICE_DOCK_HEIGHT: f32 = 34.0 + 8.0 + 32.0 + 8.0;

/// Desenha o nome do servidor e os canais na caixa.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, server: &mut ServerView, actions: &mut Vec<ChannelAction>) {
    // O topo: o nome, o selo da rede e o ▾ das opções (clicar em qualquer lugar abre as opções).
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), 48.0));
    let inner = Rect::from_min_max(pos2(header.min.x + 14.0, header.min.y), pos2(header.max.x - 8.0 - 1.0, header.max.y));
    let header_hit = widgets::hit(ui, inner);
    let menu = Rect::from_min_size(pos2(inner.max.x - 30.0, inner.center().y - 15.0), vec2(30.0, 30.0));
    let menu_clicked = widgets::icon_button(ui, theme, menu, glyph::CHEVRON_DOWN, 11.0, "Opções do servidor").clicked();
    let mut right = menu.min.x - 6.0;
    if !server.network_label.is_empty() {
        let key = match server.network_label.as_str() {
            "TAILSCALE" => "Violet",
            "SERVIDOR" => "Success",
            _ => "Cyan",
        };
        let badge = widgets::network_badge(ui, theme, pos2(right, inner.center().y), &server.network_label, key);
        right = badge.min.x - 8.0;
    }
    widgets::raw_trimmed(ui, pos2(inner.min.x, inner.center().y - 10.0), &server.name, font(14.5, Weight::DisplayBold), solid(theme, "Text"), right - inner.min.x);
    if menu_clicked || header_hit.clicked() {
        actions.push(ChannelAction::ServerMenu);
    }
    widgets::divider(ui, theme, Rect::from_min_size(pos2(header.min.x, header.max.y - 1.0), vec2(header.width() - 1.0, 1.0)));

    let list = Rect::from_min_max(pos2(rect.min.x, header.max.y), pos2(rect.max.x - 1.0, rect.max.y));
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        ui.set_clip_rect(list);
        widgets::scroll(ui, "canais").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = list.min.x + 8.0;
            let width = list.width() - 16.0;
            ui.add_space(10.0);

            // ▾ CANAIS DE TEXTO
            ui.add_space(8.0);
            if category(ui, theme, (left, width), Category { label: "CANAIS DE TEXTO", collapsed: server.text_collapsed, add_tip: "Criar canal de texto", add: ChannelAction::CreateText }, actions) {
                server.text_collapsed = !server.text_collapsed;
            }
            ui.add_space(2.0);
            // O destaque do canal aberto é um só e desliza até ele: o lugar na pintura fica reservado embaixo das linhas.
            let glide = ui.painter().add(egui::Shape::Noop);
            let top = ui.cursor().min.y;
            let mut open_at = None;
            for channel in server.text.iter().filter(|c| !server.text_collapsed || c.selected || c.unread > 0) {
                let (slot, _) = ui.allocate_exact_size(vec2(list.width(), 36.0), Sense::hover());
                let row = Rect::from_min_size(pos2(left, slot.min.y + 1.0), vec2(width, 34.0));
                let response = widgets::hit(ui, row);
                let response = if channel.topic.is_empty() { response } else { response.hint(&channel.topic) };
                let hovered = response.hovered();
                if channel.selected {
                    open_at = Some(row.min.y - top);
                } else if hovered {
                    ui.painter().rect_filled(row, 8.0, solid(theme, "SurfaceHover"));
                }
                let mut right = row.max.x - 8.0;
                if channel.unread > 0 {
                    let text = unread_text(channel.unread);
                    let w = (widgets::text_width(ui, &text, font(10.5, Weight::Bold)) + 10.0).max(18.0);
                    let anchor = Rect::from_min_size(pos2(right - w, row.center().y - 9.0), vec2(0.0, 0.0));
                    widgets::count_badge(ui, theme, gradients, anchor, &text, 18.0, None);
                    right -= w + 6.0;
                }
                if !channel.notify_badge.is_empty() {
                    let r = widgets::text(ui, pos2(right, row.center().y), Align2::RIGHT_CENTER, &channel.notify_badge, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                    right = r.min.x - 6.0;
                }
                // Com o mouse em cima, o nome anda um pouco para a direita.
                let nudge = ui.ctx().animate_bool_with_time(response.id.with("anda"), hovered, crate::theme::tokens::FAST_SECONDS);
                let x = row.min.x + 10.0 + 5.0 * nudge;
                let (hash_key, name_key, weight) = if channel.selected {
                    ("AccentText", "AccentText", Weight::SemiBold)
                } else if channel.unread > 0 {
                    ("TextSubtle", "Text", Weight::SemiBold)
                } else if hovered {
                    ("TextSubtle", "Text", Weight::Regular)
                } else {
                    ("TextSubtle", "TextMuted", Weight::Regular)
                };
                if channel.announcements {
                    widgets::text(ui, pos2(x, row.center().y), Align2::LEFT_CENTER, "📢", font(13.0, Weight::Regular), solid(theme, "Text"));
                } else {
                    widgets::text(ui, pos2(x, row.center().y - 1.0), Align2::LEFT_CENTER, "#", font(18.0, Weight::Regular), solid(theme, hash_key));
                }
                let name_x = x + 16.0 + 8.0;
                widgets::raw_trimmed(ui, pos2(name_x, row.center().y - 9.0), &channel.name, font(14.0, weight), solid(theme, name_key), right - name_x);
                if response.clicked() {
                    actions.push(ChannelAction::OpenText(channel.id.clone()));
                }
                if response.secondary_clicked() {
                    actions.push(ChannelAction::TextMenu(channel.id.clone()));
                }
            }

            if let Some(target) = open_at {
                // Guardado a partir do topo da lista, para a rolagem não fazer o destaque correr atrás.
                let id = ui.scope_id().with(("canal-aberto", &server.name));
                let y = top + ui.ctx().animate_value_with_time(id, target, crate::theme::tokens::MEDIUM_SECONDS);
                let mark = Rect::from_min_size(pos2(left, y), vec2(width, 34.0));
                let bar = Rect::from_min_size(pos2(left, y + 7.0), vec2(3.0, 20.0));
                ui.painter().set(glide, egui::Shape::Vec(vec![egui::Shape::rect_filled(mark, 8.0, solid(theme, "AccentSoft")), egui::Shape::rect_filled(bar, 1.5, solid(theme, "Accent"))]));
            }

            // ▾ CANAIS DE VOZ
            ui.add_space(14.0);
            if category(ui, theme, (left, width), Category { label: "CANAIS DE VOZ", collapsed: server.voice_collapsed, add_tip: "Criar canal de voz", add: ChannelAction::CreateVoice }, actions) {
                server.voice_collapsed = !server.voice_collapsed;
            }
            ui.add_space(2.0);
            for channel in server.voice.iter().filter(|c| !server.voice_collapsed || c.current) {
                ui.add_space(1.0);
                let (slot, _) = ui.allocate_exact_size(vec2(list.width(), 34.0), Sense::hover());
                let row = Rect::from_min_size(pos2(left, slot.min.y), vec2(width, 34.0));
                let response = widgets::hit(ui, row).hint(&channel.hint);
                let hovered = response.hovered();
                if hovered {
                    ui.painter().rect_filled(row, 8.0, solid(theme, "SurfaceHover"));
                }
                let mut right = row.max.x - 8.0;
                if !channel.time_text.is_empty() {
                    let r = widgets::text(ui, pos2(right, row.center().y), Align2::RIGHT_CENTER, &channel.time_text, font(12.0, Weight::SemiBold), solid(theme, "Success"));
                    right = r.min.x - 6.0;
                }
                let count = channel.count_text();
                if !count.is_empty() {
                    let r = widgets::text(ui, pos2(right, row.center().y), Align2::RIGHT_CENTER, &count, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
                    right = r.min.x - 6.0;
                }
                let (glyph_key, name_key, weight) = if channel.current {
                    ("Success", "Success", Weight::SemiBold)
                } else if hovered || !channel.members.is_empty() {
                    ("TextSubtle", "Text", Weight::Regular)
                } else {
                    ("TextSubtle", "TextMuted", Weight::Regular)
                };
                let x = row.min.x + 9.0;
                widgets::text(ui, pos2(x + 8.0, row.center().y), Align2::CENTER_CENTER, channel.glyph(), icon(15.0), solid(theme, glyph_key));
                let name_x = x + 16.0 + 8.0;
                widgets::raw_trimmed(ui, pos2(name_x, row.center().y - 9.0), &channel.name, font(14.0, weight), solid(theme, name_key), right - name_x);
                if response.clicked() {
                    actions.push(ChannelAction::JoinVoice(channel.id.clone()));
                }
                if response.secondary_clicked() {
                    actions.push(ChannelAction::VoiceMenu(channel.id.clone()));
                }
                for member in &channel.members {
                    if voice_member(ui, theme, gradients, left + 22.0, width - 22.0, member).secondary_clicked() {
                        actions.push(ChannelAction::MemberMenu(member.id.clone()));
                    }
                }
                ui.add_space(3.0);
            }
            ui.add_space(12.0);
        });
    });
}

/// O título de um grupo de canais com o + de criar. Devolve se o título foi clicado (recolher ou abrir).
struct Category<'a> {
    label: &'a str,
    collapsed: bool,
    add_tip: &'a str,
    add: ChannelAction,
}

fn category(ui: &mut Ui, theme: &Theme, (left, width): (f32, f32), group: Category, actions: &mut Vec<ChannelAction>) -> bool {
    let Category { label, collapsed, add_tip, add } = group;
    let (slot, _) = ui.allocate_exact_size(vec2(width + 16.0, 26.0), Sense::hover());
    let row = Rect::from_min_size(pos2(left + 2.0, slot.min.y), vec2(width - 2.0, 26.0));
    let add_rect = Rect::from_min_size(pos2(row.max.x - 26.0, row.min.y), vec2(26.0, 26.0));
    let title = Rect::from_min_max(row.min, pos2(add_rect.min.x, row.max.y));
    let response = widgets::hit(ui, title).hint("Recolher ou abrir");
    // O ▾ (▸ recolhido) da Segoe UI: a Inter não tem esse caractere, então o triângulo é desenhado.
    let c = pos2(row.min.x + 3.5, row.center().y);
    let points = if collapsed {
        vec![c + vec2(-2.0, -3.5), c + vec2(2.5, 0.0), c + vec2(-2.0, 3.5)]
    } else {
        vec![c + vec2(-3.5, -2.0), c + vec2(3.5, -2.0), c + vec2(0.0, 2.5)]
    };
    ui.painter().add(egui::Shape::convex_polygon(points, solid(theme, "TextSubtle"), Stroke::NONE));
    widgets::category(ui, theme, pos2(row.min.x + 11.0, row.center().y), label);
    if widgets::icon_button(ui, theme, add_rect, glyph::ADD, 12.0, add_tip).clicked() {
        actions.push(add);
    }
    response.clicked()
}

/// Alguém num canal de voz (`MemberTemplate`): anel verde ao falar, AO VIVO, festa e os ícones de mudo.
fn voice_member(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, left: f32, width: f32, member: &VoiceMember) -> egui::Response {
    let (slot, _) = ui.allocate_exact_size(vec2(width + 22.0 + 16.0, 32.0), Sense::hover());
    let row = Rect::from_min_size(pos2(left, slot.min.y + 1.0), vec2(width, 30.0));
    let response = widgets::hit(ui, row);
    if response.hovered() {
        ui.painter().rect_filled(row, 7.0, solid(theme, "SurfaceHover"));
    }
    let face = Rect::from_min_size(pos2(row.min.x + 6.0, row.center().y - 12.0), vec2(24.0, 24.0));
    let photo = gradients.photo(&member.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &member.name, palette: member.palette, photo, font_size: 10.5 });
    if member.speaking {
        ui.painter().circle_stroke(face.center(), 12.0 + 3.0 - 1.0, Stroke::new(2.0, solid(theme, "Success")));
    }
    // Os ícones da direita, na ordem do XAML: volume mudado, sem som só para você, microfone desligado, fone desligado.
    let mut icons: Vec<(&str, bool)> = Vec::new();
    if member.volume_changed {
        icons.push((glyph::CHANGED_VOLUME, false));
    }
    if member.locally_muted {
        icons.push((glyph::VOLUME, true));
    }
    if member.muted {
        icons.push((glyph::MIC, true));
    }
    if member.deafened {
        icons.push((glyph::HEADPHONES, true));
    }
    let mut right = row.max.x - 6.0;
    for (g, struck) in icons.iter().rev() {
        let cell = Rect::from_min_size(pos2(right - 16.0, row.center().y - 8.0), vec2(16.0, 16.0));
        let key = if *struck { "Danger" } else { "TextSubtle" };
        ui.painter().label(cell.center(), Align2::CENTER_CENTER, *g, icon(12.0), solid(theme, key));
        if *struck {
            ui.painter().line_segment([cell.min + vec2(2.5, 2.5), cell.min + vec2(13.5, 13.5)], Stroke::new(1.7, solid(theme, key)));
        }
        right = cell.min.x - 4.0;
    }
    if !member.time_text.is_empty() {
        let r = widgets::text(ui, pos2(right, row.center().y), Align2::RIGHT_CENTER, &member.time_text, font(11.0, Weight::Regular), solid(theme, "AccentText"));
        right = r.min.x - 6.0;
    }
    let name_x = face.max.x + 9.0;
    let name_key = if member.speaking { "Text" } else { "TextMuted" };
    let name = widgets::raw_trimmed(ui, pos2(name_x, row.center().y - 8.5), &member.name, font(13.0, Weight::Regular), solid(theme, name_key), (right - name_x).min(110.0));
    let mut x = name.max.x;
    if member.live {
        let f = font(9.0, Weight::Bold);
        let w = widgets::text_width(ui, "AO VIVO", f.clone()) + 8.0;
        let pill = Rect::from_min_size(pos2(x + 6.0, row.center().y - 7.5), vec2(w, 15.0));
        ui.painter().rect_filled(pill, 4.0, solid(theme, "Danger"));
        ui.painter().label(pill.center(), Align2::CENTER_CENTER, "AO VIVO", f, Color32::WHITE);
        x = pill.max.x;
    }
    if member.party {
        widgets::text(ui, pos2(x + 6.0, row.center().y), Align2::LEFT_CENTER, glyph::MUSIC, icon(12.0), solid(theme, "TextMuted"));
    }
    if member.hint.is_empty() { response } else { response.hint(&member.hint) }
}

/// O painel "Voz conectada": o sinal, o canal, sair, e os botões de tela, câmera, festa e controle remoto.
/// Devolve onde ficou o botão do mixer.
pub fn voice_dock(ui: &mut Ui, theme: &Theme, rect: Rect, dock: &VoiceDock, actions: &mut Vec<DockAction>) -> Rect {
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), 34.0));
    let leave = Rect::from_min_size(pos2(top.max.x - 30.0, top.center().y - 15.0), vec2(30.0, 30.0));
    if widgets::icon_button(ui, theme, leave, glyph::LEAVE_CALL, 14.0, "Sair da voz").clicked() {
        actions.push(DockAction::Leave);
    }
    let noise = leave.translate(vec2(-32.0, 0.0));
    let (noise_tip, noise_ink) = if dock.noise { ("Supressão de ruído ligada", Some(solid(theme, "AccentText"))) } else { ("Supressão de ruído desligada", None) };
    if widgets::icon_button_ink(ui, theme, noise, "\u{E9D9}", 14.0, noise_tip, noise_ink).clicked() {
        actions.push(DockAction::Noise);
    }
    // O sinal: até 80 ms três barras verdes, até 160 ms duas amarelas, acima uma vermelha; sem medida, cinza.
    let (bars, brush, label) = screenflow_room::call::signal_level(dock.ping);
    let signal = Rect::from_min_size(pos2(top.min.x, top.min.y), vec2(34.0, 34.0));
    let tip = match dock.ping {
        Some(ms) => format!("Ping da voz: {:.0} ms ({label}). É o tempo de ida e volta até quem está no canal com você (a média).", ms.round()),
        None => "Ping da voz: ninguém respondeu ainda (sozinho no canal, ou os outros estão numa versão antiga).".into(),
    };
    widgets::hit(ui, signal).hint(tip);
    let ping_text = dock.ping.map(|ms| format!("{:.0} ms", ms.round())).unwrap_or_else(|| "—".into());
    let canvas = pos2(signal.center().x - 8.0, signal.center().y - 10.0);
    for i in 0..3u8 {
        let h = 4.0 * (i as f32 + 1.0);
        let bar = Rect::from_min_size(pos2(canvas.x + 6.0 * i as f32, canvas.y + 12.0 - h), vec2(4.0, h));
        let fill = if i < bars { solid(theme, brush) } else { fade(theme.solid("Border"), 0.9) };
        ui.painter().rect_filled(bar, 1.0, fill);
    }
    widgets::text(ui, pos2(signal.center().x, canvas.y + 12.0 + 2.0), Align2::CENTER_TOP, &ping_text, font(9.5, Weight::SemiBold), solid(theme, brush));

    let text_x = signal.max.x + 6.0;
    let text_rect = Rect::from_min_max(pos2(text_x, top.min.y), pos2(noise.min.x, top.max.y));
    let open = widgets::hit(ui, text_rect).hint("Abrir a chamada");
    let title = if dock.connecting { "Conectando…" } else { "Voz conectada" };
    widgets::text(ui, pos2(text_x, top.center().y - 16.0), Align2::LEFT_TOP, title, font(12.5, Weight::Bold), solid(theme, "AccentText"));
    widgets::text_trimmed(ui, pos2(text_x, top.center().y + 1.0), &dock.text, font(11.0, Weight::Regular), solid(theme, "TextSubtle"), text_rect.width());
    if open.clicked() {
        actions.push(DockAction::OpenCall);
    }

    // Os quatro botões largos, iguais (`UniformGrid` com 3 de margem de cada lado).
    let row = Rect::from_min_size(pos2(rect.min.x - 3.0, top.max.y + 8.0), vec2(rect.width() + 6.0, 32.0));
    let cell = row.width() / 4.0;
    let screen_tip = if dock.screen_live { "Parar de transmitir a tela" } else { "Transmitir a tela" };
    let camera_tip = if dock.screen_live {
        if dock.camera_live { "Tirar a câmera de junto da tela" } else { "Mandar a câmera junto da tela" }
    } else if dock.camera_live {
        "Desligar a câmera"
    } else {
        "Ligar a câmera"
    };
    let party_tip = if dock.party_live { "Parar a festa de música" } else { "Começar uma festa de música" };
    let buttons = [
        (glyph::SCREEN, dock.screen_live, true, screen_tip, DockAction::Screen),
        (glyph::CAMERA, dock.camera_live, true, camera_tip, DockAction::Camera),
        (glyph::MUSIC, dock.party_live, true, party_tip, DockAction::Party),
        (glyph::MIXER, false, true, "Mixer: voz, transmissões e sons do app", DockAction::Mixer),
    ];
    let mut mixer = Rect::NOTHING;
    for (i, (g, on, enabled, tip, action)) in buttons.into_iter().enumerate() {
        let b = Rect::from_min_size(pos2(row.min.x + cell * i as f32 + 3.0, row.min.y), vec2(cell - 6.0, 32.0));
        if action == DockAction::Mixer {
            mixer = b;
        }
        let response = widgets::hit(ui, b).hint(tip);
        let hovered = response.hovered() && enabled;
        let fill = if on {
            "AccentSoft"
        } else if hovered {
            "SurfaceHover"
        } else {
            "Surface"
        };
        ui.painter().rect_filled(b, 10.0, solid(theme, fill));
        let ink = if on {
            solid(theme, "AccentText")
        } else if hovered {
            solid(theme, "Text")
        } else {
            solid(theme, "TextMuted")
        };
        let ink = if enabled { ink } else { ink.gamma_multiply(0.4) };
        ui.painter().label(b.center(), Align2::CENTER_CENTER, g, icon(14.0), ink);
        if enabled && response.clicked() {
            actions.push(action);
        }
    }
    mixer
}
