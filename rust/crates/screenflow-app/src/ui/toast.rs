//! Os avisos rápidos no canto de baixo à direita (`Toast` de `MainWindow.xaml.cs`): uma barra e um ícone na cor do tipo, o
//! texto, um link opcional e o botão de fechar. Somem sozinhos (5 s, ou 9 s com link), menos com o mouse em cima.

use crate::i18n::PainterTr as _;
use super::fonts::{Weight, font, icon};
use super::widgets::{self, Lines, Wrap, solid};
use crate::theme::Theme;
use egui::epaint::RectShape;
use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

/// O tipo do aviso: muda a cor e o ícone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl ToastKind {
    fn look(self) -> (&'static str, &'static str) {
        match self {
            ToastKind::Success => ("\u{E73E}", "Success"),
            ToastKind::Warning => ("\u{E7BA}", "Warning"),
            ToastKind::Error => ("\u{EA39}", "Danger"),
            ToastKind::Info => ("\u{E946}", "Cyan"),
        }
    }
}

const WIDTH: f32 = 400.0;
const MAX_VISIBLE: usize = 4;
const FADE_IN: f64 = 0.22;
const SLIDE_IN: f64 = 0.4;
const FADE_OUT: f64 = 0.18;
/// A largura do texto: sem as bordas, as margens, a barra, o ícone e o botão de fechar.
const TEXT_WIDTH: f32 = WIDTH - 2.0 - 28.0 - (4.0 + 14.0) - (16.0 + 12.0) - (10.0 + 28.0 - 6.0);

struct Toast<A> {
    id: u64,
    kind: ToastKind,
    message: String,
    /// O link e o que ele faz.
    action: Option<(String, A)>,
    /// Quando apareceu (no relógio do egui) e quando some.
    born: Option<f64>,
    until: f64,
    leaving: Option<f64>,
}

/// Os avisos na tela. `A`: o que o link de um aviso pede ao app.
pub struct Toasts<A> {
    items: Vec<Toast<A>>,
    next: u64,
    /// Sem animação de entrada (as fotos).
    pub still: bool,
}

impl<A> Default for Toasts<A> {
    fn default() -> Self {
        Toasts { items: Vec::new(), next: 0, still: false }
    }
}

