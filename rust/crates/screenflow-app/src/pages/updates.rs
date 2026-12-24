//! A tela "Atualizações" (`UpdatesPage.xaml`): a versão instalada, procurar e instalar com um clique, as novidades e a
//! preferência de procurar sozinho.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::settings::Images;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, Lines, Wrap, solid};
use crate::updates::UpdateState;
use chrono::NaiveDateTime;
use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use screenflow_update::RELEASES_PAGE;

/// O que mudou nesta versão (mostrado quando não há versão nova).
const CURRENT_NOTES: [&str; 2] = [
    "O ScreenFlow está sendo refeito em Rust, com o mesmo visual.",
    "As configurações são as mesmas da versão anterior: nada precisa ser escolhido de novo.",
];

/// O que foi pedido na tela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatesAction {
    Check,
    Install,
    Cancel,
    /// Não avisar mais desta versão.
    Skip,
    /// Procurar sozinho ligado ou desligado (vale e grava na hora).
    Auto(bool),
    /// A página dos releases no navegador.
    OpenReleases,
    /// Os termos de uso no navegador.
    OpenTerms,
    /// Conferir os arquivos do programa e trocar os que estiverem errados.
    Repair,
}

/// O que a tela mostra.
#[derive(Clone, Debug, Default)]
pub struct UpdatesView {
    pub state: UpdateState,
    /// A versão instalada ("2.0.0").
    pub version: String,
    /// Procurar sozinho.
    pub auto: bool,
    /// O tag da versão que a pessoa pulou.
    pub skipped: Option<String>,
    /// A última verificação ("hoje às 12:26"); vazio: nunca.
    pub last_check: String,
}

/// "hoje às 12:26", "ontem às 09:10" ou "18/12/2026 às 20:41".
pub fn friendly(when: NaiveDateTime, now: NaiveDateTime) -> String {
    let today = now.date();
    if when.date() == today {
        when.format("hoje às %H:%M").to_string()
    } else if Some(when.date()) == today.pred_opt() {
        when.format("ontem às %H:%M").to_string()
    } else {
        when.format("%d/%m/%Y às %H:%M").to_string()
    }
}

/// O texto do estado e a cor da bolinha (`Refresh`).
fn status(view: &UpdatesView) -> (String, Color32) {
    let state = &view.state;
    let version = state.available.as_ref().map(|r| r.version.display()).unwrap_or_default();
    let cyan = Color32::from_rgb(0x22, 0xD3, 0xEE);
    if let Some(error) = &state.error {
        (error.clone(), Color32::from_rgb(0xFF, 0xC2, 0x66))
    } else if state.repairing {
        ("Conferindo os arquivos. Se algum estiver errado, o instalador baixa de novo e o ScreenFlow reabre sozinho.".into(), cyan)
    } else if state.installing {
        (format!("Instalando a versão {version}. O ScreenFlow fecha e abre de novo sozinho."), cyan)
    } else if state.checking {
        ("Procurando uma versão nova no GitHub…".into(), cyan)
    } else if let Some(release) = &state.available {
        let text = if view.skipped.as_deref() == Some(release.tag.as_str()) {
            format!("A versão {version} está disponível (você tinha pulado esta).")
        } else {
            format!("A versão {version} está disponível. Atualize com um clique.")
        };
        (text, Color32::from_rgb(0xFF, 0x5C, 0x97))
    } else if view.last_check.is_empty() {
        ("Ainda não procurou por versões novas.".into(), Color32::from_rgb(0xA9, 0xB4, 0xCF))
    } else {
        ("Você está na versão mais recente.".into(), Color32::from_rgb(0x3D, 0xF0, 0xB0))
    }
}

// ───────────────────────── As notas da versão (Markdown simples) ─────────────────────────

/// Um pedaço do texto do release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Heading(String),
    Bullet(String),
    Text(String),
}

/// O texto do release do GitHub em títulos, listas e parágrafos (sem links nem imagens), no máximo 40 linhas.
pub fn notes(markdown: &str) -> Vec<Note> {
    let mut out = Vec::new();
    for raw in markdown.replace('\r', "").split('\n') {
        let raw = raw.trim();
        let line = clean(raw);
        if line.is_empty() || line.starts_with("<!--") || raw.starts_with("![") || line.starts_with("---") {
            continue;
        }
        if out.len() == 40 {
            break;
        }
        out.push(if raw.starts_with('#') {
            Note::Heading(line.trim_start_matches(['#', ' ']).to_string())
        } else if let Some(text) = bullet(raw).and_then(|_| bullet(&line)) {
            Note::Bullet(text.to_string())
        } else {
            Note::Text(line)
        });
    }
    if out.is_empty() {
        out.push(Note::Bullet("Correções e melhorias.".into()));
    }
    out
}

