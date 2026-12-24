//! A tela "Assistir" (`WatchPage.xaml`): conectar pelo endereço, o que está sendo assistido agora e quem está ao vivo na
//! rede.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, BoxStyle, Lines, Wrap, solid};
use egui::{Align2, Key, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};

/// Quantos endereços recentes aparecem.
const RECENT: usize = 6;

/// A linha embaixo do endereço.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateLine {
    pub text: String,
    /// A cor da bolinha (uma chave do tema).
    pub color: &'static str,
    pub can_cancel: bool,
}

/// O que está sendo assistido agora.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub party: bool,
    pub title: String,
    pub detail: String,
    /// Os três números: o nome e o valor.
    pub stats: [(&'static str, String); 3],
    pub connected: bool,
    /// Mais de uma transmissão aberta.
    pub several: bool,
}

/// Alguém ao vivo na rede.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionCard {
    pub key: String,
    pub name: String,
    pub place: String,
    /// 0: tela, 1: câmera, 2: festa de música.
    pub mode: i32,
    pub mode_text: String,
    pub network: String,
    /// "PIN" ou "Senha"; vazio sem nenhum.
    pub lock: &'static str,
    pub viewers: String,
    pub action: &'static str,
}

#[derive(Clone, Debug, Default)]
pub struct WatchView {
    pub address: String,
    pub state: Option<StateLine>,
    pub recent: Vec<String>,
    pub now: Option<Now>,
    pub sessions: Vec<SessionCard>,
    /// Abrindo uma conexão: o botão fica desligado.
    pub connecting: bool,
    /// As salas estão funcionando (é por elas que se descobre quem está ao vivo).
    pub searching: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchAction {
    Connect(String),
    /// Assistir o cartão daquela chave.
    Join(String),
    Cancel,
    OpenPlayer,
    Leave,
    Arrange,
    LeaveAll,
}

pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut WatchView) -> Vec<WatchAction> {
    let mut actions = Vec::new();
    let full = ui.max_rect();
    widgets::scroll(ui, "assistir").show(ui, |ui| {
        let width = (full.width() - 80.0).min(tokens::CONTENT_MAX_WIDTH);
        let left = full.min.x + ((full.width() - 80.0 - width) / 2.0).max(0.0) + 40.0;
        let top = ui.cursor().min.y + 8.0;
        let area = Rect::from_min_size(pos2(left, top), vec2(width, f32::INFINITY));
        let used = ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            form::page_title(
                ui,
                theme,
                "Assistir",
                "Entre na transmissão de alguém da sua rede (Radmin VPN ou Tailscale) ou do servidor ScreenFlow. Tela, câmera ou festa de música: o player se ajusta sozinho.",
            );
            let row = ui.cursor().min;
            // Numa janela estreita os dois cartões ficam um embaixo do outro.
            let split = width >= 760.0;
            let first = if split { ((width - 22.0) * 1.15 / 2.15).floor() } else { width };
            let left = column(ui, row, first, |ui| connect(ui, theme, gradients, view, &mut actions));
            let (at, second) = if split { (pos2(row.x + first + 22.0, row.y), width - first - 22.0) } else { (pos2(row.x, left.max.y + 22.0), width) };
            let right = column(ui, at, second, |ui| match &view.now {
                Some(now) => self::now(ui, theme, gradients, now, &mut actions),
                None => tips(ui, theme),
            });
            ui.allocate_rect(left.union(right), Sense::hover());
            ui.add_space(34.0);
            sessions(ui, theme, gradients, view, &mut actions);
        });
        ui.allocate_rect(used.response.rect.expand2(vec2(0.0, 32.0)), Sense::hover());
    });
    actions
}

fn column(ui: &mut Ui, at: egui::Pos2, width: f32, body: impl FnOnce(&mut Ui)) -> Rect {
    let mut child = ui.new_child(UiBuilder::new().id_salt(at.x as i32).max_rect(Rect::from_min_size(at, vec2(width, f32::INFINITY))));
    child.spacing_mut().item_spacing = egui::Vec2::ZERO;
    child.set_width(width);
    body(&mut child);
    child.min_rect()
}

fn title(ui: &mut Ui, theme: &Theme, text: &str, bottom: f32) {
    form::paragraph(ui, text, font(tokens::FONT_SIZE_TITLE, Weight::DisplayBold), solid(theme, "Text"), 30.0);
    ui.add_space(bottom);
}

fn muted(ui: &mut Ui, theme: &Theme, text: &str) {
    form::paragraph(ui, text, font(tokens::FONT_SIZE_BODY, Weight::Regular), solid(theme, "TextMuted"), 21.0);
}

