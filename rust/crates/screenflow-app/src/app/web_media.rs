//! O painel de emojis, GIFs e figurinhas da web, em cima da caixa de escrever (`ChatPage.WebMedia.cs` e
//! `KlipyService.cs`): os emojis guardados no app e a busca do KLIPY. O GIF escolhido é baixado e anexado como um arquivo
//! comum, então quem recebe vê mesmo sem internet.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use super::App;
use super::windows::Window;
use crate::theme::Theme;
use crate::ui::fonts::{Weight, font};
use crate::ui::form;
use crate::ui::paint::Gradients;
use crate::ui::popover::{Popover, Side};
use crate::ui::toast::ToastKind;
use crate::ui::widgets::{self, solid};
use egui::{Align2, Color32, ColorImage, Context, Key, Pos2, Rect, Sense, TextureHandle, TextureOptions, Ui, UiBuilder, pos2, vec2};
use screenflow_room::klipy::{self, EmojiEntry, KlipyItem, KlipyKind, KlipyPage};
use screenflow_room::log;
use screenflow_update::fetch::{self, FetchError};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

const WIDTH: f32 = 440.0;
const HEIGHT: f32 = 470.0;
const PADDING: f32 = 12.0;
const MAX_EMOJIS: usize = 240;
const DEBOUNCE: f64 = 0.45;
const MAX_THUMBS: usize = 300;
const MAX_THUMB_BYTES: u64 = 3 * 1024 * 1024;
const MAX_PAGE_BYTES: u64 = 8 * 1024 * 1024;

static EMOJIS: LazyLock<Vec<EmojiEntry>> = LazyLock::new(|| klipy::parse_emojis(include_str!("../../assets/emoji.txt")));

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Emojis,
    Gifs,
    Stickers,
}

/// As miniaturas já baixadas, pelo endereço (nada: não abriu).
#[derive(Default)]
pub(super) struct Thumbs {
    items: HashMap<String, Option<TextureHandle>>,
}

enum Message {
    Page(u64, Result<KlipyPage, String>),
    Downloaded(Result<PathBuf, ()>),
}

enum Do {
    Insert(String),
    Pick(usize),
    OwnStickers,
    ForgetKey,
    SaveKey,
    KeyPage,
    More,
    Thumb(String),
}

pub(super) struct WebPicker {
    popover: Popover,
    direct: bool,
    tab: Tab,
    group: &'static str,
    search: String,
    focus: bool,
    key: String,
    key_problem: bool,
    /// O que foi buscado por último, e quando buscar o que mudou depois.
    asked: Option<(Tab, String)>,
    due: f64,
    /// Só a última busca vale.
    query: u64,
    items: Vec<KlipyItem>,
    page: i32,
    more: bool,
    loading: bool,
    status: String,
    busy: bool,
    top: bool,
    inbox: Arc<Mutex<Vec<Message>>>,
}

/// A chave da pessoa ou, sem ela, a do ScreenFlow.
fn active_key(own: Option<&str>) -> Option<String> {
    let own = own.filter(|key| klipy::is_valid_key(Some(key)));
    own.or(Some(klipy::BUILT_IN_KEY)).filter(|key| klipy::is_valid_key(Some(key))).map(str::to_owned)
}

fn user_agent() -> String {
    format!("ScreenFlow/{}", env!("CARGO_PKG_VERSION"))
}

fn trusted(url: Option<&str>) -> bool {
    url.and_then(klipy::parse_https).is_some_and(|url| klipy::is_klipy_url(&url))
}