/// O texto de um item de lista ("- ", "* " ou "1. "); `None` se a linha não é um item.
fn bullet(line: &str) -> Option<&str> {
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = if digits > 0 { line[digits..].strip_prefix('.')? } else { line.strip_prefix(['-', '*'])? };
    rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
}

/// Tira a marcação do Markdown que não tem como mostrar aqui (negrito, código, links).
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let link = after.find(']').filter(|&end| end > 0).and_then(|end| {
            let target = after[end + 1..].strip_prefix('(')?;
            let close = target.find(')').filter(|&c| c > 0)?;
            Some((&after[..end], &target[close + 1..]))
        });
        match link {
            Some((label, tail)) => {
                out.push_str(label);
                rest = tail;
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").replace('`', "")
}

// ───────────────────────── O desenho ─────────────────────────

/// Desenha a tela na coluna do conteúdo das Configurações.
pub fn page(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &UpdatesView) -> Vec<UpdatesAction> {
    let mut actions = Vec::new();
    form::page_title(ui, theme, "Atualizações", "O ScreenFlow se atualiza sozinho: baixa o instalador oficial do GitHub, confere o arquivo e reabre na versão nova.");
    hero(ui, theme, gradients, images, view, &mut actions);

    // As novidades (1,5*) e as preferências (*), com 22 no meio; em janela estreita, uma embaixo da outra.
    let width = ui.available_width();
    let stacked = width + 80.0 < 900.0;
    if stacked {
        notes_card(ui, theme, gradients, view, &mut actions);
        preferences(ui, theme, gradients, view, &mut actions);
        return actions;
    }
    let left_w = (width - 22.0) * 0.6;
    let top = ui.cursor().min;
    let mut column = |ui: &mut Ui, x: f32, w: f32, left: bool| {
        let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(x, top.y), vec2(w, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)));
        child.spacing_mut().item_spacing = egui::Vec2::ZERO;
        child.set_width(w);
        if left {
            notes_card(&mut child, theme, gradients, view, &mut actions);
        } else {
            preferences(&mut child, theme, gradients, view, &mut actions);
        }
        child.min_rect().height()
    };
    let a = column(ui, top.x, left_w, true);
    let b = column(ui, top.x + left_w + 22.0, width - left_w - 22.0, false);
    ui.allocate_exact_size(vec2(width, a.max(b)), Sense::hover());
    actions
}

