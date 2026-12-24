//! O painel das figurinhas (`StickerPopup` de `ChatPage.xaml`): a busca, Criar e Importar em cima, as abas (recentes,
//! favoritas e os pacotes), a grade e, embaixo, a prévia da figurinha com o mouse em cima. Abre pelo botão da caixa de
//! escrever (em cima dela) ou por "Pacotes de figurinhas" no Início (ao lado do item).

use crate::i18n::tr;
use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::sticker_art::ArtCache;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, BoxStyle, solid};
use egui::{Align2, Color32, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use screenflow_media::sticker_library::{StickerInfo, StickerLibrary, StickerPack};
use uuid::Uuid;

pub const WIDTH: f32 = 456.0;
pub const HEIGHT: f32 = 540.0;
const CELL: f32 = 98.0;

mod g {
    pub const RECENTS: &str = "\u{E81C}";
    pub const FAVORITES: &str = "\u{E734}";
    pub const PACK: &str = "\u{E7B8}";
    pub const ADD: &str = "\u{E710}";
    pub const IMPORT: &str = "\u{E8B5}";
    pub const PLAY: &str = "\u{E768}";
    pub const SOUND: &str = "\u{E767}";
    pub const EMPTY: &str = "\u{E76E}";
}

/// O que foi pedido no painel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StickerAction {
    /// Clicou numa figurinha: ela vai para a caixa de escrever (preparada).
    Pick(String),
    Create,
    Import,
    /// Botão direito numa figurinha, com o pacote aberto.
    Menu(String, Option<Uuid>),
    /// Botão direito na aba de um pacote.
    PackMenu(Uuid),
    /// O botão do som da prévia.
    Sound(String),
}

/// Uma aba do painel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Recents,
    Favorites,
    Pack(StickerPack),
}

impl Tab {
    /// "recentes", "favoritas" ou o id do pacote (para continuar na mesma aba depois de mudar).
    pub fn key(&self) -> String {
        match self {
            Tab::Recents => "recentes".into(),
            Tab::Favorites => "favoritas".into(),
            Tab::Pack(pack) => pack.id.simple().to_string(),
        }
    }

