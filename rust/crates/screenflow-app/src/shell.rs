//! A moldura da janela (`MainWindow.xaml` + a moldura de `ChatPage.xaml` desde a 1.7.0): a barra de título fina, a coluna
//! dos servidores, a coluna da esquerda (canais ou o Início com as mensagens diretas e o seu cartão) e o centro, onde
//! abrem as telas.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::channels::{self, ChannelAction, DockAction};
use crate::model::{Center, HomeSection, Model, bell_text, unread_text};
use crate::theme::{Mode, Theme, tokens};
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::logo::Logos;
use crate::ui::paint::{Gradients, color, fade};
use crate::ui::widgets::{self, glyph, solid};
use crate::ui::{self, fonts};
use egui::{Align2, Color32, Context, CornerRadius, CursorIcon, Rangef, Rect, Sense, Stroke, Ui, UiBuilder, ViewportCommand, pos2, vec2};
use screenflow_settings::chat_columns;

/// Largura da coluna dos servidores.
pub const RAIL_WIDTH: f32 = 72.0;

/// O que o usuário pediu na moldura neste quadro (o app decide o que fazer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenDirect,
    OpenServer(String),
    /// Botão direito num servidor.
    ServerMenu(String),
    AddServer,
    DiscoverServers,
    HomeSection(HomeSection),
    OpenConversation(String),
    ConversationMenu(String),
    NewConversation,
    ToggleTheme,
    Notifications,
    OpenSettings,
    OpenMixer,
    ToggleMute,
    ToggleDeafen,
    /// As setinhas: escolher o microfone ou a saída de som.
    MicMenu,
    SoundMenu,
    /// O Parar do aviso de que você está transmitindo.
    StopLive,
    EditProfile,
    Channel(ChannelAction),
    Dock(DockAction),
    /// A pessoa terminou de arrastar uma divisa das colunas: guardar `Model::columns`.
    SaveColumns,
}

/// O estado do desenho: tema, texturas e o que está aberto.
pub struct Shell {
    pub theme: Theme,
    gradients: Gradients,
    logos: Logos,
    pub actions: Vec<Action>,
    /// Onde ficou "Pacotes de figurinhas" no último quadro (o painel abre ao lado).
    pub sticker_item: Option<Rect>,
    /// Onde ficou o sininho no último quadro (a central abre embaixo).
    pub bell: Option<Rect>,
    /// Onde ficou o botão do mixer no último quadro (o mixer rápido abre à direita).
    pub mixer_button: Option<Rect>,
    /// As setinhas do seu cartão (os menus abrem em cima delas).
    pub mic_button: Option<Rect>,
    /// A lista de membros apareceu no último quadro (o aviso de transmissão fica nela).
    people_shown: bool,
    pub sound_button: Option<Rect>,
}

impl Shell {
    /// Prepara as fontes e o estilo no contexto do egui.
    pub fn new(ctx: &Context, theme: Theme, icons: Option<Vec<u8>>) -> Self {
        ctx.set_fonts(fonts::definitions(icons));
        ui::apply_style(ctx, &theme);
        Shell { theme, gradients: Gradients::default(), logos: Logos::default(), actions: Vec::new(), sticker_item: None, bell: None, mixer_button: None, mic_button: None, sound_button: None, people_shown: false }
    }

    /// Troca a foto de alguém nas telas ("eu" é a sua).
    pub fn set_photo(&mut self, person: &str, photo: Option<egui::TextureHandle>) {
        self.gradients.set_photo(person, photo);
    }

    /// As imagens que as telas quiseram mostrar e não tinham.
    pub fn stickers(&mut self) -> &mut crate::sticker_art::ChatArt {
        &mut self.gradients.stickers
    }

    pub fn gifs(&mut self) -> &mut crate::sticker_art::ChatArt {
        &mut self.gradients.gifs
    }

    pub fn take_wanted(&mut self) -> Vec<String> {
        self.gradients.take_wanted()
    }

    pub fn set_picture(&mut self, id: &str, picture: Option<egui::TextureHandle>) {
        self.gradients.set_picture(id, picture);
    }

    pub fn forget_picture(&mut self, id: &str) {
        self.gradients.forget_picture(id);
    }

    /// Troca o tema (as texturas dos degradês são refeitas).
    pub fn set_theme(&mut self, ctx: &Context, theme: Theme) {
        self.theme = theme;
        self.gradients.clear();
        ui::apply_style(ctx, &self.theme);
    }

