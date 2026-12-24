//! Assistir dentro do app: o link tocando na própria mensagem (um por vez), numa janela maior, e os vídeos do chat
//! (`ChatPage.Social.cs`, `EmbedPlayerWindow.cs` e `ChatVideoWindow.cs`).

use super::App;
use crate::model::Center;
use crate::ui::app_icon::{self, Badge};
use crate::ui::fonts::{Weight, font};
use crate::ui::paint::Gradients;
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, Wrap, solid};
use crate::web_player::{WebContent, WebEvent, WebParent, WebState, WebView};
use egui::{Align2, Context, Order, Rect, Ui, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2};
use screenflow_room::links::EmbedInfo;
use std::path::PathBuf;
use std::sync::Arc;

/// A altura da barra de cima da janela de um link.
const BAR: f32 = 46.0;

/// O link tocando na própria mensagem.
struct Playing {
    message: String,
    /// A conversa dela: trocar de conversa para o vídeo.
    place: String,
    direct: bool,
    info: EmbedInfo,
    view: Option<Box<dyn WebView>>,
}

struct WebWindow {
    number: u64,
    title: String,
    content: WebContent,
    view: Option<Box<dyn WebView>>,
    full: bool,
}

#[derive(Default)]
pub(super) struct Embeds {
    playing: Option<Playing>,
    /// Onde a mensagem deixou o lugar do player neste quadro.
    spot: Option<Rect>,
    windows: Vec<WebWindow>,
    opened: u64,
    gradients: Gradients,
}

fn pixels(rect: Rect, scale: f32) -> [i32; 4] {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|v| (v * scale).round() as i32)
}

fn waker(ctx: &Context) -> Box<dyn Fn()> {
    let ctx = ctx.clone();
    Box::new(move || ctx.request_repaint_of(ViewportId::ROOT))
}

/// O texto no lugar da página enquanto ela não aparece.
fn status(state: Option<&WebState>) -> String {
    match state {
        Some(WebState::Ready) => String::new(),
        Some(WebState::Failed(problem)) => problem.clone(),
        _ => "Abrindo o player…".into(),
    }
}

impl App {
    /// "Assistir aqui".
    pub(super) fn watch_embed(&mut self, id: &str) {
        let direct = self.in_direct();
        let chat = self.view(direct);
        let Some(info) = chat.messages.iter().find(|m| m.id == id).and_then(|m| m.embed.as_ref()).map(|embed| embed.info.clone()) else { return };
        let place = chat.key.clone();
        self.embeds.playing = Some(Playing { message: id.to_owned(), place, direct, info, view: None });
    }

    pub(super) fn close_embed(&mut self) {
        self.embeds.playing = None;
    }

    /// Passa o player para uma janela maior (e fecha o da mensagem, para não tocar duas vezes).
    pub(super) fn pop_out_embed(&mut self, ctx: &Context) {
        let Some(playing) = self.embeds.playing.take() else { return };
        // Um link por vez na janela maior.
        self.embeds.windows.retain(|window| matches!(window.content, WebContent::Video(_)));
        self.open_web_window(ctx, format!("{} — ScreenFlow", playing.info.title), WebContent::Embed(playing.info));
    }

    pub(super) fn embed_spot(&mut self, rect: Rect) {
        self.embeds.spot = Some(rect);
    }

    /// Assiste um vídeo que já está neste PC.
    pub(super) fn play_video(&mut self, ctx: &Context, path: PathBuf, name: &str) {
        self.open_web_window(ctx, name.to_owned(), WebContent::Video(path));
    }

    fn open_web_window(&mut self, ctx: &Context, title: String, content: WebContent) {
        self.embeds.opened += 1;
        self.embeds.windows.push(WebWindow { number: self.embeds.opened, title, content, view: None, full: false });
        ctx.request_repaint();
    }

    /// Antes de desenhar a conversa: marca a mensagem que está tocando, ou para, se ela saiu da tela.
    pub(super) fn mark_embed(&mut self) {
        self.embeds.spot = None;
        let Some(playing) = &self.embeds.playing else { return };
        let center = if playing.direct { Center::Direct } else { Center::Channel };
        let text = status(playing.view.as_ref().map(|view| view.state()).as_ref());
        let (id, place, direct) = (playing.message.clone(), playing.place.clone(), playing.direct);
        let showing = self.model.center() == center;
        let chat = self.view(direct);
        let embed = chat.messages.iter_mut().find(|m| m.id == id).and_then(|m| m.embed.as_mut()).filter(|_| showing && chat.key == place);
        match embed {
            Some(embed) => embed.playing = Some(text),
            None => self.close_embed(),
        }
    }

    /// Depois de desenhar tudo: põe o player no lugar dele, ou o esconde se algo está por cima.
    pub(super) fn place_embed(&mut self, ctx: &Context) {
        let Some(playing) = &mut self.embeds.playing else { return };
        if playing.view.is_none() {
            playing.view = self.platform.web_view(&WebParent::App, &WebContent::Embed(playing.info.clone()), waker(ctx));
            if playing.view.is_none() {
                self.toasts.push(ToastKind::Warning, "Não deu para abrir o player aqui dentro. Use o link para abrir no navegador.");
                return self.close_embed();
            }
        }
        let spot = self.embeds.spot.filter(|spot| !covered(ctx, *spot));
        let Some(view) = &mut playing.view else { return };
        view.place(spot.map(|spot| pixels(spot, ctx.pixels_per_point())));
        for event in view.events() {
            if let WebEvent::Open(address) = event {
                self.open_address(&address);
            }
        }
    }