/// O cartão da versão: a logo, o estado, os botões e o andamento do download.
fn hero(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, images: &mut Images, view: &UpdatesView, actions: &mut Vec<UpdatesAction>) {
    let state = &view.state;
    let (text, dot) = status(view);
    let soft = Color32::from_rgb(0xC8, 0xD3, 0xEC);
    let width = ui.available_width();
    let text_x = 32.0 + 64.0 + 20.0;
    let wrap = Wrap { width: width - text_x - 17.0 - 32.0, font: font(14.5, Weight::Regular), fill: soft, center: false, line_height: None };
    let status = Lines::new(ui, &text, wrap);
    let title_h = 34.0;
    let block_h = title_h + 6.0 + status.height();
    let top_h = block_h.max(64.0);
    let progress_h = match (state.installing, state.can_cancel && state.progress < 1.0) {
        (false, _) => 0.0,
        (true, false) => 24.0 + 17.0 + 8.0 + 8.0,
        (true, true) => 24.0 + 17.0 + 8.0 + 8.0 + 12.0 + 32.0,
    };
    let height = 30.0 + top_h + 20.0 + 46.0 + progress_h + 30.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    images.hero(ui, theme, gradients, rect, if state.available.is_some() { 0.32 } else { 0.0 }, true);

    let inner = rect.shrink2(vec2(32.0, 30.0));
    let tile = Rect::from_min_size(pos2(inner.min.x, inner.min.y + (top_h - 64.0) / 2.0), vec2(64.0, 64.0));
    ui.painter().rect(tile, 18.0, Color32::from_rgb(0x0E, 0x17, 0x33), Stroke::new(1.0, Color32::from_rgb(0x2C, 0x3E, 0x78)), egui::StrokeKind::Inside);
    images.logo(ui.painter(), Rect::from_center_size(tile.center(), vec2(40.0, 36.0)), solid(theme, "Accent"), Color32::WHITE);
    let x = rect.min.x + text_x;
    let top = inner.min.y + (top_h - block_h) / 2.0;
    let title = format!("ScreenFlow {}", view.version);
    widgets::text(ui, pos2(x, top + title_h / 2.0), Align2::LEFT_CENTER, &title, font(28.0, Weight::DisplayBold), Color32::WHITE);
    let status_top = top + title_h + 6.0;
    ui.painter().circle_filled(pos2(x + 4.0, status_top + 7.0 + 4.0), 4.0, dot);
    status.paint(ui.painter(), pos2(x + 17.0, status_top));

    // Os botões embaixo do título (a janela das Configurações nunca passa da largura em que ficariam ao lado).
    let y = inner.min.y + top_h + 20.0;
    let check_label = if state.checking { "Procurando…" } else { "Procurar agora" };
    let f = font(14.0, Weight::SemiBold);
    let check = Rect::from_min_size(pos2(x, y), vec2(2.0 + 40.0 + 16.0 + 10.0 + widgets::text_width(ui, check_label, f.clone()), 46.0));
    let enabled = !state.checking && !state.installing;
    let opacity = if enabled { 1.0 } else { 0.5 };
    let response = if enabled { widgets::hit(ui, check) } else { ui.interact(check, ui.scope_id().with("procurar"), Sense::hover()) };
    let fill = if response.hovered() && enabled { Color32::from_rgba_unmultiplied(0x1B, 0x2A, 0x5C, 0x66) } else { Color32::from_rgba_unmultiplied(0x0B, 0x14, 0x30, 0x33) };
    ui.painter().rect(check, 10.0, fill, Stroke::new(1.0, Color32::from_white_alpha(0x40).gamma_multiply(opacity)), egui::StrokeKind::Inside);
    let white = Color32::WHITE.gamma_multiply(opacity);
    ui.painter().label(pos2(check.min.x + 21.0, y + 23.0), Align2::LEFT_CENTER, "\u{E72C}", icon(16.0), white);
    ui.painter().label(pos2(check.min.x + 21.0 + 26.0, y + 23.0), Align2::LEFT_CENTER, check_label, f, white);
    if response.clicked() {
        actions.push(UpdatesAction::Check);
    }
    if let Some(release) = &state.available {
        let label = if state.installing { "Atualizando…".into() } else { format!("Atualizar para a {}", release.version.display()) };
        let f = font(15.0, Weight::SemiBold);
        let install = Rect::from_min_size(pos2(check.max.x + 12.0, y), vec2(44.0 + 16.0 + 10.0 + widgets::text_width(ui, &label, f.clone()), 46.0));
        let clicked = ui
            .add_enabled_ui(!state.installing, |ui| widgets::primary_button(ui, theme, gradients, install, "", 15.0).clicked())
            .inner;
        let ink = solid(theme, "OnAccent").gamma_multiply(if state.installing { 0.5 } else { 1.0 });
        ui.painter().label(pos2(install.min.x + 22.0, y + 23.0), Align2::LEFT_CENTER, "\u{E896}", icon(16.0), ink);
        ui.painter().label(pos2(install.min.x + 22.0 + 26.0, y + 23.0), Align2::LEFT_CENTER, label, f, ink);
        if clicked && !state.installing {
            actions.push(UpdatesAction::Install);
        }
    }
    if !state.installing {
        ui.add_space(form::STACK_GAP);
        return;
    }
    let y = y + 46.0 + 24.0;
    let done = state.progress >= 1.0;
    let text = if done { "Download conferido. Abrindo o instalador…" } else { "Baixando o instalador oficial…" };
    widgets::text(ui, pos2(inner.min.x, y + 8.5), Align2::LEFT_CENTER, text, font(14.0, Weight::Regular), soft);
    widgets::text(ui, pos2(inner.max.x, y + 8.5), Align2::RIGHT_CENTER, &percent(state.progress), font(14.0, Weight::Bold), Color32::WHITE);
    form::progress_bar(ui, theme, gradients, Rect::from_min_size(pos2(inner.min.x, y + 25.0), vec2(inner.width(), 8.0)), state.progress as f32, Color32::from_white_alpha(0x33));
    if state.can_cancel && !done {
        let f = font(14.0, Weight::SemiBold);
        let cancel = Rect::from_min_size(pos2(inner.min.x, y + 25.0 + 8.0 + 12.0), vec2(widgets::text_width(ui, "Cancelar", f) + 28.0 + 2.0, 32.0));
        if widgets::button(ui, theme, cancel, "Cancelar", 14.0).hint("Para o download. Nada é instalado.").clicked() {
            actions.push(UpdatesAction::Cancel);
        }
    }
    ui.add_space(form::STACK_GAP);
}

