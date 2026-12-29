//! O Início (`HomePage.xaml`): os amigos com as abas Disponível, Todos, Pendente, Transmissões e Adicionar amigo, a busca,
//! e a coluna "Ativo agora" à direita.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::model::{FriendRow, FriendState, Home, HomeSection, HomeTab, StreamRow, Suggestion, unread_text};
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, glyph, solid};
use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

/// Largura da coluna "Ativo agora".
pub const ACTIVE_WIDTH: f32 = 300.0;

/// O que a pessoa pediu no Início.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeAction {
    Tab(HomeTab),
    Message(String),
    Watch(String),
    More(String),
    Accept(String),
    End(String),
    Unblock(String),
    SendRequest(String),
    /// Transmitir para o app todo.
    Broadcast,
}

/// As linhas da lista, conforme a aba.
#[derive(Clone, Debug)]
pub enum Rows<'a> {
    Friends(Vec<&'a FriendRow>),
    Streams(Vec<&'a StreamRow>),
    Suggestions(Vec<&'a Suggestion>),
}

/// O que a lista mostra: o título, as linhas e o aviso de vazio (título e texto).
#[derive(Clone, Debug)]
pub struct Listing<'a> {
    pub header: String,
    pub rows: Rows<'a>,
    pub empty: Option<(&'static str, &'static str)>,
}

fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// Monta a lista da aba (`HomePage.Refresh`).
pub fn listing(home: &Home) -> Listing<'_> {
    let filter = home.search.trim().to_lowercase();
    let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    let friends: Vec<&FriendRow> = home.friends.iter().filter(|f| f.is_friend()).collect();
    match home.tab {
        HomeTab::Available | HomeTab::All => {
            let all = home.tab == HomeTab::All;
            let mut list: Vec<&FriendRow> = friends.iter().copied().filter(|f| (all || f.online) && matches(&f.name)).collect();
            list.sort_by(|a, b| b.online.cmp(&a.online).then(b.live.cmp(&a.live)).then(by_name(&a.name, &b.name)));
            let header = if all { format!("Todos os amigos — {}", list.len()) } else { format!("Online — {}", list.len()) };
            let empty = list.is_empty().then_some({
                if friends.is_empty() {
                    ("Nenhum amigo ainda", "Peça amizade a alguém das suas salas na aba Adicionar amigo. Quando a pessoa aceitar, ela fica aqui.")
                } else if !filter.is_empty() {
                    ("Ninguém com esse nome", "Confira o nome ou limpe a busca.")
                } else {
                    ("Nenhum amigo online agora", "Quando um amigo abrir o ScreenFlow numa das suas redes, ele aparece aqui.")
                }
            });
            Listing { header, rows: Rows::Friends(list), empty }
        }
        HomeTab::Pending => {
            let mut list: Vec<&FriendRow> = home.friends.iter().filter(|f| !f.is_friend() && matches(&f.name)).collect();
            let rank = |f: &FriendRow| match f.state {
                FriendState::Incoming => 0,
                FriendState::Outgoing => 1,
                _ => 2,
            };
            list.sort_by(|a, b| rank(a).cmp(&rank(b)).then(by_name(&a.name, &b.name)));
            let header = format!("Pendentes — {}", list.len());
            let empty = list
                .is_empty()
                .then_some(("Nenhum pedido pendente", "Pedidos de amizade recebidos e enviados aparecem aqui, junto com quem você bloqueou."));
            Listing { header, rows: Rows::Friends(list), empty }
        }
        HomeTab::Streams => {
            let list: Vec<&StreamRow> = home.streams.iter().filter(|s| matches(&s.name)).collect();
            let header = format!("Transmissões encontradas na rede agora — {}", list.len());
            let empty = list.is_empty().then_some((
                "Ninguém está transmitindo agora",
                "Quando alguém das suas redes (Radmin, Tailscale ou servidores) começar a transmitir, aparece aqui com o selo da rede.",
            ));
            Listing { header, rows: Rows::Streams(list), empty }
        }
        HomeTab::Add => {
            let list: Vec<&Suggestion> = home.suggestions.iter().filter(|s| matches(&s.name)).collect();
            let header = if list.is_empty() { String::new() } else { format!("Pessoas nas suas salas — {}", list.len()) };
            let empty = list.is_empty().then_some({
                if !filter.is_empty() {
                    ("Ninguém com esse nome", "Só aparece quem está online nas suas redes e servidores, com o ScreenFlow 1.5.0 ou mais novo.")
                } else {
                    (
                        "Ninguém para adicionar agora",
                        "Para pedir amizade, a pessoa precisa estar online numa sala ou servidor seu. Entre numa rede e volte aqui.",
                    )
                }
            });
            Listing { header, rows: Rows::Suggestions(list), empty }
        }
    }
}