fn connect(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &mut WatchView, actions: &mut Vec<WatchAction>) {
    form::card(ui, theme, 0.0, |ui| {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        form::tile(ui, theme, Rect::from_min_size(row.min, vec2(44.0, 44.0)), Tile::Violet, "\u{E71B}", 19.0, 12.0);
        ui.add_space(20.0);
        title(ui, theme, "Conectar pelo endereço", 8.0);
        muted(ui, theme, "Peça o IP para quem está transmitindo (começa com 26 no Radmin VPN e com 100 no Tailscale) ou use o nome do PC no Tailscale.");
        ui.add_space(22.0);
        form::label(ui, theme, "IP ou nome de quem transmite");
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
        let button = Rect::from_min_max(pos2(row.max.x - 146.0, row.min.y), row.max);
        let field = Rect::from_min_max(row.min, pos2(button.min.x - 12.0, row.max.y));
        let style = BoxStyle { placeholder: "26.x.x.x ou 100.x.x.x", font: egui::FontId::monospace(16.0), padding: vec2(14.0, 0.0), password: false };
        let response = widgets::text_box_styled(ui, theme, field, &mut view.address, &style);
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let clicked = ui.add_enabled_ui(!view.connecting, |ui| widgets::primary_button(ui, theme, gradients, button, "Conectar  →", 15.0).clicked()).inner;
        if (enter || clicked) && !view.connecting {
            actions.push(WatchAction::Connect(view.address.clone()));
        }
        if let Some(state) = &view.state {
            ui.add_space(14.0);
            let cancel = if state.can_cancel { 100.0 } else { 0.0 };
            let width = ui.available_width();
            let text = Lines::new(ui, &state.text, Wrap::left(width - 54.0 - cancel, font(13.5, Weight::Regular), solid(theme, "Text"), 20.0));
            let height = (text.height() + 26.0).max(if state.can_cancel { 60.0 } else { 46.0 });
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            widgets::card(ui, theme, rect, 16.0, "CardGlassRaised");
            ui.painter().circle_filled(pos2(rect.min.x + 21.5, rect.center().y), 4.5, solid(theme, state.color));
            let text_h = text.height();
            text.paint(ui.painter(), pos2(rect.min.x + 38.0, rect.center().y - text_h / 2.0));
            if state.can_cancel {
                let button = Rect::from_min_size(pos2(rect.max.x - 15.0 - 88.0, rect.center().y - 17.0), vec2(88.0, 34.0));
                if widgets::button(ui, theme, button, "Cancelar", 14.0).clicked() {
                    actions.push(WatchAction::Cancel);
                }
            }
        }
        if !view.recent.is_empty() {
            ui.add_space(18.0);
            form::caption(ui, theme, "Recentes", 8.0);
            let width = ui.available_width();
            let (mut x, mut y) = (0.0, 0.0);
            let origin = ui.cursor().min;
            for host in view.recent.iter().take(RECENT) {
                let w = widgets::text_width(ui, host, font(12.5, Weight::Medium)) + 26.0;
                if x > 0.0 && x + w > width {
                    (x, y) = (0.0, y + 38.0);
                }
                let r = Rect::from_min_size(origin + vec2(x, y), vec2(w, 30.0));
                let response = widgets::hit(ui, r).hint(format!("Conectar em {host}"));
                let fill = if response.hovered() { "SurfaceHover" } else { "SurfaceRaised" };
                ui.painter().rect(r, 15.0, solid(theme, fill), Stroke::new(1.0, solid(theme, "Border")), StrokeKind::Inside);
                ui.painter().label(r.center(), Align2::CENTER_CENTER, host, font(12.5, Weight::Medium), solid(theme, "TextMuted"));
                if response.clicked() {
                    actions.push(WatchAction::Connect(host.clone()));
                }
                x += w + 8.0;
            }
            ui.allocate_exact_size(vec2(width, y + 38.0), Sense::hover());
        }
    });
}

fn tips(ui: &mut Ui, theme: &Theme) {
    form::card(ui, theme, 0.0, |ui| {
        form::paragraph(ui, "Como entrar", font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"), 22.0);
        ui.add_space(18.0);
        let steps = [
            (Tile::Accent, "Mesma rede do Radmin VPN", "Você e quem transmite precisam estar na mesma rede dentro do Radmin."),
            (Tile::Cyan, "Clique na transmissão ou digite o IP", "Quem está ao vivo aparece logo abaixo, em Na sua rede."),
            (Tile::Violet, "Aproveite", "F ou duplo clique para tela cheia, M para mudo e Esc para sair da tela cheia."),
        ];
        for (i, (tile, title, text)) in steps.into_iter().enumerate() {
            let width = ui.available_width();
            let lines = Lines::new(ui, text, Wrap::left(width - 48.0, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), 17.0));
            let (row, _) = ui.allocate_exact_size(vec2(width, (21.0 + lines.height()).max(34.0) + 16.0), Sense::hover());
            form::tile(ui, theme, Rect::from_min_size(row.min, vec2(34.0, 34.0)), tile, "", 14.0, 17.0);
            let number = (i + 1).to_string();
            ui.painter().label(row.min + vec2(17.0, 17.0), Align2::CENTER_CENTER, number, font(14.0, Weight::Bold), solid(theme, "Text"));
            widgets::text(ui, row.min + vec2(48.0, 0.0), Align2::LEFT_TOP, title, font(14.0, Weight::SemiBold), solid(theme, "Text"));
            lines.paint(ui.painter(), row.min + vec2(48.0, 21.0));
        }
    });
}