    /// Desenha a moldura. `center` desenha a tela do meio na caixa que sobra.
    pub fn show(&mut self, root: &mut Ui, model: &mut Model, center: impl FnOnce(&mut Ui, &Theme, &mut Gradients, &mut Model)) {
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(root, |ui| {
            let full = ui.max_rect();
            self.background(ui, full);
            let title = Rect::from_min_size(full.min, vec2(full.width(), tokens::CAPTION_HEIGHT));
            self.title_bar(ui, title, model);
            let body = Rect::from_min_max(pos2(full.min.x, title.max.y), full.max);
            // Modo teatro: sem as colunas, a chamada usa a janela toda abaixo da barra de título.
            if model.call.theater && model.center() == Center::Call {
                let (theme, gradients) = (&self.theme, &mut self.gradients);
                ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                    ui.set_clip_rect(body);
                    center(ui, theme, gradients, model);
                });
                return;
            }
            let rail = Rect::from_min_size(body.min, vec2(RAIL_WIDTH, body.height()));
            self.rail(ui, rail, model);
            let rest = Rect::from_min_max(pos2(rail.max.x, body.min.y), body.max);
            // Com a sala desligada, o aviso dela ocupa o lugar dos canais, da conversa e do seu cartão.
            let blocked = model.is_blocked();
            let place = model.center();
            let people = !blocked && matches!(place, Center::Direct | Center::Channel) && model.columns.shows_people(body.width(), place == Center::Direct);
            self.people_shown = people && place == Center::Channel;
            let (left_width, people_width) = model.columns.widths(body.width(), people);
            (model.chat.people_width, model.direct_chat.people_width) = (people_width, people_width);
            let left = Rect::from_min_size(rest.min, vec2(if blocked { 0.0 } else { left_width }, rest.height()));
            if !blocked {
                self.left_column(ui, left, model);
            }
            let middle = Rect::from_min_max(pos2(left.max.x, rest.min.y), rest.max);
            let theme = &self.theme;
            let gradients = &mut self.gradients;
            ui.scope_builder(UiBuilder::new().max_rect(middle), |ui| {
                ui.set_clip_rect(middle);
                center(ui, theme, gradients, model);
            });
            if blocked {
                return;
            }
            // As divisas por cima das colunas: arrastar muda a largura, dois cliques voltam à automática.
            let columns = &mut model.columns;
            let mut done = false;
            match grip(ui, theme, "divisa dos canais", left.max.x, left.y_range()) {
                Grip::Dragged(x) => columns.channels = chat_columns::clean_channels(Some(f64::from(x - left.min.x))),
                Grip::Reset => (columns.channels, done) = (None, true),
                Grip::Released => done = true,
                Grip::Still => {}
            }
            if people_width > 0.0 {
                match grip(ui, theme, "divisa dos membros", middle.max.x - people_width, middle.y_range()) {
                    Grip::Dragged(x) => columns.members = chat_columns::clean_members(Some(f64::from(middle.max.x - x))),
                    Grip::Reset => (columns.members, done) = (None, true),
                    Grip::Released => done = true,
                    Grip::Still => {}
                }
            }
            if done {
                self.actions.push(Action::SaveColumns);
            }
        });
    }

    /// Desenha uma janela por cima de tudo (as Configurações) com o tema e os degradês da moldura. Chame depois de `show`.
    pub fn overlay<R>(&mut self, root: &mut Ui, body: impl FnOnce(&mut Ui, &Theme, &mut Gradients) -> R) -> R {
        body(root, &self.theme, &mut self.gradients)
    }

    fn background(&mut self, ui: &Ui, rect: Rect) {
        let painter = ui.painter();
        self.gradients.fill(painter, &self.theme, "WindowGradient", rect, 0.0);
        self.gradients.glow(painter, &self.theme, rect);
    }

    // ───────────────────────── Barra de título ─────────────────────────

    fn title_bar(&mut self, ui: &mut Ui, rect: Rect, model: &Model) {
        let theme = &self.theme;
        ui.painter().rect_filled(rect, 0.0, solid(theme, "SurfaceSunken"));
        // Arrastar a barra move a janela; dois cliques maximizam.
        let drag = ui.interact(rect, ui.scope_id().with("barra"), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let name = widgets::text(ui, pos2(rect.min.x + 14.0, rect.center().y - 0.5), Align2::LEFT_CENTER, "ScreenFlow", font(13.0, Weight::DisplayBold), solid(theme, "Text"));
        widgets::text(ui, pos2(name.max.x + 6.0, rect.center().y + 1.0), Align2::LEFT_CENTER, &model.version, font(9.5, Weight::SemiBold), solid(theme, "TextSubtle"));

        let at = |right: f32, w: f32, h: f32| Rect::from_min_size(pos2(right - w, rect.center().y - h / 2.0), vec2(w, h));
        let close = at(rect.max.x, 46.0, 36.0);
        let maximize = at(close.min.x, 46.0, 36.0);
        let minimize = at(maximize.min.x, 46.0, 36.0);
        let theme_button = at(minimize.min.x - 6.0, 30.0, 30.0);
        let bell = at(theme_button.min.x - 2.0, 30.0, 30.0);
        if widgets::window_button(ui, theme, close, glyph::CLOSE, true, "Fechar").clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let (max_glyph, max_tip) = if maximized { (glyph::RESTORE, "Restaurar") } else { (glyph::MAXIMIZE, "Maximizar") };
        if widgets::window_button(ui, theme, maximize, max_glyph, false, max_tip).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if widgets::window_button(ui, theme, minimize, glyph::MINIMIZE, false, "Minimizar").clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if widgets::icon_button(ui, theme, theme_button, glyph::THEME, 13.0, "Tema claro ou escuro").clicked() {
            self.actions.push(Action::ToggleTheme);
        }
        self.bell = Some(bell);
        if widgets::icon_button(ui, theme, bell, glyph::BELL, 13.0, "Notificações").clicked() {
            self.actions.push(Action::Notifications);
        }
        if model.notifications_unread > 0 {
            // O selo do sino: 15 de altura, no canto de cima à direita.
            let text = bell_text(model.notifications_unread);
            let f = font(9.0, Weight::Bold);
            let w = (widgets::text_width(ui, &text, f.clone()) + 6.0).max(15.0);
            let badge = Rect::from_min_size(pos2(bell.max.x + 2.0 - w, bell.min.y), vec2(w, 15.0));
            self.gradients.fill(ui.painter(), theme, "LiveGradient", badge, 7.5);
            ui.painter().label(badge.center(), Align2::CENTER_CENTER, text, f, Color32::WHITE);
        }
    }

    // ───────────────────────── Coluna dos servidores ─────────────────────────

    fn rail(&mut self, ui: &mut Ui, rect: Rect, model: &Model) {
        let theme = &self.theme;
        ui.painter().rect_filled(rect, 0.0, solid(theme, "RailGlass"));
        let center_x = rect.center().x;
        let mut y = rect.min.y + 8.0;

        // Início: a logo do ScreenFlow (amigos e mensagens diretas).
        let item = Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), 56.0));
        let response = ui.interact(item, ui.scope_id().with("inicio"), Sense::click()).hint("Início: amigos, mensagens diretas e transmissões");
        let selected = model.showing_direct;
        let hovered = response.hovered();
        let tile = Rect::from_center_size(pos2(center_x, item.center().y), vec2(46.0, 46.0));
        marker(ui, theme, item, selected, hovered, false);
        let (tile, radius) = lively(ui, theme, ui.scope_id().with("inicio-anima"), tile, selected, hovered);
        // Marcado: fundo suave do destaque (`AccentSoft`) sobre o fundo normal; a logo continua com as cores dela.
        ui.painter().rect_filled(tile, radius, solid(theme, "SurfaceRaised"));
        if selected {
            ui.painter().rect_filled(tile, radius, solid(theme, "AccentSoft"));
        }
        self.logos.paint(ui.painter(), Rect::from_center_size(tile.center(), vec2(29.0, 24.0)), solid(theme, "Accent"), solid(theme, "Text"));
        if model.direct_unread > 0 {
            let anchor = Rect::from_min_size(pos2(tile.max.x + 7.0, tile.min.y - 4.0), vec2(0.0, 0.0));
            badge_top_right(ui, theme, &mut self.gradients, anchor, &unread_text(model.direct_unread));
        }
        if response.clicked() {
            self.actions.push(Action::OpenDirect);
        }
        y = item.max.y + 4.0;
        rail_divider(ui, theme, center_x, y);
        y += 2.0 + 6.0;

        let mut over = None;
        for server in &model.servers {
            let item = Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), 56.0));
            let response = ui.interact(item, ui.scope_id().with(("servidor", &server.id)), Sense::click());
            let hovered = response.hovered();
            if hovered {
                over = Some((Rect::from_center_size(pos2(center_x, item.center().y), vec2(46.0, 46.0)), server));
            }
            // No Início, a marca fica na logo.
            let selected = server.selected && !model.showing_direct;
            marker(ui, theme, item, selected, hovered, server.unread > 0);
            let tile = Rect::from_center_size(pos2(center_x, item.center().y), vec2(46.0, 46.0));
            let (tile, radius) = lively(ui, theme, ui.scope_id().with(("servidor-anima", &server.id)), tile, selected, hovered);
            let opacity = if server.connection.is_offline() { 0.45 } else { 1.0 };
            if server.network_room {
                self.gradients.fill(ui.painter(), theme, "AccentGradient", tile, radius);
                ui.painter().label(tile.center(), Align2::CENTER_CENTER, glyph::NETWORK, icon(19.0), solid(theme, "OnAccent"));
            } else {
                let index = server.palette();
                if let Some(photo) = self.gradients.photo(&server.id) {
                    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter().add(egui::epaint::RectShape::filled(tile, radius, Color32::WHITE).with_texture(photo, whole));
                } else {
                    self.gradients.fill_brush(ui.painter(), &format!("avatar{index}"), &avatar::brush(index), tile, radius);
                    let ink = color(avatar::PALETTE[index].2);
                    ui.painter().label(tile.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, server.initials(), font(15.0, Weight::Bold), ink);
                }
            }
            if opacity < 1.0 {
                // Desligado: o ícone fica apagado (o fundo da coluna aparece por cima).
                ui.painter().rect_filled(tile, radius, fade(theme.solid("RailGlass") | 0xFF000000, 1.0 - opacity));
            }
            if server.in_voice {
                let dot = Rect::from_min_size(pos2(tile.min.x - 5.0, tile.max.y + 3.0 - 19.0), vec2(19.0, 19.0));
                ui.painter().circle(dot.center(), 9.5, solid(theme, "Success"), Stroke::new(2.5, solid(theme, "SurfaceSunken")));
                ui.painter().label(dot.center(), Align2::CENTER_CENTER, glyph::VOLUME, icon(8.5), Color32::from_rgb(0x03, 0x23, 0x1A));
            }
            let badge = server.network_badge();
            let state_key = if server.connection == crate::model::Connection::Searching {
                "Amber"
            } else if server.connection.is_offline() {
                "TextSubtle"
            } else {
                ""
            };
            if badge.is_empty() {
                let dot_color = if state_key.is_empty() { "Success" } else { state_key };
                let dot = Rect::from_min_size(pos2(tile.max.x + 3.0 - 15.0, tile.max.y + 3.0 - 15.0), vec2(15.0, 15.0));
                ui.painter().circle(dot.center(), 6.0, solid(theme, dot_color), Stroke::new(3.0, solid(theme, "SurfaceSunken")));
            } else {
                let ink = if !state_key.is_empty() {
                    state_key
                } else if server.network_label == "SERVIDOR" {
                    "Success"
                } else {
                    "Cyan"
                };
                let f = font(8.5, Weight::Bold);
                let w = widgets::text_width(ui, badge, f.clone()) + 8.0;
                let pill = Rect::from_min_size(pos2(tile.max.x + 4.0 - w, tile.max.y + 4.0 - 14.0), vec2(w, 14.0));
                ui.painter().rect(pill, 6.0, solid(theme, "Background"), Stroke::new(1.5, solid(theme, "SurfaceSunken")), egui::StrokeKind::Inside);
                ui.painter().label(pill.center(), Align2::CENTER_CENTER, badge, f, solid(theme, ink));
            }
            if server.unread > 0 {
                let anchor = Rect::from_min_size(pos2(tile.max.x + 7.0, tile.min.y - 4.0), vec2(0.0, 0.0));
                badge_top_right(ui, theme, &mut self.gradients, anchor, &unread_text(server.unread));
            }
            if response.clicked() {
                self.actions.push(Action::OpenServer(server.id.clone()));
            } else if response.secondary_clicked() {
                self.actions.push(Action::ServerMenu(server.id.clone()));
            }
            y = item.max.y;
            if server.network_room {
                rail_divider(ui, theme, center_x, y + 4.0);
                y += 4.0 + 2.0 + 6.0;
            }
        }
        if let Some((tile, server)) = over {
            crate::ui::server_card::show(ui.ctx(), &self.theme, &mut self.gradients, tile, server);
        }
        y += 2.0;
        rail_divider(ui, theme, center_x, y);
        y += 2.0 + 8.0;
        let add = Rect::from_min_size(pos2(center_x - 23.0, y), vec2(46.0, 46.0));
        if rail_add_button(ui, theme, add, glyph::ADD, "Criar ou entrar em servidor (por nome e senha, por convite ou um novo)").clicked() {
            self.actions.push(Action::AddServer);
        }
        y += 46.0 + 8.0;
        let discover = Rect::from_min_size(pos2(center_x - 23.0, y), vec2(46.0, 46.0));
        if rail_add_button(ui, theme, discover, glyph::SEARCH, "Descobrir servidores da rede").clicked() {
            self.actions.push(Action::DiscoverServers);
        }
    }

    // ───────────────────────── Coluna da esquerda ─────────────────────────

    fn left_column(&mut self, ui: &mut Ui, rect: Rect, model: &mut Model) {
        let theme = self.theme.clone();
        let theme = &theme;
        ui.painter().rect_filled(rect, 0.0, solid(theme, "PanelGlass"));
        let voice_height = if model.voice.is_some() { channels::VOICE_DOCK_HEIGHT } else { 0.0 };
        let live_height = if self.banner(model) { LIVE_BANNER } else { 0.0 };
        let dock_height = 1.0 + 8.0 + live_height + voice_height + PROFILE + 8.0;
        let dock = Rect::from_min_max(pos2(rect.min.x, rect.max.y - dock_height), rect.max);
        let list = Rect::from_min_max(rect.min, pos2(rect.max.x, dock.min.y));
        if model.showing_direct {
            self.direct_column(ui, list, model);
        } else {
            let mut picked = Vec::new();
            channels::show(ui, theme, &mut self.gradients, list, &mut model.server, &mut picked);
            self.actions.extend(picked.into_iter().map(Action::Channel));
        }
        self.user_dock(ui, dock, model);
        // A linha da direita fica por cima de tudo.
        ui.painter().rect_filled(Rect::from_min_max(pos2(rect.max.x - 1.0, rect.min.y), rect.max), 0.0, solid(theme, "Divider"));
    }

    fn direct_column(&mut self, ui: &mut Ui, rect: Rect, model: &mut Model) {
        let theme = self.theme.clone();
        let theme = &theme;
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), 48.0));
        let search = Rect::from_min_size(pos2(header.min.x + 10.0, header.center().y - 15.0), vec2(header.width() - 21.0, 30.0));
        widgets::text_box(ui, theme, search, &mut model.direct_search, "Encontre ou comece uma conversa", 12.5, vec2(12.0, 4.0));
        widgets::divider(ui, theme, Rect::from_min_size(pos2(header.min.x, header.max.y - 1.0), vec2(header.width() - 1.0, 1.0)));

        let mut y = header.max.y + 8.0;
        let items = [
            (HomeSection::Friends, glyph::PEOPLE, "Amigos"),
            (HomeSection::Streams, glyph::WATCH, "Assistir transmissões"),
            (HomeSection::Stickers, glyph::STICKER, "Pacotes de figurinhas"),
        ];
        for (section, g, label) in items {
            let row = Rect::from_min_size(pos2(rect.min.x + 8.0, y + 1.0), vec2(rect.width() - 17.0, 34.0));
            let checked = model.home_section == section && !model.direct.iter().any(|row| row.selected);
            if section == HomeSection::Stickers {
                self.sticker_item = Some(row);
            }
            if home_nav_item(ui, theme, row, g, label, checked).clicked() {
                self.actions.push(Action::HomeSection(section));
            }
            y += 36.0;
        }
        y += 14.0;
        let category_row = Rect::from_min_size(pos2(rect.min.x + 16.0, y), vec2(rect.width() - 25.0, 26.0));
        widgets::category(ui, theme, pos2(category_row.min.x, category_row.center().y), "MENSAGENS DIRETAS");
        let add = Rect::from_min_size(pos2(category_row.max.x - 26.0, category_row.min.y), vec2(26.0, 26.0));
        if widgets::icon_button(ui, theme, add, glyph::ADD, 12.0, "Começar uma conversa").clicked() {
            self.actions.push(Action::NewConversation);
        }
        y = category_row.max.y + 2.0 + 6.0;

        let list = Rect::from_min_max(pos2(rect.min.x, y), rect.max);
        let search = model.direct_search.trim().to_lowercase();
        let rows: Vec<&crate::model::DirectRow> = model.direct.iter().filter(|r| search.is_empty() || r.name.to_lowercase().contains(&search) || r.preview.to_lowercase().contains(&search)).collect();
        let mut clicked = None;
        ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
            ui.set_clip_rect(list);
            widgets::scroll(ui, "conversas").show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let left = list.min.x + 8.0;
                let width = list.width() - 17.0;
                if rows.is_empty() {
                    let text = if !model.direct.is_empty() {
                        format!("Nenhuma conversa com \"{}\".", model.direct_search.trim())
                    } else if !model.direct_empty.is_empty() {
                        model.direct_empty.clone()
                    } else {
                        "Nenhuma conversa ainda. Para começar, passe o mouse em alguém na lista de quem está no servidor e clique no balão (ou use o botão direito).".into()
                    };
                    let galley = ui.fonts_mut(|f| {
                        f.layout(
                            text,
                            font(12.0, Weight::Regular),
                            solid(theme, "TextSubtle"),
                            width - 16.0,
                        )
                    });
                    let (r, _) = ui.allocate_exact_size(vec2(width, galley.size().y + 4.0), Sense::hover());
                    ui.painter().galley(pos2(left + 8.0, r.min.y + 4.0), galley, solid(theme, "TextSubtle"));
                }
                for row in rows {
                    let (r, response) = ui.allocate_exact_size(vec2(list.width(), 44.0), Sense::click());
                    let row_rect = Rect::from_min_size(pos2(left, r.min.y + 1.0), vec2(width, 42.0));
                    let hovered = response.hovered();
                    if row.selected {
                        ui.painter().rect_filled(row_rect, 6.0, solid(theme, "AccentSoft"));
                    } else if hovered {
                        ui.painter().rect_filled(row_rect, 6.0, solid(theme, "SurfaceHover"));
                    }
                    let face = Rect::from_min_size(pos2(row_rect.min.x + 8.0, row_rect.center().y - 16.0), vec2(32.0, 32.0));
                    let photo = self.gradients.photo(&row.id);
                    avatar::paint(ui.painter(), &mut self.gradients, face, &Avatar { name: &row.name, palette: row.palette, photo, font_size: 12.5 });
                    let ring = if row.selected {
                        "Surface"
                    } else if hovered {
                        "SurfaceHover"
                    } else {
                        "Surface"
                    };
                    let dot_center = pos2(face.max.x - 4.5, face.max.y - 4.5);
                    let dot_fill = if row.online { "Success" } else { "TextSubtle" };
                    ui.painter().circle(dot_center, 5.25, solid(theme, dot_fill), Stroke::new(2.5, solid(theme, ring)));
                    let mut right = row_rect.max.x - 8.0;
                    if row.unread > 0 {
                        let text = unread_text(row.unread);
                        let w = (widgets::text_width(ui, &text, font(10.5, Weight::Bold)) + 10.0).max(18.0);
                        let anchor = Rect::from_min_size(pos2(right - w, row_rect.center().y - 9.0), vec2(0.0, 0.0));
                        widgets::count_badge(ui, theme, &mut self.gradients, anchor, &text, 18.0, None);
                        right -= w + 6.0;
                    }
                    let text_x = face.max.x + 10.0;
                    let max_w = right - text_x;
                    let name_color = if row.selected {
                        solid(theme, "AccentText")
                    } else if hovered || row.unread > 0 {
                        solid(theme, "Text")
                    } else {
                        solid(theme, "TextMuted")
                    };
                    let has_preview = !row.status_text.is_empty() || row.key_changed;
                    let name_y = if has_preview { row_rect.center().y - 17.0 } else { row_rect.center().y - 9.0 };
                    widgets::raw_trimmed(ui, pos2(text_x, name_y), &row.name, font(13.5, Weight::SemiBold), name_color, max_w);
                    if has_preview {
                        let (preview, key) = if row.key_changed { ("A chave da pessoa mudou: confira antes", "Amber") } else { (row.status_text.as_str(), "TextSubtle") };
                        widgets::raw_trimmed(ui, pos2(text_x, name_y + 18.0), preview, font(11.5, Weight::Regular), solid(theme, key), max_w);
                    }
                    let response = if row.preview.is_empty() { response } else { response.on_hover_text(row.preview.as_str()) };
                    if response.clicked() {
                        clicked = Some(Action::OpenConversation(row.id.clone()));
                    } else if response.secondary_clicked() {
                        clicked = Some(Action::ConversationMenu(row.id.clone()));
                    }
                }
                ui.add_space(12.0);
            });
        });
        self.actions.extend(clicked);
    }

    /// O aviso vai em cima do seu cartão quando a lista de membros (que também o mostra) não está na tela.
    fn banner(&self, model: &Model) -> bool {
        model.me.live && !self.people_shown
    }

    fn user_dock(&mut self, ui: &mut Ui, rect: Rect, model: &Model) {
        let theme = self.theme.clone();
        let theme = &theme;
        ui.painter().rect_filled(rect, 0.0, solid(theme, "SurfaceSunken"));
        widgets::divider(ui, theme, Rect::from_min_size(rect.min, vec2(rect.width(), 1.0)));
        let mut inner = Rect::from_min_max(rect.min + vec2(8.0, 9.0), rect.max - vec2(8.0, 8.0));
        if self.banner(model) {
            let area = Rect::from_min_size(inner.min, vec2(inner.width(), LIVE_BANNER - 8.0));
            if crate::ui::live_banner::show(ui, theme, &mut self.gradients, area) {
                self.actions.push(Action::StopLive);
            }
            inner.min.y += LIVE_BANNER;
        }
        let mut dock_mixer = None;
        if let Some(voice) = &model.voice {
            let area = Rect::from_min_size(inner.min, vec2(inner.width(), channels::VOICE_DOCK_HEIGHT - 8.0));
            let mut picked = Vec::new();
            dock_mixer = Some(channels::voice_dock(ui, theme, area, voice, &mut picked));
            self.actions.extend(picked.into_iter().map(Action::Dock));
            inner.min.y += channels::VOICE_DOCK_HEIGHT;
        }
        // Tudo numa linha: foto e nome, microfone, som e Configurações.
        let line = Rect::from_min_size(inner.min, vec2(inner.width(), PROFILE));
        let mut x = line.max.x;
        let mut slot = |width: f32| {
            x -= width;
            Rect::from_min_size(pos2(x, line.center().y - 15.0), vec2(width, 30.0))
        };
        let settings = slot(28.0);
        let sound_menu = slot(14.0);
        let deafen = slot(26.0);
        let mic_menu = slot(14.0);
        let mic = slot(26.0);
        let profile = Rect::from_min_max(line.min, pos2(mic.min.x - 2.0, line.max.y));
        // Na voz, o mixer abre pelo botão do painel; fora dela, pela setinha do som.
        self.mixer_button = Some(dock_mixer.unwrap_or(sound_menu));
        (self.mic_button, self.sound_button) = (Some(mic_menu), Some(sound_menu));
        if widgets::icon_button(ui, theme, settings, glyph::SETTINGS, 16.0, "Configurações").clicked() {
            self.actions.push(Action::OpenSettings);
        }
        // Microfone e fone: vermelhos quando desligados (fora da voz também: valem para a próxima vez).
        let danger = solid(theme, "Danger");
        if widgets::icon_button(ui, theme, sound_menu, glyph::CHEVRON_DOWN, 9.0, "Saída de som e mixer").clicked() {
            self.actions.push(Action::SoundMenu);
        }
        let (deafen_tip, deafen_ink) = if model.me.deafened { ("Ligar o som", Some(danger)) } else { ("Desligar o som de todo mundo", None) };
        if widgets::toggle_button(ui, theme, deafen, glyph::HEADPHONES, 16.0, deafen_tip, deafen_ink, model.me.deafened).clicked() {
            self.actions.push(Action::ToggleDeafen);
        }
        if widgets::icon_button(ui, theme, mic_menu, glyph::CHEVRON_DOWN, 9.0, "Escolher o microfone").clicked() {
            self.actions.push(Action::MicMenu);
        }
        let (mic_glyph, mic_tip, mic_ink) = if model.me.muted { (glyph::MIC_OFF, "Ligar o microfone", Some(danger)) } else { (glyph::MIC, "Desligar o microfone", None) };
        if widgets::toggle_button(ui, theme, mic, mic_glyph, 16.0, mic_tip, mic_ink, model.me.muted).clicked() {
            self.actions.push(Action::ToggleMute);
        }
        let response = ui.interact(profile, ui.scope_id().with("perfil"), Sense::click()).hint("Escolher o status, trocar o nome e a foto");
        if response.hovered() {
            ui.painter().rect_filled(profile, 6.0, solid(theme, "SurfaceHover"));
        }
        let face = Rect::from_min_size(pos2(profile.min.x + 2.0, profile.center().y - 18.0), vec2(36.0, 36.0));
        let photo = self.gradients.photo("eu");
        avatar::paint(ui.painter(), &mut self.gradients, face, &Avatar { name: &model.me.name, palette: model.me.palette, photo, font_size: 15.5 });
        avatar::status_dot(ui.painter(), theme, face, model.me.status, "SurfaceSunken", 13.0, 2.5);
        let text_x = face.max.x + 8.0;
        let max_w = profile.max.x - 2.0 - text_x;
        widgets::raw_trimmed(ui, pos2(text_x, profile.center().y - 18.0), &model.me.name, font(14.0, Weight::Bold), solid(theme, "Text"), max_w);
        widgets::text_trimmed(ui, pos2(text_x, profile.center().y + 2.0), &model.me.status_text, font(12.5, Weight::Regular), solid(theme, "TextSubtle"), max_w);
        if response.clicked() {
            self.actions.push(Action::EditProfile);
        }
    }

    /// O modo do tema em uso.
    pub fn mode(&self) -> Mode {
        self.theme.mode
    }
}