/// Abre uma aba do Início; a de transmissões marca "Assistir transmissões" na coluna e as outras, "Amigos".
pub fn select_tab(home: &mut Home, section: &mut HomeSection, tab: HomeTab) {
    home.tab = tab;
    *section = if tab == HomeTab::Streams { HomeSection::Streams } else { HomeSection::Friends };
}

/// Um item do topo da coluna do Início (`HomeStreams_Click` e os outros): Amigos volta para os amigos disponíveis se
/// estava nas transmissões, Assistir transmissões abre a aba delas. Os pacotes de figurinhas só marcam o item.
pub fn select_section(home: &mut Home, section: &mut HomeSection, picked: HomeSection) {
    match picked {
        HomeSection::Streams => select_tab(home, section, HomeTab::Streams),
        HomeSection::Friends => {
            let tab = if home.tab == HomeTab::Streams { HomeTab::Available } else { home.tab };
            select_tab(home, section, tab);
        }
        HomeSection::Stickers => *section = HomeSection::Stickers,
    }
}

/// Quem aparece em "Ativo agora": transmitindo primeiro, depois por nome.
pub fn active(home: &Home) -> Vec<&FriendRow> {
    let mut list: Vec<&FriendRow> = home.friends.iter().filter(|f| f.is_active()).collect();
    list.sort_by(|a, b| b.live.cmp(&a.live).then(by_name(&a.name, &b.name)));
    list
}

/// Pedidos recebidos (o contador da aba Pendente).
pub fn incoming(home: &Home) -> usize {
    home.friends.iter().filter(|f| f.state == FriendState::Incoming).count()
}

/// Desenha o Início na caixa do centro.
pub fn show(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, home: &mut Home) -> Vec<HomeAction> {
    let mut actions = Vec::new();
    let rect = ui.max_rect();
    let side = Rect::from_min_max(pos2(rect.max.x - ACTIVE_WIDTH, rect.min.y), rect.max);
    let main = Rect::from_min_max(rect.min, pos2(side.min.x, rect.max.y));
    let top = header(ui, theme, gradients, main, home, &mut actions);
    list(ui, theme, gradients, Rect::from_min_max(pos2(main.min.x, main.min.y + top), main.max), home, &mut actions);
    active_panel(ui, theme, gradients, side, home, &mut actions);
    actions
}