/// A porcentagem como o "P0" do .NET em pt-BR ("37%").
fn percent(fraction: f64) -> String {
    format!("{}%", (fraction.clamp(0.0, 1.0) * 100.0).round() as i32)
}

fn notes_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &UpdatesView, actions: &mut Vec<UpdatesAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        let release = view.state.available.as_ref();
        let version = release.map_or(view.version.clone(), |r| r.version.display());
        let row = form::card_title(ui, theme, Tile::Violet, "\u{E789}", &format!("Novidades da versão {version}"), 18.0);
        if release.is_some() {
            pill(ui, theme, pos2(row.max.x, row.center().y), "Nova", "PinkSoft", "Pink");
        }
        let items = match release {
            None => CURRENT_NOTES.iter().map(|n| Note::Bullet(n.to_string())).collect(),
            Some(r) if r.notes.trim().is_empty() => notes(&format!("Veja as novidades em {RELEASES_PAGE}")),
            Some(r) => notes(&r.notes),
        };
        for (i, item) in items.iter().enumerate() {
            match item {
                Note::Heading(text) => {
                    if i > 0 {
                        ui.add_space(12.0);
                    }
                    form::paragraph(ui, text, font(14.0, Weight::Bold), solid(theme, "Text"), 21.0);
                    ui.add_space(8.0);
                }
                Note::Bullet(text) => {
                    let lines = Lines::new(ui, text, Wrap::left(ui.available_width() - 21.0, font(14.0, Weight::Regular), solid(theme, "Text"), 21.0));
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), lines.height() + 10.0), Sense::hover());
                    let dot = Rect::from_min_size(rect.min + vec2(2.0, 7.0), vec2(7.0, 7.0));
                    gradients.fill(ui.painter(), theme, "BrandGradient", dot, 3.5);
                    lines.paint(ui.painter(), pos2(rect.min.x + 21.0, rect.min.y));
                }
                Note::Text(text) => {
                    form::paragraph(ui, text, font(13.5, Weight::Regular), solid(theme, "TextMuted"), 21.0);
                    ui.add_space(8.0);
                }
            }
        }
        if release.is_some() && !view.state.installing {
            ui.add_space(14.0);
            if form::link(ui, theme, "Pular esta versão", 14.0).clicked() {
                actions.push(UpdatesAction::Skip);
            }
        }
    });
}

fn preferences(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, view: &UpdatesView, actions: &mut Vec<UpdatesAction>) {
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::card_title(ui, theme, Tile::Cyan, "\u{EA8F}", "Avisos", 18.0);
        let mut auto = view.auto;
        if form::switch(ui, theme, gradients, &mut auto, "Procurar sozinho (ao abrir e a cada 6 horas) e avisar no sininho", form::FIELD_GAP + 18.0) {
            actions.push(UpdatesAction::Auto(auto));
        }
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        widgets::divider(ui, theme, line);
        ui.add_space(18.0);
        let last = if view.last_check.is_empty() { "Nunca" } else { &view.last_check };
        form::fact_row(ui, theme, "Última verificação", last, 10.0);
        form::fact_row(ui, theme, "Versão instalada", &view.version, 0.0);
    });
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::paragraph(ui, "Reparar arquivos", font(16.0, Weight::SemiBold), solid(theme, "Text"), 20.0);
        ui.add_space(8.0);
        form::paragraph(
            ui,
            "Deu erro ou o app está estranho? Confere todos os arquivos do programa e troca os que estiverem faltando ou corrompidos. As suas configurações ficam como estão.",
            font(13.5, Weight::Regular),
            solid(theme, "TextMuted"),
            20.0,
        );
        ui.add_space(10.0);
        let label = if view.state.repairing { "Reparando…" } else { "Reparar arquivos" };
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let rect = Rect::from_min_size(line.min, vec2(widgets::button_width(ui, label, 13.5, 16.0), 38.0));
        let idle = !view.state.installing && !view.state.checking;
        ui.add_enabled_ui(idle, |ui| {
            if widgets::button(ui, theme, rect, label, 13.5).clicked() && idle {
                actions.push(UpdatesAction::Repair);
            }
        });
    });
    form::card(ui, theme, form::STACK_GAP, |ui| {
        form::paragraph(ui, "Como funciona", font(16.0, Weight::SemiBold), solid(theme, "Text"), 20.0);
        ui.add_space(8.0);
        form::paragraph(
            ui,
            "Ao atualizar, uma transmissão ou player aberto é encerrado, o instalador roda sem perguntar nada e o ScreenFlow abre de novo na versão nova. As suas configurações ficam como estão.",
            font(13.5, Weight::Regular),
            solid(theme, "TextMuted"),
            20.0,
        );
        ui.add_space(12.0);
        if form::link(ui, theme, "Ver todas as versões no GitHub", 14.0).clicked() {
            actions.push(UpdatesAction::OpenReleases);
        }
        ui.add_space(8.0);
        if form::link(ui, theme, "Termos de uso e privacidade", 14.0).clicked() {
            actions.push(UpdatesAction::OpenTerms);
        }
    });
}

