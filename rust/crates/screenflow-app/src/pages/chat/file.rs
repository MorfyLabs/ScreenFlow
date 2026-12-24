//! O cartão de um arquivo do chat: o que ele é, como está o download e o que dá para fazer.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::{ChatAction, FileAct, strips};
use crate::model::FileCard;
use crate::theme::{Theme, tokens};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, Lines, Wrap, solid};
use egui::{Align2, Rect, Ui, pos2, vec2};

const PAD: f32 = 12.0;
const DANGER: &str = "Este tipo de arquivo pode rodar programas no seu PC. O ScreenFlow nunca abre sozinho: só abra se confia em quem mandou.";

pub(super) struct FileBox<'a> {
    card: &'a FileCard,
    width: f32,
    state: Lines,
    danger: Option<Lines>,
}

impl<'a> FileBox<'a> {
    pub fn new(ui: &Ui, theme: &Theme, card: &'a FileCard, width: f32) -> Self {
        let width = width.min(440.0);
        let caption = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
        let ink = solid(theme, if card.state_warning { "Amber" } else { "TextSubtle" });
        let state = Lines::new(ui, &card.state_text, Wrap::left(width - 2.0 * PAD, caption.clone(), ink, 17.0));
        let danger = card.dangerous.then(|| Lines::new(ui, DANGER, Wrap::left(width - 2.0 * PAD - 22.0, caption, solid(theme, "Amber"), 17.0)));
        Self { card, width, state, danger }
    }

    pub fn height(&self) -> f32 {
        let bar = if self.card.progress.is_some() { 14.0 } else { 0.0 };
        11.0 + 42.0 + bar + 8.0 + self.state.height() + self.danger.as_ref().map_or(0.0, |lines| 8.0 + lines.height()) + 11.0
    }

    pub fn show(self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, at: egui::Pos2, actions: &mut Vec<ChatAction>) {
        let card = self.card;
        let rect = Rect::from_min_size(at, vec2(self.width, self.height()));
        let mut act = |act| actions.push(ChatAction::File(card.file.share.clone(), act));
        if widgets::hit(ui, rect).secondary_clicked() {
            act(FileAct::Menu);
        }
        strips::card(ui, theme, rect, "Border");
        let tile = Rect::from_min_size(rect.min + vec2(PAD, 11.0), vec2(42.0, 42.0));
        form::tile(ui, theme, tile, if card.dangerous { Tile::Amber } else { Tile::Accent }, card.glyph, 18.0, 11.0);
        let mut right = rect.max.x - PAD;
        let cy = tile.center().y;
        let buttons = [
            (card.can_cancel, "\u{E711}", "Cancelar (apaga o que já baixou)", FileAct::Cancel),
            (card.can_show, "\u{E838}", "Mostrar na pasta", FileAct::Show),
            (card.can_open, "\u{E8E5}", "Abrir", FileAct::Open),
            (card.can_resume, "\u{E768}", "Continuar de onde parou", FileAct::Resume),
            (card.can_pause, "\u{E769}", "Pausar (continua depois de onde parou)", FileAct::Pause),
            (card.can_download, "\u{E896}", "Baixar (você escolhe a pasta)", FileAct::Download),
        ];
        for (shown, glyph, tip, action) in buttons {
            if !shown {
                continue;
            }
            let button = Rect::from_min_size(pos2(right - 34.0, cy - 17.0), vec2(34.0, 34.0));
            if widgets::icon_button(ui, theme, button, glyph, 14.0, tip).clicked() {
                act(action);
            }
            right -= 36.0;
        }
        if card.can_import {
            let label = "Importar figurinhas";
            let w = widgets::button_width(ui, label, 12.5, 12.0);
            let button = Rect::from_min_size(pos2(right - w, cy - 15.0), vec2(w, 30.0));
            if widgets::button(ui, theme, button, label, 12.5).hint("Põe o pacote nas suas figurinhas (as que você já tem não repetem)").clicked() {
                act(FileAct::Import);
            }
            right -= w + 6.0;
        }
        let x = tile.max.x + 12.0;
        let room = right - 8.0 - x;
        let name = widgets::raw_trimmed(ui, pos2(x, cy - 19.0), &card.file.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), room);
        widgets::hit(ui, name).on_hover_text(card.file.name.as_str());
        let summary = widgets::text_trimmed(ui, pos2(x, cy + 2.0), &card.summary, font(tokens::FONT_SIZE_CAPTION, Weight::Regular), solid(theme, "TextSubtle"), room);
        if card.verified && summary.max.x + 80.0 < right {
            let mark = ui.painter().label(pos2(summary.max.x + 8.0, summary.center().y), Align2::LEFT_CENTER, "\u{E73E}", icon(11.0), solid(theme, "Success"));
            let label = font(tokens::FONT_SIZE_CAPTION, Weight::Regular);
            let text = widgets::text(ui, pos2(mark.max.x + 4.0, summary.center().y), Align2::LEFT_CENTER, "conferido", label, solid(theme, "Success"));
            widgets::hit(ui, mark.union(text)).hint("O SHA-256 bateu: chegou igual ao original.");
        }
        let mut y = tile.max.y;
        if let Some(fraction) = card.progress {
            let bar = Rect::from_min_size(pos2(rect.min.x + PAD, y + 10.0), vec2(self.width - 2.0 * PAD, 4.0));
            form::progress_bar(ui, theme, gradients, bar, fraction, solid(theme, "SurfaceSunken"));
            y += 14.0;
        }
        let height = self.state.height();
        self.state.paint(ui.painter(), pos2(rect.min.x + PAD, y + 8.0));
        y += 8.0 + height;
        if let Some(lines) = self.danger {
            ui.painter().label(pos2(rect.min.x + PAD, y + 9.0), Align2::LEFT_TOP, "\u{E7BA}", icon(13.0), solid(theme, "Amber"));
            lines.paint(ui.painter(), pos2(rect.min.x + PAD + 22.0, y + 8.0));
        }
    }
}