    /// A dica: o nome do pacote, quantas tem e quem criou.
    pub fn hint(&self) -> String {
        match self {
            Tab::Recents => "Recentes".into(),
            Tab::Favorites => "Favoritas".into(),
            Tab::Pack(pack) => {
                let creator = if pack.creator.is_empty() { String::new() } else { format!(" · de {}", pack.creator) };
                format!("{} · {}{creator}", pack.name, count(pack.stickers.len(), "figurinha", "figurinhas"))
            }
        }
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// O que a grade mostra: as figurinhas, o título da seção e o aviso quando está vazia.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub stickers: Vec<StickerInfo>,
    pub title: String,
    pub empty: (String, String),
    pub pack: Option<Uuid>,
}

/// As abas: recentes, favoritas e um por pacote.
pub fn tabs(packs: &[StickerPack]) -> Vec<Tab> {
    let mut tabs = vec![Tab::Recents, Tab::Favorites];
    tabs.extend(packs.iter().cloned().map(Tab::Pack));
    tabs
}

/// A aba que vale: a de antes; sem ela (o pacote foi apagado), as recentes, ou o primeiro pacote quando ainda não usou
/// nenhuma.
pub fn current_key(saved: Option<&str>, tabs: &[Tab], no_recents: bool) -> String {
    if let Some(key) = saved
        && tabs.iter().any(|t| t.key() == key)
    {
        return key.to_owned();
    }
    match tabs.iter().find(|t| matches!(t, Tab::Pack(_))) {
        Some(pack) if no_recents => pack.key(),
        _ => "recentes".into(),
    }
}

/// As figurinhas da aba aberta, ou as da busca quando tem alguma coisa escrita nela.
pub fn content(library: &StickerLibrary, tabs: &[Tab], key: &str, query: &str) -> Content {
    let query = query.trim();
    if !query.is_empty() {
        let stickers = library.search(Some(query));
        return Content {
            title: format!("{} para “{query}”", count(stickers.len(), "figurinha", "figurinhas")),
            stickers,
            empty: ("Nada encontrado".into(), format!("Nenhuma figurinha tem “{query}” no nome, nas etiquetas ou no nome do pacote.")),
            pack: None,
        };
    }
    let tab = tabs.iter().find(|t| t.key() == key).unwrap_or(&Tab::Recents);
    match tab {
        Tab::Recents => {
            let nothing = library.packs().is_empty() && library.favorites().is_empty();
            let empty = if nothing {
                (
                    "Você ainda não tem figurinhas",
                    "Crie a primeira com uma imagem, um GIF, um WebP ou um vídeo (botão Criar), ou importe um pacote (.sfpack) que alguém mandou.",
                )
            } else {
                ("Nenhuma figurinha usada ainda", "As que você mandar aparecem aqui, para achar rápido.")
            };
            Content { stickers: library.recents(), title: "Usadas por último".into(), empty: (empty.0.into(), empty.1.into()), pack: None }
        }
        Tab::Favorites => Content {
            stickers: library.favorites(),
            title: "Favoritas".into(),
            empty: ("Nenhuma favorita ainda".into(), "Clique com o botão direito numa figurinha (aqui ou numa mensagem) e escolha Favoritar.".into()),
            pack: None,
        },
        Tab::Pack(pack) => Content {
            stickers: library.in_pack(pack.id),
            title: tab.hint(),
            empty: ("O pacote está vazio".into(), "Crie uma figurinha com o botão Criar: com este pacote aberto, ela já vem para cá.".into()),
            pack: Some(pack.id),
        },
    }
}

/// "Animada · com som (0:04) · 412 KB · 384×384".
pub fn details(info: &StickerInfo) -> String {
    let kb = ((info.size as f64 / 1024.0).round() as i64).max(1);
    format!("{} · {kb} KB · {}×{}", info.description(), info.width, info.height)
}

/// O estado do painel.
#[derive(Clone, Debug, Default)]
pub struct StickerPanel {
    pub open: bool,
    /// O canto de cima à esquerda do cartão.
    pub at: Pos2,
    pub search: String,
    /// A aba escolhida ("recentes", "favoritas" ou o id do pacote).
    pub tab: Option<String>,
    /// A figurinha da prévia (a última com o mouse em cima) e quando ela começou a tocar.
    pub preview: Option<(String, f64)>,
    /// Um menu ou uma pergunta por cima: clicar fora não fecha.
    pub held: bool,
    /// A figurinha cujo som está tocando.
    pub sound: Option<String>,
    /// Havia uma busca escrita antes deste quadro (Esc limpa a busca antes de fechar).
    was_searching: bool,
    focus: bool,
    /// O quadro em que abriu (o clique que abriu não fecha).
    opened_pass: u64,
}

impl StickerPanel {
    /// Abre com o canto em `at`, na aba de antes, com a busca limpa.
    pub fn open_at(&mut self, ctx: &egui::Context, at: Pos2) {
        self.open = true;
        self.at = at;
        self.search.clear();
        self.preview = None;
        self.focus = true;
        self.opened_pass = ctx.cumulative_pass_nr();
    }
}

/// Desenha o painel (se aberto) por cima de tudo.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, panel: &mut StickerPanel, library: &StickerLibrary, art: &mut ArtCache) -> Vec<StickerAction> {
    let mut actions = Vec::new();
    if !panel.open {
        return actions;
    }
    let screen = ui.ctx().content_rect();
    let at = pos2(panel.at.x.clamp(screen.min.x + 8.0, (screen.max.x - WIDTH - 8.0).max(8.0)), panel.at.y.clamp(screen.min.y + 8.0, (screen.max.y - HEIGHT - 8.0).max(8.0)));
    let area = egui::Area::new(egui::Id::unique("figurinhas"))
        .order(egui::Order::Foreground)
        .fade_in(false)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let (card, _) = ui.allocate_exact_size(vec2(WIDTH, HEIGHT), Sense::click());
            body(ui, theme, gradients, card, Parts { panel, library, art }, &mut actions);
        });
    let pass = ui.ctx().cumulative_pass_nr();
    let clicked_outside = ui.input(|i| i.pointer.any_click()) && !area.response.contains_pointer() && pass != panel.opened_pass;
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if (escape && !panel.held && !panel.search.is_empty()) || (escape && panel.was_searching) {
        panel.search.clear();
    } else if (!panel.held && (clicked_outside || escape)) || actions.iter().any(|a| matches!(a, StickerAction::Pick(_) | StickerAction::Create | StickerAction::Import)) {
        panel.open = false;
    }
    actions
}