fn search(url: &str) -> Result<KlipyPage, String> {
    // Os testes não saem para a internet.
    if cfg!(test) {
        return Err("sem rede nos testes".into());
    }
    // O endereço tem a chave: o registro fica só com o tipo do erro.
    let (status, data) = fetch::get(&user_agent(), url, MAX_PAGE_BYTES, trusted).map_err(|error| {
        log::warn(&format!("KLIPY: falha na busca ({error:?})."));
        "Sem conexão com o KLIPY. Confira a internet deste PC."
    })?;
    let json = String::from_utf8_lossy(&data);
    if !(200..300).contains(&status) && !json.trim_start().starts_with('{') {
        return Err(format!("O KLIPY respondeu com erro ({status}). Tente de novo daqui a pouco."));
    }
    klipy::parse(&json).map_err(|error| match error {
        klipy::KlipyError::Json => "O KLIPY mandou uma resposta que o app não entendeu.".into(),
        klipy::KlipyError::Refused(reason) => reason,
    })
}

fn download(url: &str, max: u64) -> Result<Vec<u8>, FetchError> {
    let (status, data) = fetch::get(&user_agent(), url, max, trusted)?;
    if (200..300).contains(&status) { Ok(data) } else { Err(FetchError::Network) }
}

/// Baixa o GIF para a pasta dos GIFs do app: é de lá que quem está na conversa recebe ele (a pasta temporária é limpa pelo
/// Windows).
fn download_for_chat(item: &KlipyItem, folder: &std::path::Path) -> Result<PathBuf, ()> {
    let data = download(&item.file, klipy::MAX_FILE_BYTES as u64).map_err(|error| log::warn(&format!("KLIPY: não deu para baixar o arquivo ({error:?}).")))?;
    let path = item.file.split(['?', '#']).next().unwrap_or_default().to_lowercase();
    let extension = if path.ends_with(".png") { "png" } else { "gif" };
    // O nome vem só de letras e números (nada de caminho vindo de fora).
    let safe: String = item.slug.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
    let name = if safe.is_empty() { "klipy" } else { &safe };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let target = folder.join(format!("{name}-{}.{extension}", &id[..8]));
    std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&target, data)).map_err(|error| log::warn(&format!("KLIPY: o arquivo não foi guardado: {error}")))?;
    Ok(target)
}

impl WebPicker {
    fn new(ctx: &Context, direct: bool, tab: Tab, row: Rect) -> Self {
        let at = pos2(row.max.x - WIDTH, row.min.y - 8.0);
        Self {
            popover: Popover::new(ctx, at, Side::Above, WIDTH, PADDING),
            direct,
            tab,
            group: "",
            search: String::new(),
            focus: true,
            key: String::new(),
            key_problem: false,
            asked: None,
            due: 0.0,
            query: 0,
            items: Vec::new(),
            page: 0,
            more: false,
            loading: false,
            status: String::new(),
            busy: false,
            top: false,
            inbox: Default::default(),
        }
    }