fn now(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, now: &Now, actions: &mut Vec<WatchAction>) {
    form::card(ui, theme, 0.0, |ui| {
        let width = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
        let (tile, glyph) = if now.party { (Tile::Pink, "\u{E8D6}") } else { (Tile::Accent, "\u{E7F4}") };
        form::tile(ui, theme, Rect::from_min_size(row.min, vec2(44.0, 44.0)), tile, glyph, 19.0, 12.0);
        let pill = Rect::from_min_size(pos2(row.max.x - 82.0, row.center().y - 13.0), vec2(82.0, 26.0));
        ui.painter().rect_filled(pill, 13.0, solid(theme, "PinkSoft"));
        ui.painter().circle_filled(pos2(pill.min.x + 15.0, pill.center().y), 3.5, solid(theme, "Pink"));
        ui.painter().label(pos2(pill.min.x + 26.0, pill.center().y), Align2::LEFT_CENTER, "Ao vivo", font(12.0, Weight::SemiBold), solid(theme, "Pink"));
        ui.add_space(20.0);
        title(ui, theme, &now.title, 4.0);
        muted(ui, theme, &now.detail);
        ui.add_space(20.0);
        let (row, _) = ui.allocate_exact_size(vec2(width, 72.0), Sense::hover());
        let cell = (width - 20.0) / 3.0;
        for (i, (name, value)) in now.stats.iter().enumerate() {
            let r = Rect::from_min_size(row.min + vec2((cell + 10.0) * i as f32, 0.0), vec2(cell, 72.0));
            widgets::card(ui, theme, r, 16.0, "CardGlassRaised");
            widgets::text(ui, r.min + vec2(15.0, 13.0), Align2::LEFT_TOP, name, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
            widgets::text(ui, r.min + vec2(15.0, 32.0), Align2::LEFT_TOP, value, font(22.0, Weight::DisplayBold), solid(theme, "Text"));
        }
        let mut pair = |ui: &mut Ui, gap: f32, height: f32, labels: (&str, &str), primary: bool, picked: (WatchAction, WatchAction)| {
            ui.add_space(gap);
            let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let first = Rect::from_min_size(row.min, vec2(width - 10.0 - 130.0, height));
            let second = Rect::from_min_max(pos2(row.max.x - 130.0, row.min.y), row.max);
            let one = if primary { widgets::primary_button(ui, theme, gradients, first, labels.0, 14.0) } else { widgets::button(ui, theme, first, labels.0, 14.0) };
            if one.clicked() {
                actions.push(picked.0);
            }
            if widgets::button(ui, theme, second, labels.1, 14.0).clicked() {
                actions.push(picked.1);
            }
        };
        let leave = if now.connected { "Sair" } else { "Cancelar" };
        pair(ui, 20.0, 42.0, ("Abrir o player", leave), true, (WatchAction::OpenPlayer, WatchAction::Leave));
        if now.several {
            pair(ui, 10.0, 38.0, ("Organizar em grade", "Sair de todas"), false, (WatchAction::Arrange, WatchAction::LeaveAll));
            ui.add_space(10.0);
            form::caption(
                ui,
                theme,
                "Várias transmissões abertas: só uma toca o som por vez, a que você clicou por último. Clique em Assistir em outra transmissão para colocá-la na grade.",
                0.0,
            );
        }
    });
}

fn sessions(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &WatchView, actions: &mut Vec<WatchAction>) {
    let width = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    let name = widgets::text(ui, row.left_center(), Align2::LEFT_CENTER, "Na sua rede", font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"));
    let scan = match view.sessions.len() {
        0 if !view.searching => "Busca parada".to_owned(),
        0 => "Procurando…".into(),
        1 => "1 transmissão ao vivo".into(),
        n => format!("{n} transmissões ao vivo"),
    };
    let dot = solid(theme, if view.sessions.is_empty() { "Accent" } else { "Pink" });
    ui.painter().circle_filled(pos2(name.max.x + 20.0, row.center().y + 1.0), 4.0, dot);
    widgets::text(ui, pos2(name.max.x + 32.0, row.center().y + 1.0), Align2::LEFT_CENTER, &scan, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
    ui.add_space(14.0);
    if view.sessions.is_empty() {
        form::card(ui, theme, 0.0, |ui| {
            let width = ui.available_width();
            let text = "Quando alguém da sua rede (ou do servidor) começar uma transmissão, ela aparece aqui sozinha. Se não aparecer, conecte pelo endereço acima.";
            let lines = Lines::new(ui, text, Wrap::left(width - 76.0, font(14.0, Weight::Regular), solid(theme, "TextMuted"), 21.0));
            let (row, _) = ui.allocate_exact_size(vec2(width, (28.0 + lines.height()).max(56.0)), Sense::hover());
            form::tile(ui, theme, Rect::from_min_size(row.min, vec2(56.0, 56.0)), Tile::Blue, "\u{E701}", 24.0, 16.0);
            widgets::text(ui, row.min + vec2(76.0, 0.0), Align2::LEFT_TOP, "Ninguém transmitindo agora", font(16.0, Weight::SemiBold), solid(theme, "Text"));
            lines.paint(ui.painter(), row.min + vec2(76.0, 28.0));
        });
        return;
    }
    let columns = if width >= 1060.0 { 3 } else if width >= 720.0 { 2 } else { 1 };
    let cell = width / columns as f32;
    const HEIGHT: f32 = 252.0;
    for line in view.sessions.chunks(columns) {
        let (row, _) = ui.allocate_exact_size(vec2(width, HEIGHT + 16.0), Sense::hover());
        for (i, session) in line.iter().enumerate() {
            let rect = Rect::from_min_size(row.min + vec2(cell * i as f32, 0.0), vec2(cell - 16.0, HEIGHT));
            if session_card(ui, theme, gradients, rect, session) {
                actions.push(WatchAction::Join(session.key.clone()));
            }
        }
    }
}

fn session_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, session: &SessionCard) -> bool {
    widgets::card(ui, theme, rect, tokens::RADIUS_XL, "CardGlass");
    let inner = rect.shrink(23.0);
    let (tile, glyph) = match session.mode {
        1 => (Tile::Cyan, "\u{E8B8}"),
        2 => (Tile::Pink, "\u{E8D6}"),
        _ => (Tile::Accent, "\u{E7F4}"),
    };
    form::tile(ui, theme, Rect::from_min_size(inner.min, vec2(44.0, 44.0)), tile, glyph, 19.0, 12.0);
    let pill = |ui: &Ui, left: f32, y: f32, glyph: Option<&str>, text: &str, (fill, ink): (&str, &str)| {
        let f = font(12.0, Weight::SemiBold);
        let extra = if glyph.is_some() { 18.0 } else { 0.0 };
        let r = Rect::from_min_size(pos2(left, y), vec2(widgets::text_width(ui, text, f.clone()) + 24.0 + extra, 26.0));
        ui.painter().rect_filled(r, 13.0, solid(theme, fill));
        if let Some(glyph) = glyph {
            ui.painter().label(pos2(r.min.x + 18.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(11.0), solid(theme, ink));
        }
        ui.painter().label(pos2(r.min.x + 12.0 + extra, r.center().y), Align2::LEFT_CENTER, text, f, solid(theme, ink));
        r.max.x + 6.0
    };
    let viewers_w = widgets::text_width(ui, &session.viewers, font(12.0, Weight::SemiBold)) + 24.0;
    pill(ui, inner.max.x - viewers_w, inner.min.y + 9.0, None, &session.viewers, ("SurfaceRaised", "TextMuted"));
    widgets::text_trimmed(ui, inner.min + vec2(0.0, 58.0), &session.name, font(tokens::FONT_SIZE_HEADING, Weight::SemiBold), solid(theme, "Text"), inner.width());
    widgets::text_trimmed(ui, inner.min + vec2(0.0, 84.0), &session.place, egui::FontId::monospace(13.0), solid(theme, "TextMuted"), inner.width());
    let y = inner.min.y + 114.0;
    let mut x = pill(ui, inner.min.x, y, None, &session.mode_text, ("AccentSoft", "AccentText"));
    if !session.network.is_empty() {
        x = pill(ui, x, y, Some("\u{E774}"), &session.network, ("SurfaceRaised", "TextMuted"));
    }
    if !session.lock.is_empty() {
        pill(ui, x, y, Some("\u{E72E}"), session.lock, ("AmberSoft", "Amber"));
    }
    let button = Rect::from_min_max(pos2(inner.min.x, inner.max.y - 42.0), inner.max);
    widgets::primary_button(ui, theme, gradients, button, session.action, 14.0).clicked()
}