/// O painel, a biblioteca e as imagens abertas, juntos para as partes do desenho.
struct Parts<'a> {
    panel: &'a mut StickerPanel,
    library: &'a StickerLibrary,
    art: &'a mut ArtCache,
}

fn body(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, card: Rect, parts: Parts, actions: &mut Vec<StickerAction>) {
    let Parts { panel, library, art } = parts;
    let painter = ui.painter().clone();
    painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(card.translate(vec2(0.0, 8.0)), 18.0, Color32::from_black_alpha(115)).with_blur_width(32.0)));
    painter.rect(card, 18.0, solid(theme, "SurfaceRaised"), Stroke::new(1.0, solid(theme, "BorderStrong")), egui::StrokeKind::Inside);

    // Procurar, criar e importar.
    let row = Rect::from_min_max(card.min + vec2(14.0, 14.0), pos2(card.max.x - 14.0, card.min.y + 14.0 + 36.0));
    let import = Rect::from_min_size(pos2(row.max.x - 36.0, row.min.y), vec2(36.0, 36.0));
    if widgets::icon_button(ui, theme, import, g::IMPORT, 14.0, "Importar: um pacote de figurinhas (.sfpack) ou uma imagem, GIF ou vídeo para virar figurinha").clicked() {
        actions.push(StickerAction::Import);
    }
    let label_w = widgets::text_width(ui, "Criar", font(14.0, Weight::SemiBold));
    let create = Rect::from_min_size(pos2(import.min.x - 6.0 - (14.0 + 12.0 + 7.0 + label_w + 14.0), row.min.y), vec2(14.0 + 12.0 + 7.0 + label_w + 14.0, 36.0));
    if widgets::primary_button(ui, theme, gradients, create, "", 14.0).hint("Criar uma figurinha de uma imagem, GIF, WebP ou vídeo").clicked() {
        actions.push(StickerAction::Create);
    }
    let ink = solid(theme, "OnAccent");
    painter.label(pos2(create.min.x + 14.0 + 6.0, create.center().y), Align2::CENTER_CENTER, g::ADD, icon(12.0), ink);
    painter.label(pos2(create.min.x + 14.0 + 12.0 + 7.0, create.center().y), Align2::LEFT_CENTER, "Criar", font(14.0, Weight::SemiBold), ink);
    let search = Rect::from_min_max(row.min, pos2(create.min.x - 8.0, row.max.y));
    let style = BoxStyle { placeholder: "Procurar pelo nome ou etiqueta", font: font(14.0, Weight::Regular), padding: vec2(12.0, 8.0), password: false };
    panel.was_searching = !panel.search.is_empty();
    let typed = widgets::text_box_styled(ui, theme, search, &mut panel.search, &style);
    if std::mem::take(&mut panel.focus) {
        typed.request_focus();
    }
    // Enter escolhe a primeira que apareceu.
    let first = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

    // Recentes, favoritas e os pacotes.
    let tabs = tabs(&library.packs());
    let key = current_key(panel.tab.as_deref(), &tabs, library.recents().is_empty());
    panel.tab = Some(key.clone());
    let searching = !panel.search.trim().is_empty();
    let strip = Rect::from_min_max(pos2(card.min.x + 10.0, row.max.y + 10.0), pos2(card.max.x - 10.0, row.max.y + 10.0 + 44.0));
    let mut x = strip.min.x + 2.0;
    for tab in &tabs {
        let cell = Rect::from_min_size(pos2(x, strip.min.y), vec2(44.0, 44.0));
        x += 48.0;
        if cell.max.x > strip.max.x {
            break;
        }
        let response = widgets::hit(ui, cell).hint(tab.hint());
        let selected = !searching && tab.key() == key;
        if selected {
            painter.rect(cell, 12.0, solid(theme, "AccentSoft"), Stroke::new(1.5, solid(theme, "AccentBorder")), egui::StrokeKind::Inside);
        } else if response.hovered() {
            painter.rect_filled(cell, 12.0, solid(theme, "SurfaceHover"));
        }
        let cover = match tab {
            Tab::Pack(pack) => pack.cover_id().and_then(|id| art.get(ui.ctx(), library, id)).map(|a| a.textures[0].id()),
            _ => None,
        };
        match cover {
            Some(texture) => {
                painter.image(texture, cell.shrink(5.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                let glyph = match tab {
                    Tab::Recents => g::RECENTS,
                    Tab::Favorites => g::FAVORITES,
                    Tab::Pack(_) => g::PACK,
                };
                painter.label(cell.center(), Align2::CENTER_CENTER, glyph, icon(17.0), solid(theme, "TextMuted"));
            }
        }
        if response.clicked() {
            panel.tab = Some(tab.key());
            panel.search.clear();
        }
        if response.secondary_clicked() && let Tab::Pack(pack) = tab {
            actions.push(StickerAction::PackMenu(pack.id));
        }
    }
    let divider_y = strip.max.y + 8.0;
    widgets::divider(ui, theme, Rect::from_min_size(pos2(card.min.x, divider_y - 1.0), vec2(card.width(), 1.0)));

    // A prévia embaixo.
    let footer = Rect::from_min_max(pos2(card.min.x, card.max.y - 80.0), card.max);
    widgets::divider(ui, theme, Rect::from_min_size(footer.min, vec2(footer.width(), 1.0)));
    let grid = Rect::from_min_max(pos2(card.min.x, divider_y), pos2(card.max.x, footer.min.y));
    let content = content(library, &tabs, &key, &panel.search);
    if let Some(info) = content.stickers.first().filter(|_| first) {
        actions.push(StickerAction::Pick(info.id.clone()));
    }
    if content.stickers.is_empty() {
        empty(ui, theme, grid, &content.empty);
    } else {
        cells(ui, theme, grid, &content, Parts { panel, library, art }, actions);
    }
    if let Some(id) = preview(ui, theme, footer, panel, library, art) {
        actions.push(StickerAction::Sound(id));
    }
}

fn cells(ui: &mut Ui, theme: &Theme, grid: Rect, content: &Content, parts: Parts, actions: &mut Vec<StickerAction>) {
    let Parts { panel, library, art } = parts;
    let now = ui.input(|i| i.time);
    ui.scope_builder(egui::UiBuilder::new().max_rect(grid), |ui| {
        ui.set_clip_rect(grid);
        widgets::scroll(ui, "figurinhas-grade").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let left = grid.min.x + 10.0;
            let width = grid.width() - 16.0;
            ui.add_space(8.0 + 2.0);
            let (title, _) = ui.allocate_exact_size(vec2(grid.width(), 16.0 + 8.0), Sense::hover());
            widgets::text_trimmed(ui, pos2(left + 6.0, title.min.y), &content.title.to_uppercase(), font(11.5, Weight::Bold), solid(theme, "TextSubtle"), width - 6.0);
            let per_row = ((width / (CELL + 4.0)).floor() as usize).max(1);
            for chunk in content.stickers.chunks(per_row) {
                let (line, _) = ui.allocate_exact_size(vec2(grid.width(), CELL + 4.0), Sense::hover());
                for (i, info) in chunk.iter().enumerate() {
                    let cell = Rect::from_min_size(pos2(left + 2.0 + i as f32 * (CELL + 4.0), line.min.y + 2.0), vec2(CELL, CELL));
                    let hint = if info.name.is_empty() { info.description() } else { format!("{} · {}", info.name, info.description()) };
                    let response = widgets::hit(ui, cell).hint(hint);
                    if response.hovered() {
                        ui.painter().rect(cell, 14.0, solid(theme, "SurfaceHover"), Stroke::new(1.5, solid(theme, "AccentBorder")), egui::StrokeKind::Inside);
                        if panel.preview.as_ref().is_none_or(|(id, _)| id != &info.id) {
                            panel.preview = Some((info.id.clone(), now));
                        }
                    }
                    if let Some(a) = art.get(ui.ctx(), library, &info.id) {
                        let texture = &a.textures[0];
                        ui.painter().image(texture.id(), fit(cell.shrink(8.0), texture.resolution_vec2()), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    let mut badge_x = cell.max.x - 5.0;
                    for (show, glyph) in [(info.has_audio(), g::SOUND), (info.animated, g::PLAY)] {
                        if show {
                            let dot = Rect::from_min_size(pos2(badge_x - 20.0, cell.max.y - 5.0 - 20.0), vec2(20.0, 20.0));
                            ui.painter().circle_filled(dot.center(), 10.0, Color32::from_black_alpha(0xB3));
                            ui.painter().label(dot.center() + vec2(0.5, 0.0), Align2::CENTER_CENTER, glyph, icon(9.0), Color32::WHITE);
                            badge_x = dot.min.x - 3.0;
                        }
                    }
                    if response.clicked() {
                        actions.push(StickerAction::Pick(info.id.clone()));
                    }
                    if response.secondary_clicked() {
                        panel.preview = Some((info.id.clone(), now));
                        actions.push(StickerAction::Menu(info.id.clone(), content.pack));
                    }
                }
            }
            ui.add_space(8.0);
        });
    });
}

/// O retângulo da imagem dentro de `cell`, mantendo a proporção.
fn fit(cell: Rect, size: egui::Vec2) -> Rect {
    let scale = (cell.width() / size.x).min(cell.height() / size.y);
    Rect::from_center_size(cell.center(), size * scale)
}

fn empty(ui: &mut Ui, theme: &Theme, grid: Rect, (title, text): &(String, String)) {
    let width = grid.width() - 56.0;
    let title_g = ui.fonts_mut(|f| f.layout(tr(title).into_owned(), font(15.0, Weight::SemiBold), solid(theme, "Text"), width));
    let text_g = ui.fonts_mut(|f| f.layout(tr(text).into_owned(), font(13.0, Weight::Regular), solid(theme, "TextMuted"), width));
    let height = 52.0 + 14.0 + title_g.size().y + 4.0 + text_g.size().y;
    let top = grid.center().y - height / 2.0;
    let tile = Rect::from_center_size(pos2(grid.center().x, top + 26.0), vec2(52.0, 52.0));
    ui.painter().rect_filled(tile, 15.0, solid(theme, "VioletSoft"));
    ui.painter().label(tile.center(), Align2::CENTER_CENTER, g::EMPTY, icon(22.0), solid(theme, "Violet"));
    let y = tile.max.y + 14.0;
    let title_h = title_g.size().y;
    ui.painter().galley(pos2(grid.center().x - title_g.size().x / 2.0, y), title_g, Color32::PLACEHOLDER);
    let mut job = egui::text::LayoutJob::single_section(tr(text).into_owned(), egui::TextFormat::simple(font(13.0, Weight::Regular), solid(theme, "TextMuted")));
    job.wrap.max_width = width;
    job.halign = egui::Align::Center;
    let centered = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(pos2(grid.center().x, y + title_h + 4.0), centered, Color32::PLACEHOLDER);
}

fn preview(ui: &mut Ui, theme: &Theme, footer: Rect, panel: &StickerPanel, library: &StickerLibrary, art: &mut ArtCache) -> Option<String> {
    let (id, started) = panel.preview.as_ref()?;
    let info = library.find(id)?;
    let inner = Rect::from_min_max(footer.min + vec2(14.0, 10.0), footer.max - vec2(14.0, 10.0));
    let face = Rect::from_min_size(pos2(inner.min.x, inner.center().y - 29.0), vec2(58.0, 58.0));
    if let Some(a) = art.get(ui.ctx(), library, id) {
        let elapsed = ((ui.input(|i| i.time) - started) * 1000.0) as i64;
        let texture = a.frame(elapsed);
        ui.painter().image(texture.id(), fit(face, texture.resolution_vec2()), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        if a.animated() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(20));
        }
    }
    let x = face.max.x + 12.0;
    let mut width = inner.max.x - x;
    let cy = inner.center().y;
    let mut sound = None;
    if info.has_audio() {
        let playing = panel.sound.as_ref() == Some(id);
        let tip = if playing { "Pausar o som".to_owned() } else { format!("Tocar o som ({})", screenflow_media::voice_note::clock(info.audio_ms)) };
        if sound_button(ui, theme, Rect::from_center_size(pos2(inner.max.x - 13.0, cy), vec2(26.0, 26.0)), if playing { "\u{E769}" } else { g::PLAY }).hint(tip).clicked() {
            sound = Some(id.clone());
        }
        width -= 34.0;
    }
    let name = if info.name.is_empty() { "Sem nome" } else { &info.name };
    widgets::text_trimmed(ui, pos2(x, cy - 27.0), name, font(14.0, Weight::SemiBold), solid(theme, "Text"), width);
    widgets::text_trimmed(ui, pos2(x, cy - 8.0), &details(&info), font(12.0, Weight::Regular), solid(theme, "TextSubtle"), width);
    widgets::text_trimmed(ui, pos2(x, cy + 9.0), "Clique para preparar · botão direito para mais opções", font(12.0, Weight::Regular), solid(theme, "TextSubtle"), width);
    sound
}