    pub(super) fn open_address(&mut self, address: &str) {
        if let Err(problem) = self.platform.open(address) {
            self.toasts.push(ToastKind::Warning, format!("O Windows não abriu o navegador: {problem}"));
        }
    }

    /// As janelas dos vídeos e do link maior.
    pub(super) fn show_web_windows(&mut self, ctx: &Context) {
        if self.embeds.windows.is_empty() {
            return;
        }
        let (theme, platform, gradients) = (&self.shell.theme, &self.platform, &mut self.embeds.gradients);
        let icon = Arc::new(egui::IconData { rgba: app_icon::render(32, solid(theme, "Accent"), Badge::None), width: 32, height: 32 });
        let taskbar = self.store.current.player_in_own_window;
        let (mut addresses, mut closed) = (Vec::new(), Vec::new());
        for window in &mut self.embeds.windows {
            let video = matches!(window.content, WebContent::Video(_));
            let (size, least) = if video { (vec2(1100.0, 700.0), vec2(560.0, 380.0)) } else { (vec2(960.0, 620.0), vec2(420.0, 320.0)) };
            let builder = ViewportBuilder::default().with_title(crate::i18n::tr(&window.title).into_owned()).with_inner_size(size).with_min_inner_size(least).with_icon(icon.clone()).with_taskbar(taskbar);
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("pagina", window.number)), builder, |ui, _| {
                let ctx = ui.ctx().clone();
                let rect = ctx.content_rect();
                if window.view.is_none() {
                    window.view = platform.web_view(&WebParent::Titled(window.title.clone()), &window.content, waker(&ctx));
                }
                let bar = if video || window.full { 0.0 } else { BAR };
                let area = Rect::from_min_max(rect.min + vec2(0.0, bar), rect.max);
                ui.painter().rect_filled(rect, 0.0, solid(theme, "VideoBackground"));
                if let WebContent::Embed(info) = &window.content
                    && bar > 0.0
                    && title_bar(ui, theme, gradients, Rect::from_min_size(rect.min, vec2(rect.width(), BAR)), info.title)
                {
                    addresses.push(info.source.to_string());
                }
                let text = status(window.view.as_ref().map(|view| view.state()).as_ref());
                widgets::Lines::new(ui, &text, Wrap { width: (area.width() - 32.0).clamp(1.0, 460.0), font: font(14.0, Weight::Regular), fill: solid(theme, "VideoText"), center: true, line_height: Some(20.0) })
                    .paint_centered(ui.painter(), area.center());
                if let Some(view) = &mut window.view {
                    view.place(Some(pixels(area, ctx.pixels_per_point())));
                    for event in view.events() {
                        match event {
                            WebEvent::Open(address) => addresses.push(address),
                            WebEvent::Close => closed.push(window.number),
                            WebEvent::FullScreen(on) => {
                                window.full = on;
                                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(on));
                            }
                        }
                    }
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    closed.push(window.number);
                }
            });
        }
        if !closed.is_empty() {
            // A página fecha antes da janela dela.
            self.embeds.windows.retain(|window| !closed.contains(&window.number));
            ctx.request_repaint();
        }
        for address in addresses {
            self.open_address(&address);
        }
    }

    /// Fecha tudo o que está tocando (o app vai sair).
    pub(super) fn close_embeds(&mut self) {
        self.embeds.playing = None;
        self.embeds.windows.clear();
    }
}

/// O nome do vídeo e "Abrir no navegador". Devolve se clicaram.
fn title_bar(ui: &mut Ui, theme: &crate::theme::Theme, _: &mut Gradients, rect: Rect, title: &str) -> bool {
    let label = "Abrir no navegador";
    let w = widgets::button_width(ui, label, 13.0, 12.0);
    let button = Rect::from_min_size(pos2(rect.max.x - 8.0 - w, rect.center().y - 15.0), vec2(w, 30.0));
    widgets::text_trimmed(ui, pos2(rect.min.x + 12.0, rect.center().y - 9.0), title, font(14.0, Weight::SemiBold), solid(theme, "VideoText"), button.min.x - 8.0 - rect.min.x - 12.0);
    let response = widgets::hit(ui, button).on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(button, 10.0, solid(theme, "VideoText").gamma_multiply(if response.hovered() { 0.2 } else { 0.12 }));
    widgets::text(ui, button.center(), Align2::CENTER_CENTER, label, font(13.0, Weight::Medium), solid(theme, "VideoText"));
    response.clicked()
}

/// Um menu, uma janela ou um aviso está por cima deste lugar (a página do WebView2 fica sempre na frente do egui).
fn covered(ctx: &Context, spot: Rect) -> bool {
    ctx.memory(|m| {
        let above = |layer: &egui::LayerId| layer.order >= Order::Middle && m.area_rect(layer.id).is_some_and(|rect| rect.intersect(spot).is_positive());
        m.areas().visible_layer_ids().iter().any(above)
    })
}