/// Desenha as abas e devolve a altura que usou: na janela pequena elas descem para outra linha.
fn header(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, main: Rect, home: &Home, actions: &mut Vec<HomeAction>) -> f32 {
    let mut y = main.min.y + 24.0;
    let x = main.min.x + 16.0;
    ui.painter().label(pos2(x + 8.0, y), Align2::CENTER_CENTER, glyph::PEOPLE, icon(15.0), solid(theme, "TextMuted"));
    let title = widgets::text(ui, pos2(x + 16.0 + 8.0, y), Align2::LEFT_CENTER, "Amigos", font(14.5, Weight::DisplayBold), solid(theme, "Text"));
    let mut x = title.max.x + 22.0;
    let pending = incoming(home);
    let tabs = [
        (HomeTab::Available, "Disponível"),
        (HomeTab::All, "Todos"),
        (HomeTab::Pending, "Pendente"),
        (HomeTab::Streams, "Transmissões"),
        (HomeTab::Add, "Adicionar amigo"),
    ];
    for (tab, label) in tabs {
        let badge = (tab == HomeTab::Pending && pending > 0).then(|| unread_text(pending as u32));
        let badge_w = badge.as_ref().map(|t| 7.0 + (widgets::text_width(ui, t, font(10.5, Weight::Bold)) + 10.0).max(18.0)).unwrap_or(0.0);
        let width = widgets::text_width(ui, label, font(13.0, Weight::SemiBold)) + 28.0 + badge_w;
        if x + width > main.max.x - 8.0 {
            (x, y) = (main.min.x + 16.0, y + 36.0);
        }
        let r = Rect::from_min_size(pos2(x, y - 16.0), vec2(width, 32.0));
        if widgets::segment(ui, theme, r, label, home.tab == tab).clicked() {
            actions.push(HomeAction::Tab(tab));
        }
        if let Some(text) = badge {
            let anchor = Rect::from_min_size(pos2(r.max.x - 14.0 - badge_w + 7.0, y - 9.0), vec2(0.0, 0.0));
            widgets::count_badge(ui, theme, gradients, anchor, &text, 18.0, None);
        }
        x = r.max.x;
    }
    if home.tab == HomeTab::Streams {
        let width = widgets::button_width(ui, "Transmitir", 13.0, 16.0);
        if x + width + 16.0 > main.max.x - 8.0 {
            y += 36.0;
        }
        let r = Rect::from_min_size(pos2(main.max.x - 16.0 - width, y - 16.0), vec2(width, 32.0));
        if widgets::primary_button(ui, theme, gradients, r, "Transmitir", 13.0).clicked() {
            actions.push(HomeAction::Broadcast);
        }
    }
    let height = y - main.min.y + 24.0;
    widgets::divider(ui, theme, Rect::from_min_size(pos2(main.min.x, main.min.y + height - 1.0), vec2(main.width(), 1.0)));
    height
}

fn list(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, area: Rect, home: &mut Home, actions: &mut Vec<HomeAction>) {
    let inner = Rect::from_min_max(area.min + vec2(16.0, 12.0), pos2(area.max.x - 16.0, area.max.y));
    let search = Rect::from_min_size(inner.min, vec2(inner.width(), 42.0));
    widgets::text_box(ui, theme, search, &mut home.search, "Buscar", 14.0, vec2(16.0, 0.0));
    let scroll = Rect::from_min_max(pos2(inner.min.x, search.max.y + 10.0), inner.max);
    let listing = listing(home);
    ui.scope_builder(UiBuilder::new().max_rect(scroll), |ui| {
        ui.set_clip_rect(scroll);
        widgets::scroll(ui, "inicio").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let width = scroll.width();
            if !listing.header.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(width, 2.0 + 17.0 + 6.0), Sense::hover());
                widgets::text(ui, pos2(r.min.x + 4.0, r.min.y + 2.0), Align2::LEFT_TOP, &listing.header, font(12.0, Weight::Regular), solid(theme, "TextSubtle"));
            }
            match &listing.rows {
                Rows::Friends(rows) => {
                    for row in rows {
                        friend_row(ui, theme, gradients, width, row, actions);
                    }
                }
                Rows::Streams(rows) => {
                    for row in rows {
                        stream_row(ui, theme, gradients, width, row, actions);
                    }
                }
                Rows::Suggestions(rows) => {
                    for row in rows {
                        suggestion_row(ui, theme, gradients, width, row, actions);
                    }
                }
            }
            if let Some((title, text)) = listing.empty {
                empty_state(ui, theme, width, title, text);
            }
            ui.add_space(22.0);
        });
    });
}