/// O seu cartão, embaixo à esquerda: uma linha só.
const PROFILE: f32 = 46.0;
const LIVE_BANNER: f32 = 44.0;

/// O que aconteceu com a divisa de uma coluna.
enum Grip {
    Still,
    /// Arrastando: a divisa vai para este x.
    Dragged(f32),
    Released,
    /// Dois cliques: volta à largura automática.
    Reset,
}

/// A divisa de uma coluna (`ColumnGrip`): uma faixa de 8 px em cima da linha, que acende com o mouse.
fn grip(ui: &Ui, theme: &Theme, name: &str, x: f32, y: Rangef) -> Grip {
    let rect = Rect::from_x_y_ranges(x - 4.0..=x + 4.0, y);
    let id = ui.scope_id().with(name);
    let response = ui.interact(rect, id, Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
    let dragging = response.dragged();
    if dragging || response.hovered() {
        let line = Rect::from_x_y_ranges(x - 1.0..=x + 1.0, y);
        ui.painter().rect_filled(line, 0.0, solid(theme, "Accent").gamma_multiply(if dragging { 1.0 } else { 0.55 }));
    }
    let pointer = response.interact_pointer_pos();
    if response.double_clicked() {
        return Grip::Reset;
    }
    if response.drag_started()
        && let Some(at) = ui.input(|i| i.pointer.press_origin())
    {
        // A divisa não pula para o mouse: ela guarda onde foi pega.
        ui.data_mut(|d| d.insert_temp(id, at.x - x));
    }
    if response.drag_stopped() {
        return Grip::Released;
    }
    if !dragging {
        response.hint("Arraste para mudar a largura (duplo clique volta ao padrão)");
        return Grip::Still;
    }
    let offset = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    pointer.map_or(Grip::Still, |at| Grip::Dragged(at.x - offset))
}

/// O ícone da coluna em movimento: o canto vai de redondo a quadrado e, com o mouse em cima, ele sobe um pouco com sombra.
/// Devolve onde desenhar e o raio do canto.
fn lively(ui: &Ui, theme: &Theme, id: egui::Id, tile: Rect, selected: bool, hovered: bool) -> (Rect, f32) {
    let square = ui.ctx().animate_bool_with_time(id.with("canto"), selected || hovered, tokens::MEDIUM_SECONDS);
    let lift = ui.ctx().animate_bool_with_time(id.with("sobe"), hovered, tokens::MEDIUM_SECONDS);
    let radius = egui::lerp(23.0..=15.0, egui::emath::easing::cubic_out(square));
    let moved = tile.translate(vec2(0.0, -2.0 * egui::emath::easing::back_out(lift)));
    if lift > 0.0 {
        let shadow = Color32::from_black_alpha((110.0 * lift) as u8);
        let below = moved.translate(vec2(0.0, 6.0));
        ui.painter().add(egui::epaint::RectShape::filled(below, radius, shadow.gamma_multiply(if theme.dark() { 1.0 } else { 0.5 })).with_blur_width(14.0));
    }
    (moved, radius)
}

/// A marca à esquerda de um item da coluna dos servidores: pequena com novidades, média com o mouse, grande se aberto.
fn marker(ui: &Ui, theme: &Theme, item: Rect, selected: bool, hovered: bool, unread: bool) {
    let height = if selected {
        36.0
    } else if hovered {
        20.0
    } else if unread {
        8.0
    } else {
        0.0
    };
    let id = ui.scope_id().with(("marca", item.min.y as i32));
    let height = ui.ctx().animate_value_with_time(id, height, tokens::MEDIUM_SECONDS);
    if height < 0.5 {
        return;
    }
    let rect = Rect::from_min_size(pos2(item.min.x, item.center().y - height / 2.0), vec2(4.0, height));
    ui.painter().rect_filled(rect, CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }, solid(theme, "Text"));
}