    /// Busca (a próxima página, se `more`).
    fn load(&mut self, app: &mut App, more: bool) {
        let settings = &mut app.store.current;
        let Some(key) = active_key(settings.klipy_api_key.as_deref()) else { return };
        let customer = match settings.klipy_customer_id.clone().filter(|id| !id.is_empty()) {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                settings.klipy_customer_id = Some(id.clone());
                app.save("o id do KLIPY");
                id
            }
        };
        let text = self.search.trim().to_owned();
        if !more {
            self.query += 1;
            self.page = 0;
            self.more = false;
            self.items.clear();
            self.top = true;
            self.status = if text.is_empty() { "Carregando os mais usados…" } else { "Buscando…" }.into();
        }
        self.loading = true;
        let kind = if self.tab == Tab::Stickers { KlipyKind::Stickers } else { KlipyKind::Gifs };
        let locale = app.platform.country();
        let Some(url) = klipy::search_url(&key, kind, Some(&text), self.page + 1, &customer, locale.as_deref(), klipy::PAGE_SIZE) else { return };
        let (id, inbox) = (self.query, self.inbox.clone());
        app.jobs.run("busca de GIFs", move || search(&url), move |_, ctx, page| {
            inbox.lock().unwrap_or_else(PoisonError::into_inner).push(Message::Page(id, page));
            ctx.request_repaint();
        });
    }

    /// Falso: fechou (o GIF já está anexado).
    fn receive(&mut self, app: &mut App) -> bool {
        for message in std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner)) {
            match message {
                Message::Page(id, _) if id != self.query => {}
                Message::Page(_, Ok(page)) => {
                    self.loading = false;
                    self.page += 1;
                    self.more = page.has_next && !page.items.is_empty();
                    self.items.extend(page.items);
                    self.status = match (self.items.is_empty(), self.search.trim().is_empty()) {
                        (true, true) => "Nada por aqui agora.".into(),
                        (true, false) => "Nada encontrado. Tente outra palavra.".into(),
                        (false, _) => String::new(),
                    };
                }
                Message::Page(_, Err(problem)) => (self.loading, self.more, self.status) = (false, false, problem),
                Message::Downloaded(Ok(path)) => {
                    app.attach_files(self.direct, vec![path]);
                    app.view(self.direct).focus = true;
                    return false;
                }
                Message::Downloaded(Err(())) => (self.busy, self.status) = (false, "Não deu para baixar esse. Tente outro.".into()),
            }
        }
        true
    }

    fn draw(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, own_key: bool, has_key: bool, thumbs: &Thumbs) -> Option<Do> {
        let (area, _) = ui.allocate_exact_size(vec2(WIDTH - 2.0 * PADDING, HEIGHT - 2.0 * PADDING), Sense::hover());
        let mut act = None;
        let mut x = area.min.x;
        for (tab, label) in [(Tab::Emojis, "Emojis"), (Tab::Gifs, "GIFs"), (Tab::Stickers, "Figurinhas")] {
            let w = widgets::button_width(ui, label, 13.0, 14.0);
            if widgets::segment(ui, theme, Rect::from_min_size(pos2(x, area.min.y), vec2(w, 30.0)), label, self.tab == tab).clicked() && self.tab != tab {
                (self.tab, self.focus) = (tab, true);
                self.search.clear();
            }
            x += w + 6.0;
        }
        let mut y = area.min.y + 38.0;
        let web = self.tab != Tab::Emojis;
        let form = web && !has_key;
        if !form {
            let hint = if web { klipy::SEARCH_PLACEHOLDER } else { "Buscar emoji (em inglês: smile, heart, cat…)" };
            let response = widgets::text_box(ui, theme, Rect::from_min_size(pos2(area.min.x, y), vec2(area.width(), 36.0)), &mut self.search, hint, 14.0, vec2(12.0, 0.0));
            if std::mem::take(&mut self.focus) {
                response.request_focus();
            }
            y += 44.0;
        }

        let foot = area.max.y - 9.0;
        let small = font(11.5, Weight::SemiBold);
        if web {
            widgets::text(ui, pos2(area.min.x, foot), Align2::LEFT_CENTER, "Powered by KLIPY", font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
        }
        let mut right = area.max.x;
        if web && own_key {
            let response = widgets::link(ui, theme, pos2(right, foot), Align2::RIGHT_CENTER, "Usar a chave do ScreenFlow", small.clone());
            right = response.rect.min.x - 10.0;
            if response.clicked() {
                act = Some(Do::ForgetKey);
            }
        }
        if self.tab != Tab::Gifs && widgets::link(ui, theme, pos2(right, foot), Align2::RIGHT_CENTER, "Minhas figurinhas", small).clicked() {
            act = Some(Do::OwnStickers);
        }
        let bottom = area.max.y - 26.0;

        if form {
            return act.or(self.key_form(ui, theme, gradients, Rect::from_min_max(pos2(area.min.x + 4.0, y + 6.0), pos2(area.max.x - 4.0, bottom))));
        }
        let query = self.search.trim().to_owned();
        let emojis: Vec<&EmojiEntry> = if web {
            Vec::new()
        } else {
            act = act.or(self.groups(ui, theme, pos2(area.min.x, y)));
            y += 38.0;
            if query.is_empty() { EMOJIS.iter().filter(|e| e.group == self.group).collect() } else { klipy::search_emojis(&EMOJIS, &query).into_iter().take(MAX_EMOJIS).collect() }
        };
        let status = if !web && emojis.is_empty() { "Nenhum emoji com esse nome (a busca é pelos nomes em inglês)." } else if web { &self.status } else { "" };
        if !status.is_empty() {
            let at = Rect::from_min_size(pos2(area.min.x + 4.0, y + 2.0), vec2(area.width() - 8.0, 20.0));
            widgets::text_trimmed(ui, at.min, status, font(12.5, Weight::Regular), solid(theme, "TextMuted"), at.width());
            y += 24.0;
        }
        let grid = Rect::from_min_max(pos2(area.min.x, y), pos2(area.max.x, bottom));
        ui.scope_builder(UiBuilder::new().max_rect(grid), |ui| {
            let mut scroll = widgets::scroll(ui, if web { "web-grade" } else { "emoji-grade" }).max_height(grid.height());
            if std::mem::take(&mut self.top) {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            let shown = scroll.show(ui, |ui| {
                if web { self.web_grid(ui, theme, gradients, thumbs) } else { emoji_grid(ui, theme, &emojis) }
            });
            act = act.take().or(shown.inner);
            // Perto do fim: a próxima página.
            let near = shown.state.unclamped_offset().y + shown.inner_rect.height() >= shown.content_size.y - 160.0;
            if act.is_none() && web && self.more && !self.loading && near {
                act = Some(Do::More);
            }
        });
        act
    }

    /// Uma carinha por grupo de emojis.
    fn groups(&mut self, ui: &mut Ui, theme: &Theme, at: Pos2) -> Option<Do> {
        let mut groups: Vec<&'static EmojiEntry> = Vec::new();
        for entry in EMOJIS.iter() {
            if groups.last().is_none_or(|last| last.group != entry.group) && !groups.iter().any(|g| g.group == entry.group) {
                groups.push(entry);
            }
        }
        if self.group.is_empty() {
            self.group = groups.first().map_or("", |first| &first.group);
        }
        for (i, first) in groups.iter().enumerate() {
            let rect = Rect::from_min_size(at + vec2(i as f32 * 38.0, 0.0), vec2(38.0, 32.0));
            let response = widgets::hit(ui, rect).hint(&first.group);
            if self.group == first.group || response.hovered() {
                ui.painter().rect_filled(rect, 10.0, solid(theme, if self.group == first.group { "AccentSoft" } else { "SurfaceHover" }));
            }
            ui.painter().label(rect.center(), Align2::CENTER_CENTER, &first.emoji, font(17.0, Weight::Regular), solid(theme, "Text"));
            if response.clicked() {
                (self.group, self.top) = (&first.group, true);
                self.search.clear();
            }
        }
        None
    }

    fn web_grid(&self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, thumbs: &Thumbs) -> Option<Do> {
        let _ = &gradients;
        let stickers = self.tab == Tab::Stickers;
        let cell = if stickers { vec2(96.0, 96.0) } else { vec2(134.0, 100.0) };
        let columns = ((ui.available_width() + 4.0) / (cell.x + 4.0)).floor().max(1.0) as usize;
        let rows = self.items.len().div_ceil(columns);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), rows as f32 * (cell.y + 4.0)), Sense::hover());
        let mut act = None;
        for (i, item) in self.items.iter().enumerate() {
            let rect = Rect::from_min_size(area.min + vec2((i % columns) as f32 * (cell.x + 4.0), (i / columns) as f32 * (cell.y + 4.0)), cell);
            if !ui.is_rect_visible(rect) {
                continue;
            }
            ui.painter().rect_filled(rect, 8.0, solid(theme, if stickers { "SurfaceHover" } else { "Surface" }));
            match thumbs.items.get(&item.preview) {
                Some(Some(texture)) if stickers => Gradients::contain(ui.painter(), texture.id(), texture.resolution_vec2(), rect),
                Some(Some(texture)) => Gradients::cover(ui.painter(), texture.id(), texture.resolution_vec2(), rect, 8.0),
                Some(None) => {}
                None => act = act.or(Some(Do::Thumb(item.preview.clone()))),
            }
            let response = widgets::hit(ui, rect);
            let response = if item.title.is_empty() { response } else { response.on_hover_text(item.title.as_str()) };
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().rect_filled(rect, 8.0, Color32::from_white_alpha(18));
            }
            if response.clicked() && !self.busy {
                act = Some(Do::Pick(i));
            }
        }
        act
    }

    fn key_form(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, area: Rect) -> Option<Do> {
        let mut act = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let (title, _) = ui.allocate_exact_size(vec2(area.width(), 25.0), Sense::hover());
            widgets::text(ui, title.min, Align2::LEFT_TOP, "GIFs e figurinhas da web", font(15.0, Weight::SemiBold), solid(theme, "Text"));
            let text = "Os GIFs e figurinhas vêm do KLIPY, uma biblioteca pública e grátis. Ela pede uma chave, que é de graça: crie uma conta de desenvolvedor no KLIPY, crie um app e copie a chave (API key). Cole aqui uma vez só; ela fica só neste PC. Quem recebe o GIF não precisa de chave.";
            form::paragraph(ui, text, font(12.5, Weight::Regular), solid(theme, "TextMuted"), 17.0);
            ui.add_space(10.0);
            if form::link(ui, theme, "Pegar a chave grátis no KLIPY", 14.0).clicked() {
                act = Some(Do::KeyPage);
            }
            ui.add_space(12.0);
            let field = form::text_field(ui, theme, &mut self.key, "Cole a chave do KLIPY aqui", 0.0);
            if self.key_problem {
                ui.add_space(6.0);
                form::paragraph(ui, "Isso não parece uma chave do KLIPY (só letras, números, - e _, sem espaços).", font(12.0, Weight::Regular), solid(theme, "Danger"), 16.0);
            }
            ui.add_space(10.0);
            let w = widgets::button_width(ui, "Salvar a chave", 14.0, 18.0);
            let (row, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
            if widgets::primary_button(ui, theme, gradients, row, "Salvar a chave", 14.0).clicked() || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
                act = Some(Do::SaveKey);
            }
        });
        act
    }
}