/// Uma linha de pessoa: 42 de foto, nome e texto; os botões à direita. Devolve a caixa da linha e a dos botões.
fn row_frame(ui: &mut Ui, theme: &Theme, width: f32, has_warning: bool) -> (Rect, bool) {
    let height = if has_warning { 80.0 } else { 62.0 };
    let (r, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let row = Rect::from_min_size(r.min, vec2(width, height - 2.0));
    let hovered = response.hovered() || ui.rect_contains_pointer(row);
    if hovered {
        ui.painter().rect_filled(row, 12.0, solid(theme, "SurfaceHover"));
    }
    ui.painter().rect_filled(Rect::from_min_max(pos2(row.min.x + 6.0, row.max.y - 1.0), pos2(row.max.x - 6.0, row.max.y)), 0.0, solid(theme, "Divider"));
    (row, hovered)
}

/// O texto de uma linha de pessoa: nome, o que faz, os selos e o aviso.
struct PersonText<'a> {
    name: &'a str,
    status: &'a str,
    badges: &'a [(&'a str, &'a str)],
    warning: Option<&'a str>,
}

fn person_text(ui: &Ui, theme: &Theme, row: Rect, (x, right): (f32, f32), text: PersonText) {
    let PersonText { name, status, badges, warning } = text;
    let lines = if warning.is_some() { 3.0 } else { 2.0 };
    let top = row.center().y - (lines * 17.0 + 2.0) / 2.0 - 1.0;
    let mut badge_right = right;
    for (label, key) in badges {
        let b = widgets::network_badge(ui, theme, pos2(badge_right, top + 9.0), label, key);
        badge_right = b.min.x - 8.0;
    }
    widgets::raw_trimmed(ui, pos2(x, top), name, font(14.0, Weight::SemiBold), solid(theme, "Text"), (badge_right - x).max(10.0));
    widgets::text_trimmed(ui, pos2(x, top + 19.0), status, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), (right - x).max(10.0));
    if let Some(w) = warning {
        widgets::text_trimmed(ui, pos2(x, top + 36.0), w, font(12.0, Weight::Regular), solid(theme, "Danger"), (right - x).max(10.0));
    }
}

fn friend_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, width: f32, row: &FriendRow, actions: &mut Vec<HomeAction>) {
    let (rect, _) = row_frame(ui, theme, width, row.has_name_warning());
    let face = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.center().y - 21.0), vec2(42.0, 42.0));
    let photo = gradients.photo(&row.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &row.name, palette: row.palette, photo, font_size: 15.0 });
    if row.is_friend() {
        let fill = if row.online { "Success" } else { "TextSubtle" };
        ui.painter().circle(pos2(face.max.x - 4.5, face.max.y - 4.5), 5.25, solid(theme, fill), Stroke::new(2.5, solid(theme, "Background")));
    }
    // Botões da direita (de trás para a frente).
    let mut right = rect.max.x - 10.0;
    let y = rect.center().y;
    let icon_btn = |ui: &mut Ui, g: &str, tip: &str, right: &mut f32| {
        let r = Rect::from_min_size(pos2(*right - 38.0, y - 19.0), vec2(38.0, 38.0));
        *right = r.min.x;
        widgets::icon_button(ui, theme, r, g, 16.0, tip).clicked()
    };
    match row.state {
        FriendState::Friend => {
            if icon_btn(ui, "\u{E712}", "Mais", &mut right) {
                actions.push(HomeAction::More(row.id.clone()));
            }
            if icon_btn(ui, "\u{E8BD}", "Mandar mensagem", &mut right) {
                actions.push(HomeAction::Message(row.id.clone()));
            }
            if row.live {
                let label = if row.action_text.is_empty() { "Assistir" } else { &row.action_text };
                let w = widgets::button_width(ui, label, 14.0, 14.0);
                let r = Rect::from_min_size(pos2(right - 6.0 - w, y - 16.0), vec2(w, 32.0));
                if widgets::primary_button(ui, theme, gradients, r, label, 14.0).clicked() {
                    actions.push(HomeAction::Watch(row.id.clone()));
                }
                right = r.min.x;
            }
        }
        FriendState::Incoming => {
            if icon_btn(ui, "\u{E712}", "Mais", &mut right) {
                actions.push(HomeAction::More(row.id.clone()));
            }
            let w = widgets::button_width(ui, "Recusar", 14.0, 14.0);
            let r = Rect::from_min_size(pos2(right - w, y - 16.0), vec2(w, 32.0));
            if widgets::ghost_button(ui, theme, r, "Recusar", 14.0).clicked() {
                actions.push(HomeAction::End(row.id.clone()));
            }
            let w2 = widgets::button_width(ui, "Aceitar", 14.0, 14.0);
            let r2 = Rect::from_min_size(pos2(r.min.x - 6.0 - w2, y - 16.0), vec2(w2, 32.0));
            if widgets::primary_button(ui, theme, gradients, r2, "Aceitar", 14.0).clicked() {
                actions.push(HomeAction::Accept(row.id.clone()));
            }
            right = r2.min.x;
        }
        FriendState::Outgoing | FriendState::Blocked => {
            let (label, unblock) = if row.state == FriendState::Outgoing { ("Cancelar pedido", false) } else { ("Desbloquear", true) };
            let w = widgets::button_width(ui, label, 14.0, 14.0);
            let r = Rect::from_min_size(pos2(right - w, y - 16.0), vec2(w, 32.0));
            if widgets::ghost_button(ui, theme, r, label, 14.0).clicked() {
                actions.push(if unblock { HomeAction::Unblock(row.id.clone()) } else { HomeAction::End(row.id.clone()) });
            }
            right = r.min.x;
        }
    }
    let badges: Vec<(&str, &str)> = if row.network_label.is_empty() { vec![] } else { vec![(row.network_label.as_str(), "Cyan")] };
    let warning = row.has_name_warning().then_some(row.name_warning.as_str());
    person_text(ui, theme, rect, (face.max.x + 12.0, right - 10.0), PersonText { name: &row.name, status: &row.status_text(), badges: &badges, warning });
}