/// Um selo (`Pill`) encostado na direita de `right`, na altura dele.
fn pill(ui: &Ui, theme: &Theme, right: egui::Pos2, label: &str, fill: &str, ink: &str) {
    let f = font(12.0, Weight::SemiBold);
    let w = widgets::text_width(ui, label, f.clone()) + 22.0 + 2.0;
    let rect = Rect::from_min_size(pos2(right.x - w, right.y - 12.5), vec2(w, 25.0));
    widgets::pill(ui, rect, solid(theme, fill), solid(theme, fill));
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, label, f, solid(theme, ink));
}

#[cfg(test)]
mod tests {
    use super::*;
    use screenflow_update::release::{ReleaseInfo, Version};

    #[test]
    fn release_notes_become_titles_lists_and_text() {
        let text = "## Novidades\r\n- Melhorias no [player](https://x)\n* **Ajustes** no `visual`\n1. Um\n10.  Dez\n\n<!-- nota -->\n![foto](y)\n---\nTexto solto [sem link]\n#Correções";
        assert_eq!(
            notes(text),
            vec![
                Note::Heading("Novidades".into()),
                Note::Bullet("Melhorias no player".into()),
                Note::Bullet("Ajustes no visual".into()),
                Note::Bullet("Um".into()),
                Note::Bullet("Dez".into()),
                Note::Text("Texto solto [sem link]".into()),
                Note::Heading("Correções".into()),
            ]
        );
        assert_eq!(notes(" \n\n"), vec![Note::Bullet("Correções e melhorias.".into())]);
        assert_eq!(notes(&"- a\n".repeat(100)).len(), 40);
        // O que não é item continua texto.
        assert_eq!(notes("-sem espaço"), vec![Note::Text("-sem espaço".into())]);
        assert_eq!(notes("1.5 é uma versão"), vec![Note::Text("1.5 é uma versão".into())]);
        assert_eq!(clean("a [b][c](d) [](e) [f]() **g**"), "a [b]c [](e) [f]() g");
    }

    #[test]
    fn the_last_check_reads_like_the_csharp_one() {
        let at = |text: &str| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        let now = at("2026-12-21 12:30");
        assert_eq!(friendly(at("2026-12-21 08:05"), now), "hoje às 08:05");
        assert_eq!(friendly(at("2026-12-20 23:59"), now), "ontem às 23:59");
        assert_eq!(friendly(at("2026-12-19 10:00"), now), "19/12/2026 às 10:00");
    }

    #[test]
    fn the_status_line_follows_the_state() {
        let mut view = UpdatesView { version: "2.0.0".into(), ..Default::default() };
        assert_eq!(status(&view).0, "Ainda não procurou por versões novas.");
        view.last_check = "hoje às 08:05".into();
        assert_eq!(status(&view).0, "Você está na versão mais recente.");
        view.state.available = Some(ReleaseInfo {
            version: Version::new(2, 1, 0),
            tag: "v2.1.0".into(),
            name: String::new(),
            notes: String::new(),
            installer_url: None,
            installer_name: None,
            installer_size: 0,
            sha256_url: None,
        });
        assert_eq!(status(&view).0, "A versão 2.1.0 está disponível. Atualize com um clique.");
        view.skipped = Some("v2.1.0".into());
        assert_eq!(status(&view).0, "A versão 2.1.0 está disponível (você tinha pulado esta).");
        view.state.checking = true;
        assert!(status(&view).0.starts_with("Procurando"));
        view.state.installing = true;
        assert!(status(&view).0.starts_with("Instalando a versão 2.1.0."));
        view.state.error = Some("sem internet".into());
        assert_eq!(status(&view).0, "sem internet");
        assert_eq!(percent(0.374), "37%");
    }
}