fn rail_divider(ui: &Ui, theme: &Theme, center_x: f32, y: f32) {
    ui.painter().rect_filled(Rect::from_min_size(pos2(center_x - 15.0, y), vec2(30.0, 2.0)), 1.0, solid(theme, "Divider"));
}

/// O contador no canto de cima à direita de um ícone da coluna (21 de altura, borda grossa na cor do fundo).
fn badge_top_right(ui: &Ui, theme: &Theme, gradients: &mut Gradients, anchor: Rect, text: &str) {
    let w = (widgets::text_width(ui, text, font(10.5, Weight::Bold)) + 10.0 + 5.0).max(21.0);
    let rect = Rect::from_min_size(pos2(anchor.min.x - w, anchor.min.y), vec2(w, 21.0));
    widgets::count_badge(ui, theme, gradients, rect, text, 21.0, Some(("SurfaceSunken", 2.5)));
}

/// O + e a lupa no fim da coluna dos servidores (`ServerAddButton`).
fn rail_add_button(ui: &mut Ui, theme: &Theme, rect: Rect, g: &str, tooltip: &str) -> egui::Response {
    let response = widgets::hit(ui, rect).hint(tooltip);
    let (fill, border, ink, radius) = if response.hovered() {
        (solid(theme, "Success"), solid(theme, "Success"), Color32::from_rgb(0x03, 0x23, 0x1A), 15.0)
    } else {
        (solid(theme, "SurfaceRaised"), solid(theme, "Border"), solid(theme, "Success"), 23.0)
    };
    ui.painter().rect(rect, radius, fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    ui.painter().label(rect.center(), Align2::CENTER_CENTER, g, icon(16.0), ink);
    response
}

/// Um item do topo do Início (`HomeNavItem`): marcado com fundo suave, borda neon e brilho.
fn home_nav_item(ui: &mut Ui, theme: &Theme, rect: Rect, g: &str, label: &str, checked: bool) -> egui::Response {
    let response = widgets::hit(ui, rect);
    let hovered = response.hovered();
    if checked {
        // Brilho do destaque em volta (DropShadowEffect com a cor de destaque, opacidade 0,5).
        let glow = egui::epaint::RectShape::filled(rect, 6.0, fade(theme.solid("AccentColor"), 0.35)).with_blur_width(12.0);
        ui.painter().add(egui::Shape::Rect(glow));
        ui.painter().rect_filled(rect, 6.0, solid(theme, "Background"));
        ui.painter().rect_filled(rect, 6.0, solid(theme, "AccentSoft"));
        widgets::gradient_border(ui, theme, rect, 6.0, "NeonBorder", 1.0);
    } else if hovered {
        ui.painter().rect_filled(rect, 6.0, solid(theme, "SurfaceHover"));
    }
    let ink = if checked || hovered { solid(theme, "Text") } else { solid(theme, "TextMuted") };
    ui.painter().label(pos2(rect.min.x + 11.0 + 9.0, rect.center().y), Align2::CENTER_CENTER, g, icon(15.0), ink);
    ui.painter().label(pos2(rect.min.x + 11.0 + 18.0 + 10.0, rect.center().y), Align2::LEFT_CENTER, label, font(14.0, Weight::Regular), ink);
    response
}