fn stream_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, width: f32, row: &StreamRow, actions: &mut Vec<HomeAction>) {
    let (rect, _) = row_frame(ui, theme, width, false);
    let face = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.center().y - 21.0), vec2(42.0, 42.0));
    let photo = gradients.photo(&row.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &row.name, palette: row.palette, photo, font_size: 15.0 });
    let label = if row.action_text.is_empty() { "Assistir" } else { &row.action_text };
    let w = widgets::button_width(ui, label, 14.0, 16.0);
    let r = Rect::from_min_size(pos2(rect.max.x - 10.0 - w, rect.center().y - 16.0), vec2(w, 32.0));
    if widgets::primary_button(ui, theme, gradients, r, label, 14.0).clicked() {
        actions.push(HomeAction::Watch(row.id.clone()));
    }
    let mut badges: Vec<(&str, &str)> = Vec::new();
    if !row.network_label.is_empty() {
        badges.push((row.network_label.as_str(), "Cyan"));
    }
    if row.is_friend {
        badges.push(("AMIGO", "Accent"));
    }
    person_text(ui, theme, rect, (face.max.x + 12.0, r.min.x - 10.0), PersonText { name: &row.name, status: &row.detail, badges: &badges, warning: None });
}

fn suggestion_row(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, width: f32, row: &Suggestion, actions: &mut Vec<HomeAction>) {
    let (rect, _) = row_frame(ui, theme, width, false);
    let face = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.center().y - 21.0), vec2(42.0, 42.0));
    let photo = gradients.photo(&row.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &row.name, palette: row.palette, photo, font_size: 15.0 });
    let w = widgets::button_width(ui, "Enviar pedido", 14.0, 14.0);
    let r = Rect::from_min_size(pos2(rect.max.x - 10.0 - w, rect.center().y - 16.0), vec2(w, 32.0));
    if widgets::primary_button(ui, theme, gradients, r, "Enviar pedido", 14.0).clicked() {
        actions.push(HomeAction::SendRequest(row.id.clone()));
    }
    person_text(ui, theme, rect, (face.max.x + 12.0, r.min.x - 10.0), PersonText { name: &row.name, status: &row.status_text, badges: &[], warning: None });
}