fn emoji_grid(ui: &mut Ui, theme: &Theme, emojis: &[&EmojiEntry]) -> Option<Do> {
    const CELL: f32 = 40.0;
    let columns = (ui.available_width() / CELL).floor().max(1.0) as usize;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), emojis.len().div_ceil(columns) as f32 * CELL), Sense::hover());
    let mut act = None;
    for (i, entry) in emojis.iter().enumerate() {
        let rect = Rect::from_min_size(area.min + vec2((i % columns) as f32, (i / columns) as f32) * CELL, vec2(CELL, CELL));
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let response = widgets::hit(ui, rect).on_hover_text(entry.name.as_str());
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, solid(theme, "SurfaceHover"));
        }
        ui.painter().label(rect.center(), Align2::CENTER_CENTER, &entry.emoji, font(24.0, Weight::Regular), solid(theme, "Text"));
        if response.clicked() {
            act = Some(Do::Insert(entry.emoji.clone()));
        }
    }
    act
}

impl Window for WebPicker {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        if !self.receive(app) {
            return false;
        }
        let own_key = klipy::is_valid_key(app.store.current.klipy_api_key.as_deref());
        let has_key = active_key(app.store.current.klipy_api_key.as_deref()).is_some();
        if self.tab != Tab::Emojis && has_key {
            let now = ctx.input(|i| i.time);
            let wanted = (self.tab, self.search.trim().to_owned());
            match &self.asked {
                Some(asked) if *asked == wanted => {}
                // Trocar de aba busca na hora; escrever, depois de uma pausa.
                Some(asked) if asked.0 == wanted.0 && self.due <= 0.0 => {
                    self.due = now + DEBOUNCE;
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(DEBOUNCE));
                }
                Some(asked) if asked.0 == wanted.0 && now < self.due => ctx.request_repaint_after(std::time::Duration::from_secs_f64(self.due - now)),
                _ => {
                    (self.asked, self.due) = (Some(wanted), 0.0);
                    self.load(app, false);
                }
            }
        } else {
            self.asked = None;
        }
        let thumbs = std::mem::take(&mut app.thumbs);
        let mut act = None;
        let mut popover = self.popover;
        let closed = app.shell.overlay(ui, |ui, theme, gradients| {
            popover.show(ui, theme, gradients, |ui, gradients| act = self.draw(ui, theme, gradients, own_key, has_key, &thumbs))
        });
        self.popover = popover;
        app.thumbs = thumbs;
        match act {
            None => {}
            Some(Do::Insert(emoji)) => {
                let shift = ctx.input(|i| i.modifiers.shift);
                let view = app.view(self.direct);
                view.insert.push_str(&emoji);
                // Com Shift, o painel fica aberto para escolher mais de um.
                view.focus = !shift;
                return !closed && shift;
            }
            Some(Do::Pick(i)) => {
                let Some(item) = self.items.get(i).cloned() else { return !closed };
                (self.busy, self.status) = (true, "Baixando…".into());
                let inbox = self.inbox.clone();
                let folder = app.files.gifs();
                app.jobs.run("baixar GIF", move || download_for_chat(&item, &folder), move |_, ctx, path| {
                    inbox.lock().unwrap_or_else(PoisonError::into_inner).push(Message::Downloaded(path));
                    ctx.request_repaint();
                });
            }
            Some(Do::OwnStickers) => {
                app.open_sticker_panel(ctx, None);
                return false;
            }
            Some(Do::ForgetKey) => {
                app.store.current.klipy_api_key = None;
                app.save("a chave do KLIPY");
                self.asked = None;
            }
            Some(Do::SaveKey) => {
                let key = self.key.trim().to_owned();
                self.key_problem = !klipy::is_valid_key(Some(&key));
                if !self.key_problem {
                    app.store.current.klipy_api_key = Some(key);
                    app.save("a chave do KLIPY");
                }
            }
            Some(Do::KeyPage) => {
                if let Err(problem) = app.platform.open(klipy::KEY_PAGE) {
                    app.toasts.push(ToastKind::Warning, format!("Não deu para abrir o site do KLIPY: {problem}"));
                }
            }
            Some(Do::More) => self.load(app, true),
            Some(Do::Thumb(url)) => app.load_thumb(ctx, url),
        }
        !closed
    }
}

impl App {
    pub(super) fn open_web_picker(&mut self, ctx: &Context, tab: Tab) {
        let direct = self.in_direct();
        if let Some(row) = self.view(direct).composer_row {
            self.open_window(WebPicker::new(ctx, direct, tab, row));
        }
    }

    /// Baixa uma miniatura da grade.
    fn load_thumb(&mut self, ctx: &Context, url: String) {
        if self.thumbs.items.len() >= MAX_THUMBS {
            self.thumbs.items.clear();
        }
        self.thumbs.items.insert(url.clone(), None);
        // A próxima que falta é pedida no quadro seguinte.
        ctx.request_repaint();
        self.jobs.run(
            "miniatura do KLIPY",
            {
                let url = url.clone();
                move || {
                    let data = download(&url, MAX_THUMB_BYTES).ok()?;
                    Some(image::load_from_memory(&data).ok()?.thumbnail(280, 280).to_rgba8())
                }
            },
            move |app, ctx, image| {
                let texture = image.map(|image| {
                    let size = [image.width() as usize, image.height() as usize];
                    ctx.load_texture("klipy", ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR)
                });
                app.thumbs.items.insert(url, texture);
                ctx.request_repaint();
            },
        );
    }
}