/// O botão redondo de tocar o som (`StickerSoundButton`).
pub fn sound_button(ui: &Ui, theme: &Theme, rect: Rect, glyph: &str) -> egui::Response {
    let response = widgets::hit(ui, rect);
    let opacity = if response.hovered() { 0.86 } else { 1.0 };
    ui.painter().circle_filled(rect.center(), 13.0, solid(theme, "Accent").gamma_multiply(opacity));
    ui.painter().label(rect.center() + vec2(0.5, 0.0), Align2::CENTER_CENTER, glyph, icon(11.0), solid(theme, "OnAccent"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (StickerLibrary, std::path::PathBuf) {
        let folder = std::env::temp_dir().join(format!("sf-figurinhas-{}", Uuid::new_v4()));
        (StickerLibrary::new(&folder), folder)
    }

    #[test]
    fn empty_library_opens_on_recents_with_the_first_steps() {
        let (library, folder) = library();
        let tabs = tabs(&library.packs());
        let key = current_key(None, &tabs, true);
        assert_eq!(key, "recentes");
        let content = content(&library, &tabs, &key, "");
        assert_eq!(content.empty.0, "Você ainda não tem figurinhas");
        assert_eq!(content.title, "Usadas por último");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn demo_library_has_packs_favorites_and_search() {
        let (library, folder) = library();
        let reactions = crate::demo_stickers::fill(&library).expect("pacotes");
        let tabs = tabs(&library.packs());
        assert_eq!(tabs.len(), 4);
        let key = reactions.simple().to_string();
        assert_eq!(current_key(Some(&key), &tabs, false), key);
        assert_eq!(current_key(Some("apagado"), &tabs, false), "recentes");
        let pack = content(&library, &tabs, &key, "");
        assert_eq!(pack.title, "Reações · 7 figurinhas · de Ana Lu");
        assert_eq!(pack.stickers.len(), 7);
        assert_eq!(content(&library, &tabs, "favoritas", "").stickers.len(), 2);
        let found = content(&library, &tabs, &key, "risada");
        assert_eq!(found.title, "1 figurinha para “risada”");
        assert_eq!(found.stickers[0].name, "KKKK");
        let heart = pack.stickers.iter().find(|s| s.animated).expect("o coração");
        assert!(details(heart).starts_with("Animada · "));
        let _ = std::fs::remove_dir_all(folder);
    }
}