fn empty_state(ui: &mut Ui, theme: &Theme, width: f32, title: &str, text: &str) {
    let text_width = width.min(380.0);
    let (r, _) = ui.allocate_exact_size(vec2(width, 46.0 + 44.0 + 14.0 + 20.0 + 4.0 + 60.0), Sense::hover());
    let center = r.center().x;
    let tile = Rect::from_min_size(pos2(center - 22.0, r.min.y + 46.0), vec2(44.0, 44.0));
    widgets::icon_tile(ui, theme, tile, glyph::PEOPLE, 19.0);
    widgets::text(ui, pos2(center, tile.max.y + 14.0), Align2::CENTER_TOP, title, font(15.0, Weight::SemiBold), solid(theme, "Text"));
    let wrap = widgets::Wrap { width: text_width, font: font(14.0, Weight::Regular), fill: solid(theme, "TextMuted"), center: true, line_height: Some(20.0) };
    widgets::wrapped(ui, pos2(center - text_width / 2.0, tile.max.y + 14.0 + 24.0), text, wrap);
}

fn active_panel(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, side: Rect, home: &Home, actions: &mut Vec<HomeAction>) {
    ui.painter().rect_filled(side, 0.0, solid(theme, "PanelGlass"));
    ui.painter().rect_filled(Rect::from_min_size(side.min, vec2(1.0, side.height())), 0.0, solid(theme, "Divider"));
    widgets::text(ui, pos2(side.min.x + 15.0, side.min.y + 24.0), Align2::LEFT_CENTER, "Ativo agora", font(15.0, Weight::DisplayBold), solid(theme, "Text"));
    widgets::divider(ui, theme, Rect::from_min_size(pos2(side.min.x + 1.0, side.min.y + 47.0), vec2(side.width() - 1.0, 1.0)));
    let area = Rect::from_min_max(pos2(side.min.x + 1.0, side.min.y + 48.0), side.max);
    let people = active(home);
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_clip_rect(area);
        widgets::scroll(ui, "ativos").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.add_space(12.0);
            let width = area.width() - 24.0;
            let left = area.min.x + 12.0;
            if people.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(area.width(), 18.0 + 22.0 + 60.0), Sense::hover());
                widgets::text(ui, pos2(left + 6.0, r.min.y + 18.0), Align2::LEFT_TOP, "Ninguém ativo agora", font(14.0, Weight::SemiBold), solid(theme, "Text"));
                let wrap = widgets::Wrap { width: width - 12.0, font: font(14.0, Weight::Regular), fill: solid(theme, "TextMuted"), center: false, line_height: Some(20.0) };
                widgets::wrapped(ui, pos2(left + 6.0, r.min.y + 18.0 + 22.0), "Quando um amigo transmitir ou entrar na voz, ele aparece aqui, com atalho para assistir.", wrap);
            }
            for friend in people {
                active_card(ui, theme, gradients, left, width, friend, actions);
            }
            ui.add_space(18.0);
        });
    });
}