/// Os segundos que um aviso fica.
fn seconds(with_action: bool) -> f64 {
    if with_action { 9.0 } else { 5.0 }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl<A: Clone> Toasts<A> {
    pub fn push(&mut self, kind: ToastKind, message: impl Into<String>) {
        self.add(kind, message.into(), None);
    }

    pub fn push_with(&mut self, kind: ToastKind, message: impl Into<String>, link: &str, action: A) {
        self.add(kind, message.into(), Some((link.into(), action)));
    }

    fn add(&mut self, kind: ToastKind, message: String, action: Option<(String, A)>) {
        self.items.push(Toast { id: self.next, kind, message, action, born: None, until: 0.0, leaving: None });
        self.next += 1;
        if self.items.len() > MAX_VISIBLE {
            self.items.remove(0);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Desenha por cima de tudo; devolve o que os links clicados pediram.
    pub fn show(&mut self, ui: &mut Ui, theme: &Theme) -> Vec<A> {
        let mut picked = Vec::new();
        let now = ui.input(|i| i.time);
        self.items.retain(|t| t.leaving.is_none_or(|at| now - at < FADE_OUT));
        if self.items.is_empty() {
            return picked;
        }
        let screen = ui.ctx().content_rect();
        let mut bottom = screen.max.y - 26.0;
        let still = self.still;
        let mut animating = false;
        for toast in self.items.iter_mut().rev() {
            let born = *toast.born.get_or_insert_with(|| {
                toast.until = now + seconds(toast.action.is_some());
                now
            });
            let message = Lines::new(ui, &toast.message, Wrap::left(TEXT_WIDTH, font(13.5, Weight::Regular), solid(theme, "Text"), 21.0));
            let message_h = message.height();
            let link_h = if toast.action.is_some() { 8.0 + 17.0 } else { 0.0 };
            let text_h = message_h + link_h;
            let height = text_h.max(24.0) + 24.0 + 2.0;
            let age = now - born;
            // Entra pelo canto, passa um pouco do lugar e volta.
            let arrived = egui::emath::easing::back_out((age / SLIDE_IN).clamp(0.0, 1.0) as f32);
            let (mut opacity, mut slide) = (ease_out(age / FADE_IN), f64::from((WIDTH + 28.0) * (1.0 - arrived)));
            if still {
                (opacity, slide) = (1.0, 0.0);
            }
            if let Some(at) = toast.leaving {
                opacity *= 1.0 - ((now - at) / FADE_OUT).clamp(0.0, 1.0);
            }
            animating |= age < SLIDE_IN || toast.leaving.is_some();
            let rect = Rect::from_min_size(pos2(screen.max.x - 28.0 - WIDTH + slide as f32, bottom - height), vec2(WIDTH, height));
            bottom = rect.min.y - 10.0;
            let area = egui::Area::new(egui::Id::unique(("aviso-rapido", toast.id)))
                .order(egui::Order::Tooltip)
                .fade_in(false)
                .constrain(false)
                .fixed_pos(rect.min)
                .show(ui.ctx(), |ui| {
                    ui.set_opacity(opacity as f32);
                    let (_, block) = ui.allocate_exact_size(rect.size(), Sense::click());
                    let painter = ui.painter();
                    painter.add(Shape::Rect(RectShape::filled(rect.translate(vec2(0.0, 6.0)), 14.0, Color32::from_black_alpha(89)).with_blur_width(24.0)));
                    painter.rect(rect, 14.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);
                    let (glyph, key) = toast.kind.look();
                    let ink = solid(theme, key);
                    if !still {
                        // Embaixo, o tempo que falta.
                        let left = ((toast.until - now) / seconds(toast.action.is_some())).clamp(0.0, 1.0) as f32;
                        let track = Rect::from_min_size(pos2(rect.min.x + 14.0, rect.max.y - 4.0), vec2((rect.width() - 28.0) * left, 3.0));
                        painter.rect_filled(track, 1.5, ink);
                    }
                    let inner = rect.shrink2(vec2(15.0, 13.0));
                    painter.rect_filled(Rect::from_min_max(inner.min + vec2(0.0, 1.0), pos2(inner.min.x + 4.0, inner.max.y - 1.0)), 2.0, ink);
                    painter.label(pos2(inner.min.x + 18.0 + 8.0, inner.min.y + 2.0 + 8.0), Align2::CENTER_CENTER, glyph, icon(16.0), ink);
                    let x = inner.min.x + 18.0 + 28.0;
                    let top = inner.center().y - text_h / 2.0;
                    message.paint(painter, pos2(x, top));
                    let mut leave = false;
                    if let Some((label, action)) = &toast.action {
                        let f = font(14.0, Weight::SemiBold);
                        if widgets::link(ui, theme, pos2(x, top + message_h + 8.0), Align2::LEFT_TOP, label, f).clicked() {
                            picked.push(action.clone());
                            leave = true;
                        }
                    }
                    let close = Rect::from_min_size(pos2(inner.max.x + 6.0 - 28.0, inner.min.y - 4.0), vec2(28.0, 28.0));
                    leave |= widgets::icon_button(ui, theme, close, "\u{E711}", 10.0, "Fechar").clicked();
                    (leave, block.contains_pointer())
                });
            let (leave, hovered) = area.inner;
            if hovered && now >= toast.until {
                // Com o mouse em cima, espera de novo o tempo inteiro.
                toast.until = now + seconds(toast.action.is_some());
            }
            animating |= toast.leaving.is_none();
            if toast.leaving.is_none() && (leave || now >= toast.until) {
                toast.leaving = Some(now);
                animating = true;
            }
        }
        if animating && !still {
            ui.ctx().request_repaint();
        } else if let Some(next) = self.items.iter().map(|t| t.until).min_by(f64::total_cmp) {
            ui.ctx().request_repaint_after_secs((next - now).max(0.0) as f32 + 0.02);
        }
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Mode;

    /// Um quadro do egui no segundo `time`, com o ponteiro onde o teste quiser.
    fn frame(ctx: &egui::Context, toasts: &mut Toasts<u8>, time: f64, events: Vec<egui::Event>) -> Vec<u8> {
        let theme = Theme::new(Mode::Dark, None);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut picked = Vec::new();
        let _ = ctx.run_ui(input, |ui| picked.extend(toasts.show(ui, &theme)));
        picked
    }

    fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]]
    }

    #[test]
    fn toasts_leave_on_their_own() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::ui::fonts::definitions(None));
        let mut toasts = Toasts::default();
        toasts.push(ToastKind::Success, "Salvo.");
        toasts.push_with(ToastKind::Info, "Saiu uma versão.", "Ver novidades", 7);
        frame(&ctx, &mut toasts, 0.0, vec![]);
        frame(&ctx, &mut toasts, 4.9, vec![]);
        assert_eq!(toasts.items.len(), 2);
        frame(&ctx, &mut toasts, 5.1, vec![]);
        frame(&ctx, &mut toasts, 5.4, vec![]);
        assert_eq!(toasts.items.len(), 1, "o sem link sai em 5 s");
        frame(&ctx, &mut toasts, 9.1, vec![]);
        frame(&ctx, &mut toasts, 9.4, vec![]);
        assert!(toasts.is_empty(), "o com link sai em 9 s");
    }

    #[test]
    fn only_four_stay_on_screen() {
        let mut toasts: Toasts<u8> = Toasts::default();
        for i in 0..6 {
            toasts.push(ToastKind::Info, format!("aviso {i}"));
        }
        assert_eq!(toasts.items.len(), MAX_VISIBLE);
        assert_eq!(toasts.items[0].message, "aviso 2");
    }

    #[test]
    fn the_link_and_the_mouse() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::ui::fonts::definitions(None));
        let mut toasts = Toasts::default();
        toasts.push_with(ToastKind::Info, "Saiu uma versão.", "Ver", 7);
        frame(&ctx, &mut toasts, 0.0, vec![]);
        // Uma linha de texto (21) e o link (8 + 17): 72 de altura, com o link 13 acima da borda de baixo.
        let link = pos2(1000.0 - 28.0 - 400.0 + 15.0 + 18.0 + 28.0 + 8.0, 700.0 - 26.0 - 13.0 - 8.0);
        frame(&ctx, &mut toasts, 1.0, vec![egui::Event::PointerMoved(link)]);
        // Com o mouse em cima não some.
        frame(&ctx, &mut toasts, 9.5, vec![]);
        frame(&ctx, &mut toasts, 10.0, vec![]);
        assert_eq!(toasts.items.len(), 1);
        let mut picked = Vec::new();
        for (i, events) in click(link).into_iter().enumerate() {
            picked.extend(frame(&ctx, &mut toasts, 10.1 + i as f64 * 0.1, events));
        }
        assert_eq!(picked, vec![7]);
        frame(&ctx, &mut toasts, 10.6, vec![]);
        assert!(toasts.is_empty(), "o link fecha o aviso");
    }
}