fn active_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, left: f32, width: f32, friend: &FriendRow, actions: &mut Vec<HomeAction>) {
    let mut height = 10.0 + 34.0 + 10.0;
    if friend.is_screen_live() {
        height += 8.0 + 100.0 + 8.0 + 32.0;
    }
    if friend.party {
        height += 8.0 + 30.0;
    }
    if friend.show_voice_mates() {
        height += 8.0 + 22.0;
    }
    let (r, _) = ui.allocate_exact_size(vec2(width + 24.0, height + 10.0), Sense::hover());
    let card = Rect::from_min_size(pos2(left, r.min.y), vec2(width, height));
    ui.painter().rect(card, 10.0, solid(theme, "Surface"), Stroke::new(1.0, solid(theme, "Divider")), egui::StrokeKind::Inside);
    let inner = card.shrink(10.0);
    let face = Rect::from_min_size(pos2(inner.min.x, inner.min.y + 3.0), vec2(28.0, 28.0));
    let photo = gradients.photo(&friend.id);
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &friend.name, palette: friend.palette, photo, font_size: 11.0 });
    ui.painter().circle(pos2(face.max.x - 3.5, face.max.y - 3.5), 4.25, solid(theme, "Success"), Stroke::new(2.5, solid(theme, "Surface")));
    let mut right = inner.max.x;
    if !friend.network_label.is_empty() {
        let b = widgets::network_badge(ui, theme, pos2(right, face.center().y), &friend.network_label, "Cyan");
        right = b.min.x - 6.0;
    }
    let x = face.max.x + 9.0;
    widgets::raw_trimmed(ui, pos2(x, inner.min.y), &friend.name, font(14.0, Weight::SemiBold), solid(theme, "Text"), right - x);
    widgets::text_trimmed(ui, pos2(x, inner.min.y + 19.0), &friend.status_text(), font(11.5, Weight::Regular), solid(theme, "TextSubtle"), right - x);
    let mut y = inner.min.y + 34.0;
    if friend.is_screen_live() {
        y += 8.0;
        let thumb = Rect::from_min_size(pos2(inner.min.x, y), vec2(inner.width(), 100.0));
        let brush = crate::theme::Brush {
            shape: crate::theme::Shape::Linear { start: (0.0, 0.0), end: (1.0, 1.0) },
            stops: vec![(0xFF102B4F, 0.0), (0xFF173D3A, 1.0)],
        };
        gradients.fill_brush(ui.painter(), "miniatura-ao-vivo", &brush, thumb, 7.0);
        ui.painter().label(thumb.center(), Align2::CENTER_CENTER, "\u{E7F4}", icon(26.0), Color32::from_rgba_unmultiplied(255, 255, 255, 0xC8));
        let f = font(9.0, Weight::Bold);
        let w = widgets::text_width(ui, "AO VIVO", f.clone()) + 8.0;
        let live = Rect::from_min_size(thumb.min + vec2(6.0, 6.0), vec2(w, 14.0));
        ui.painter().rect_filled(live, 4.0, solid(theme, "Danger"));
        ui.painter().label(live.center(), Align2::CENTER_CENTER, "AO VIVO", f, Color32::WHITE);
        y = thumb.max.y + 8.0;
        let label = if friend.action_text.is_empty() { "Assistir" } else { &friend.action_text };
        let b = Rect::from_min_size(pos2(inner.min.x, y), vec2(inner.width(), 32.0));
        if widgets::primary_button(ui, theme, gradients, b, label, 14.0).clicked() {
            actions.push(HomeAction::Watch(friend.id.clone()));
        }
        y = b.max.y;
    }
    if friend.party {
        y += 8.0;
        let wave = Rect::from_min_size(pos2(inner.min.x, y), vec2(inner.width(), 30.0));
        let response = ui.interact(wave, ui.scope_id().with(("festa", &friend.id)), Sense::click()).hint("Ouvir a festa de música");
        for i in 0..22 {
            let h = 6.0 + (i as f32 * 1.7 + 4.5).sin().abs() * 22.0;
            let bar = Rect::from_min_size(pos2(wave.min.x + i as f32 * 5.0, wave.center().y - h / 2.0), vec2(3.0, h));
            ui.painter().rect_filled(bar, 1.5, crate::ui::paint::fade(theme.solid("Accent"), 0.85));
        }
        if response.clicked() {
            actions.push(HomeAction::Watch(friend.id.clone()));
        }
        y = wave.max.y;
    }
    if friend.show_voice_mates() {
        y += 8.0;
        for (i, (name, palette)) in friend.voice_mates.iter().take(8).enumerate() {
            let r = Rect::from_min_size(pos2(inner.min.x + i as f32 * 26.0, y), vec2(22.0, 22.0));
            avatar::paint(ui.painter(), gradients, r, &Avatar { name, palette: *palette, photo: None, font_size: 9.0 });
        }
    }
}

#[cfg(test)]
mod nav_tests {
    use super::*;

    #[test]
    fn streams_tab_and_section_follow_each_other() {
        let mut home = Home::default();
        let mut section = HomeSection::Friends;
        select_section(&mut home, &mut section, HomeSection::Streams);
        assert_eq!((home.tab, section), (HomeTab::Streams, HomeSection::Streams));
        select_section(&mut home, &mut section, HomeSection::Friends);
        assert_eq!((home.tab, section), (HomeTab::Available, HomeSection::Friends));
        select_tab(&mut home, &mut section, HomeTab::Pending);
        select_section(&mut home, &mut section, HomeSection::Friends);
        assert_eq!(home.tab, HomeTab::Pending);
    }
}
