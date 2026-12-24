//! "Cargos" de um servidor (`ServerRolesWindow.cs`): o dono, o nome e a foto para todo mundo, os cargos, as pessoas e os
//! emojis. O que vale vem sempre do servidor; aqui só fica o que ainda está sendo digitado.

use crate::i18n::ResponseTr as _;
use super::App;
use super::servers::{colored, limit, segments};
use super::windows::Window;
use crate::pages::transmit::check_box;
use crate::pictures;
use crate::desk::{FileDialog, Filter};
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::dialog::{self, Dialog, Head};
use crate::ui::fonts::{Weight, font};
use crate::ui::form::{self, Tile};
use crate::ui::paint::Gradients;
use crate::ui::widgets::{self, solid};
use egui::epaint::RectShape;
use egui::{Align2, Color32, ColorImage, Context, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui, pos2, vec2};
use screenflow_room::archive::LocalTime;
use screenflow_room::governance::{self, EVERYONE_ROLE_ID, EVERYONE_ROLE_NAME, MAX_ROLE_NAME_LENGTH, MAX_ROLE_POSITION, RoleDefinition, SpaceEmoji, SpaceRole, permission};
use screenflow_room::net_time::NetTime;
use screenflow_room::rules::SpaceGovernanceState;
use screenflow_room::spaces::MAX_SPACE_NAME_LENGTH;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

const SWATCHES: [i32; 8] = [0, 0x2EE6A6, 0x22D3EE, 0x5B9BFF, 0x8B6CFF, 0xFF4D8D, 0xFF7A59, 0xFFB547];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Server,
    Roles,
    People,
    Emojis,
}

/// O que chega de fora da janela: a foto escolhida e o que deu errado.
#[derive(Default)]
struct Inbox {
    icon: Option<Vec<u8>>,
    problem: Option<String>,
    /// O último pedido deu certo: a mensagem de erro some.
    clear: bool,
}

type Mail = Arc<Mutex<Inbox>>;

struct ProfileDraft {
    name: String,
    color: i32,
    /// Vazia: tirar a foto. Nada: fica a que está.
    icon: Option<Vec<u8>>,
    texture: Option<TextureHandle>,
}

struct RoleDraft {
    /// O cargo como estava quando a edição começou: mudou no servidor, a edição recomeça.
    base: SpaceRole,
    name: String,
    color: i32,
    position: String,
    permissions: u64,
}

impl RoleDraft {
    fn of(role: &SpaceRole) -> Self {
        Self { base: role.clone(), name: role.name.clone(), color: role.color, position: role.position.to_string(), permissions: role.permissions }
    }
}

pub(super) struct Roles {
    id: Uuid,
    section: Section,
    problem: Option<String>,
    mail: Mail,
    profile: Option<ProfileDraft>,
    role: Option<RoleDraft>,
    emoji_name: String,
    /// As imagens dos emojis e a foto do servidor já abertas, pelo id.
    pictures: HashMap<String, TextureHandle>,
}

/// O que foi clicado neste quadro.
enum Act {
    Claim,
    AcceptOwner,
    KeepOwner,
    ChoosePhoto,
    SaveProfile,
    Public(bool),
    NewRole,
    SaveRole,
    DeleteRole(String, String),
    MemberRoles(Uuid, Vec<String>),
    AcceptKey(Uuid),
    Exclude(Uuid, String, Option<Duration>),
    Restore(Uuid),
    Transfer(Uuid, String),
    RemoveEmoji(i32),
    AddEmoji,
}

struct Member {
    id: Uuid,
    name: String,
    online: bool,
    key_changed: bool,
    can_roles: bool,
    can_kick: bool,
    can_ban: bool,
}

/// O servidor como está agora, copiado para desenhar.
struct Snapshot {
    title: String,
    me: Uuid,
    owner_name: Option<String>,
    is_owner: bool,
    public: bool,
    other_owner: Option<String>,
    can_profile: bool,
    can_roles: bool,
    can_emojis: bool,
    rules: SpaceGovernanceState,
    people: Vec<Member>,
}

impl Roles {
    pub(super) fn new(id: Uuid, section: Section) -> Self {
        Self { id, section, problem: None, mail: Mail::default(), profile: None, role: None, emoji_name: String::new(), pictures: HashMap::new() }
    }

    fn read(&self, app: &App) -> Option<Snapshot> {
        let server = app.rooms.server(Some(self.id))?;
        let space = server.space()?;
        let rules = space.rules.clone();
        let me = app.rooms.self_id();
        let known = crate::room::space::lock(&space.members).all();
        let name_of = |id: Uuid| {
            let live = server.person(id).map(|p| p.name.clone());
            live.or_else(|| known.iter().find(|m| m.id == id).map(|m| m.name.clone()))
                .unwrap_or_else(|| if id == me { "você".into() } else { format!("alguém ({})", &id.simple().to_string()[..6]) })
        };
        let mut people = Vec::new();
        if self.section == Section::People {
            let mut ids: Vec<Uuid> = known.iter().map(|m| m.id).collect();
            ids.extend(server.people().iter().map(|p| p.id));
            ids.extend(rules.members.keys().chain(rules.sanctions.keys()).copied());
            ids.sort_unstable();
            ids.dedup();
            people = ids
                .into_iter()
                .filter(|id| *id != me)
                .map(|id| Member {
                    id,
                    name: name_of(id),
                    online: server.person(id).is_some(),
                    key_changed: known.iter().any(|m| m.id == id && m.key_changed),
                    can_roles: server.can_act_on(id, permission::MANAGE_ROLES),
                    can_kick: server.can_act_on(id, permission::KICK),
                    can_ban: server.can_act_on(id, permission::BAN),
                })
                .collect();
            people.sort_by_cached_key(|p| (!p.online, std::cmp::Reverse(rules.rank_of(p.id)), p.name.to_lowercase()));
        }
        Some(Snapshot {
            title: server.title().to_owned(),
            me,
            owner_name: rules.owner().map(name_of),
            is_owner: server.is_owner(),
            public: server.is_public(),
            other_owner: server.other_owner(),
            can_profile: rules.has_owner() && server.can(permission::MANAGE_SERVER),
            can_roles: rules.has_owner() && server.can(permission::MANAGE_ROLES),
            can_emojis: server.can(permission::MANAGE_EMOJIS),
            rules,
            people,
        })
    }

    /// Abre as imagens que já chegaram e ainda não estão na placa de vídeo.
    fn load_pictures(&mut self, app: &App, ctx: &Context, rules: &SpaceGovernanceState) {
        let icons = rules.emojis.values().map(|emoji| &emoji.icon).chain(rules.profile.as_ref().and_then(|p| p.icon.as_ref()));
        for icon in icons {
            if self.pictures.contains_key(&icon.id) {
                continue;
            }
            if let Some(texture) = app.rooms.blob(&icon.id).and_then(|data| texture(ctx, &icon.id, &data)) {
                self.pictures.insert(icon.id.clone(), texture);
            }
        }
    }
}

fn texture(ctx: &Context, name: &str, data: &[u8]) -> Option<TextureHandle> {
    let image = pictures::decode(data, pictures::AVATAR_SIDE)?;
    let size = [image.width() as usize, image.height() as usize];
    Some(ctx.load_texture(format!("cargos-{name}"), ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR))
}

fn rgb(color: i32) -> Color32 {
    Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

impl Window for Roles {
    fn show(&mut self, app: &mut App, ui: &mut Ui, ctx: &Context) -> bool {
        let Some(snapshot) = self.read(app) else { return false };
        self.load_pictures(app, ctx, &snapshot.rules);
        if let Ok(mut mail) = self.mail.lock() {
            if std::mem::take(&mut mail.clear) {
                self.problem = None;
            }
            if let Some(problem) = mail.problem.take() {
                self.problem = Some(problem);
            }
            if let (Some(icon), Some(profile)) = (mail.icon.take(), &mut self.profile) {
                profile.texture = texture(ctx, "nova", &icon);
                profile.icon = Some(icon);
            }
        }
        let title = format!("Cargos de {}", snapshot.title);
        let head = Head {
            tile: Tile::Violet,
            glyph: "\u{E734}",
            title: &title,
            message: "Quem criou o servidor é o dono e pode tudo. Os cargos dão poderes às outras pessoas; cada um só mexe em quem está abaixo dele.",
            confirm: "",
            cancel: "Fechar",
            width: 660.0,
        };
        let mut acts = Vec::new();
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, true, |ui, gradients| {
                let tabs = [(Section::Server, "Servidor"), (Section::Roles, "Cargos"), (Section::People, "Pessoas"), (Section::Emojis, "Emojis")];
                if let Some(section) = segments(ui, theme, &tabs, self.section) {
                    self.section = section;
                    self.problem = None;
                }
                // O erro fica em cima: a janela rola e embaixo ele podia não aparecer.
                if let Some(problem) = &self.problem {
                    colored(ui, theme, problem, "Danger", 12.0);
                }
                match self.section {
                    Section::Server => self.server_panel(ui, theme, gradients, &snapshot, &mut acts),
                    Section::Roles => self.roles_panel(ui, theme, gradients, &snapshot, &mut acts),
                    Section::People => people_panel(ui, theme, gradients, &snapshot, &mut acts),
                    Section::Emojis => self.emojis_panel(ui, theme, &snapshot, &mut acts),
                }
            })
        });
        for act in acts {
            self.act(app, &snapshot, act);
        }
        answer.is_none() || !app.asks.is_empty()
    }
}

// ───────────────────────── Peças ─────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Primary,
    Plain,
    Danger,
}

/// Um botão do tamanho do texto, na linha atual.
fn action(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, look: Look, label: &str, height: f32) -> bool {
    let width = widgets::button_width(ui, label, 13.0, 14.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    match look {
        Look::Primary => widgets::primary_button(ui, theme, gradients, rect, label, 13.0).clicked(),
        Look::Plain => widgets::button(ui, theme, rect, label, 13.0).clicked(),
        Look::Danger => dialog::danger_button(ui, theme, rect, label),
    }
}

fn row(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        body(ui);
    });
}

/// Uma caixinha com o nome do lado. Diz se foi clicada.
fn check(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, on: bool, enabled: bool, text: &str, hint: &str) -> bool {
    let width = 28.0 + widgets::text_width(ui, text, font(13.0, Weight::Regular));
    let mut clicked = false;
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
        check_box(ui, theme, gradients, Rect::from_center_size(pos2(rect.min.x + 9.0, rect.center().y), vec2(18.0, 18.0)), on);
        widgets::text(ui, pos2(rect.min.x + 26.0, rect.center().y), Align2::LEFT_CENTER, text, font(13.0, Weight::Regular), solid(theme, "Text"));
        clicked = response.clicked();
        if !hint.is_empty() {
            response.hint(hint);
        }
    });
    clicked
}

/// As bolinhas de cor.
fn swatches(ui: &mut Ui, theme: &Theme, current: &mut i32, enabled: bool) {
    ui.add_space(10.0);
    let (row, _) = ui.allocate_exact_size(vec2(SWATCHES.len() as f32 * 30.0, 24.0), Sense::hover());
    for (index, swatch) in SWATCHES.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(row.min.x + index as f32 * 30.0, row.min.y), vec2(24.0, 24.0));
        let response = widgets::hit(ui, rect);
        let fill = if *swatch == 0 { Color32::TRANSPARENT } else { rgb(*swatch) };
        let ring = solid(theme, if swatch == current { "Text" } else { "Border" });
        ui.painter().circle(rect.center(), 11.0, fill, Stroke::new(2.0, ring));
        if enabled && response.clicked() {
            *current = *swatch;
        }
        if *swatch == 0 {
            response.hint("Sem cor");
        }
    }
}

// ───────────────────────── Servidor e cargos ─────────────────────────

impl Roles {
    fn server_panel(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, s: &Snapshot, acts: &mut Vec<Act>) {
        form::label(ui, theme, "Dono");
        if let Some(owner) = &s.owner_name {
            let who = if s.is_owner { "Você é o dono deste servidor.".to_owned() } else { format!("O dono é {owner}.") };
            form::paragraph(ui, &who, font(14.0, Weight::Regular), solid(theme, "Text"), 21.0);
            if let Some(charter) = &s.rules.charter {
                ui.add_space(6.0);
                form::caption(ui, theme, &format!("Código da chave do dono: {}. Se alguém disser que é o dono, confira este código com ele.", charter.owner_fingerprint()), 0.0);
            }
        } else {
            form::caption(ui, theme, "Este servidor ainda não tem dono (os pela rede do Radmin e os criados antes da 1.6.0 começam assim). Se foi você que criou, vire o dono: quem reivindicar primeiro vira o dono para todo mundo do servidor.", 10.0);
            if action(ui, theme, gradients, Look::Primary, "Virar o dono deste servidor", 40.0) {
                acts.push(Act::Claim);
            }
        }
        if let Some(key) = &s.other_owner {
            ui.add_space(12.0);
            colored(ui, theme, &format!("Alguém do servidor diz que o dono é outra pessoa (chave {key}). O ScreenFlow continua com o dono que já conhecia. Aceite só se o dono confirmar que trocou de PC ou reinstalou."), "Amber", 8.0);
            row(ui, |ui| {
                if action(ui, theme, gradients, Look::Plain, "Aceitar o outro dono", 38.0) {
                    acts.push(Act::AcceptOwner);
                }
                if action(ui, theme, gradients, Look::Plain, "Manter o atual", 38.0) {
                    acts.push(Act::KeepOwner);
                }
            });
        }

        ui.add_space(22.0);
        form::label(ui, theme, "Como o servidor aparece para todos");
        let profile = s.rules.profile.as_ref();
        let draft = self.profile.get_or_insert_with(|| ProfileDraft {
            name: profile.map_or_else(|| s.title.clone(), |p| p.name.clone()),
            color: profile.map_or(0, |p| p.color),
            icon: None,
            texture: None,
        });
        let top = ui.cursor().min;
        let photo = Rect::from_min_size(top, vec2(64.0, 64.0));
        ui.painter().rect_filled(photo, 18.0, solid(theme, "SurfaceRaised"));
        let removed = draft.icon.as_ref().is_some_and(Vec::is_empty);
        let known = profile.and_then(|p| p.icon.as_ref()).and_then(|icon| self.pictures.get(&icon.id)).filter(|_| !removed);
        match draft.texture.as_ref().or(known) {
            Some(texture) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().add(RectShape::filled(photo, 18.0, Color32::WHITE).with_texture(texture.id(), uv));
            }
            None => {
                widgets::text(ui, photo.center(), Align2::CENTER_CENTER, &avatar::initial(&s.title), font(24.0, Weight::SemiBold), solid(theme, "Text"));
            }
        }
        let has_photo = !removed && (draft.icon.is_some() || profile.is_some_and(|p| p.icon.is_some()));
        ui.horizontal(|ui| {
            ui.add_space(80.0);
            ui.vertical(|ui| {
                ui.add_enabled_ui(s.can_profile, |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    form::text_field(ui, theme, &mut draft.name, "", 0.0);
                    limit(&mut draft.name, MAX_SPACE_NAME_LENGTH);
                    swatches(ui, theme, &mut draft.color, s.can_profile);
                    ui.add_space(10.0);
                    row(ui, |ui| {
                        if action(ui, theme, gradients, Look::Plain, "Escolher a foto…", 38.0) {
                            acts.push(Act::ChoosePhoto);
                        }
                        ui.add_enabled_ui(has_photo, |ui| {
                            if action(ui, theme, gradients, Look::Plain, "Tirar a foto", 38.0) {
                                draft.icon = Some(Vec::new());
                                draft.texture = None;
                            }
                        });
                    });
                });
            });
        });
        ui.add_space(14.0);
        if s.can_profile {
            if action(ui, theme, gradients, Look::Primary, "Salvar para todos", 40.0) {
                acts.push(Act::SaveProfile);
            }
            ui.add_space(6.0);
            form::caption(ui, theme, "O nome e a foto são os mesmos para todo mundo no servidor.", 0.0);
        } else {
            let text = if s.rules.has_owner() {
                "Só o dono e quem tem um cargo com \"Gerenciar o servidor\" mudam a foto e o nome."
            } else {
                "Depois que o servidor tiver dono, ele muda a foto e o nome para todo mundo."
            };
            form::caption(ui, theme, text, 0.0);
        }
        if s.is_owner {
            ui.add_space(18.0);
            form::label(ui, theme, "Servidor público");
            let mut on = s.public;
            if form::switch(ui, theme, gradients, &mut on, "Mostrar este servidor para quem está na mesma rede", 6.0) {
                acts.push(Act::Public(on));
            }
            form::caption(ui, theme, "Desligado por padrão. Só você, o dono, escolhe. Quem já entrou continua no servidor se você desligar (use Pessoas para expulsar).", 0.0);
        }
    }

    fn roles_panel(&mut self, ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, s: &Snapshot, acts: &mut Vec<Act>) {
        if !s.rules.has_owner() {
            return form::caption(ui, theme, "O servidor ainda não tem dono: os cargos começam a valer quando alguém virar o dono (em Servidor).", 0.0);
        }
        if !s.can_roles {
            form::caption(ui, theme, "Só o dono e quem tem um cargo com \"Gerenciar cargos\" mudam os cargos. Você vê como estão.", 8.0);
        }
        let roles = s.rules.ordered_roles();
        let wanted = self.role.as_ref().map(|draft| draft.base.id.clone());
        let Some(role) = roles.iter().find(|r| Some(&r.id) == wanted.as_ref()).or(roles.first()).copied() else { return };
        if self.role.as_ref().is_none_or(|draft| draft.base != *role) {
            self.role = Some(RoleDraft::of(role));
        }
        let mut chosen = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.vertical(|ui| {
                ui.set_width(190.0);
                for other in &roles {
                    let (rect, _) = ui.allocate_exact_size(vec2(190.0, 34.0), Sense::hover());
                    let response = widgets::hit(ui, rect);
                    if other.id == role.id || response.hovered() {
                        ui.painter().rect_filled(rect, 9.0, solid(theme, if other.id == role.id { "AccentSoft" } else { "SurfaceHover" }));
                    }
                    let dot = if other.color == 0 { Color32::GRAY } else { rgb(other.color) };
                    ui.painter().circle_filled(pos2(rect.min.x + 15.0, rect.center().y), 5.0, dot);
                    widgets::text_trimmed(ui, pos2(rect.min.x + 28.0, rect.min.y + 8.0), &other.name, font(13.0, Weight::Regular), solid(theme, "Text"), 150.0);
                    if response.clicked() {
                        chosen = Some(RoleDraft::of(other));
                    }
                }
                if s.can_roles {
                    ui.add_space(10.0);
                    if action(ui, theme, gradients, Look::Plain, "Novo cargo", 36.0) {
                        acts.push(Act::NewRole);
                    }
                }
            });
            ui.add_space(16.0);
            ui.vertical(|ui| {
                if let Some(draft) = &mut self.role {
                    role_editor(ui, theme, gradients, s, draft, acts);
                }
            });
        });
        if chosen.is_some() {
            self.role = chosen;
        }
    }

    fn emojis_panel(&mut self, ui: &mut Ui, theme: &Theme, s: &Snapshot, acts: &mut Vec<Act>) {
        form::label(ui, theme, "Emojis do servidor");
        let text = if s.can_emojis {
            format!("Imagens que todo mundo do servidor usa no chat (escrevendo :nome:, ou pelo botão de emojis) e nas reações. Até {} emojis.", governance::MAX_EMOJIS_PER_SERVER)
        } else {
            "Imagens que todo mundo do servidor usa no chat (escrevendo :nome:, ou pelo botão de emojis) e nas reações. Quem tem o poder de Gerenciar emojis manda os novos.".into()
        };
        form::caption(ui, theme, &text, 4.0);
        if s.rules.emojis.is_empty() {
            ui.add_space(8.0);
            form::caption(ui, theme, "Este servidor ainda não tem emojis.", 0.0);
        }
        let mut emojis: Vec<&SpaceEmoji> = s.rules.emojis.values().collect();
        emojis.sort_by(|a, b| a.name.cmp(&b.name));
        for emoji in emojis {
            ui.add_space(8.0);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            let picture = Rect::from_min_size(rect.min, vec2(36.0, 36.0));
            ui.painter().rect_filled(picture, 8.0, solid(theme, "SurfaceSunken"));
            match self.pictures.get(&emoji.icon.id) {
                Some(texture) => {
                    ui.painter().image(texture.id(), picture.shrink(3.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    widgets::text(ui, picture.center(), Align2::CENTER_CENTER, "…", font(14.0, Weight::Regular), solid(theme, "TextSubtle"));
                }
            }
            widgets::text(ui, pos2(picture.max.x + 12.0, rect.center().y), Align2::LEFT_CENTER, &emoji.code(), font(14.0, Weight::SemiBold), solid(theme, "Text"));
            if s.can_emojis && widgets::button(ui, theme, Rect::from_min_max(pos2(rect.max.x - 86.0, rect.min.y), rect.max), "Apagar", 13.0).clicked() {
                acts.push(Act::RemoveEmoji(emoji.slot));
            }
        }
        if s.can_emojis {
            ui.add_space(20.0);
            form::label(ui, theme, "Mandar um emoji novo");
            form::text_field(ui, theme, &mut self.emoji_name, "nome (letras minúsculas, números e _)", 10.0);
            limit(&mut self.emoji_name, governance::MAX_EMOJI_NAME_LENGTH);
            let label = "Escolher a imagem e mandar…";
            let (rect, _) = ui.allocate_exact_size(vec2(widgets::button_width(ui, label, 13.0, 14.0), 38.0), Sense::hover());
            if widgets::button(ui, theme, rect, label, 13.0).clicked() {
                acts.push(Act::AddEmoji);
            }
        }
    }
}

fn role_editor(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, s: &Snapshot, draft: &mut RoleDraft, acts: &mut Vec<Act>) {
    let everyone = draft.base.is_everyone();
    let editable = s.can_roles && (s.is_owner || draft.base.position < s.rules.rank_of(s.me));
    let mine = s.rules.permissions_of(s.me);
    form::label(ui, theme, "Nome");
    ui.add_enabled_ui(editable && !everyone, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        form::text_field(ui, theme, &mut draft.name, "", 0.0);
    });
    limit(&mut draft.name, MAX_ROLE_NAME_LENGTH);
    if !everyone {
        swatches(ui, theme, &mut draft.color, editable);
        ui.add_space(12.0);
        form::label(ui, theme, "Altura (1 a 9999)");
        ui.add_enabled_ui(editable, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(90.0, 42.0), Sense::hover());
            widgets::text_box(ui, theme, rect, &mut draft.position, "", 14.0, vec2(14.0, 0.0));
        });
        limit(&mut draft.position, 4);
        ui.add_space(6.0);
        form::caption(ui, theme, "Quem está mais alto manda em quem está mais baixo.", 0.0);
    }
    ui.add_space(14.0);
    form::label(ui, theme, if everyone { "O que todo mundo do servidor pode" } else { "O que quem tem este cargo pode" });
    for (bit, name, description) in permission::CATALOG {
        // Ninguém dá o que não tem (o próprio registro seria recusado nos outros PCs).
        if check(ui, theme, gradients, draft.permissions & bit == bit, editable && mine & bit == bit, name, description) {
            draft.permissions ^= bit;
        }
    }
    if editable {
        ui.add_space(14.0);
        row(ui, |ui| {
            if action(ui, theme, gradients, Look::Primary, "Salvar o cargo", 40.0) {
                acts.push(Act::SaveRole);
            }
            if !everyone && action(ui, theme, gradients, Look::Danger, "Apagar o cargo", 40.0) {
                acts.push(Act::DeleteRole(draft.base.id.clone(), draft.base.name.clone()));
            }
        });
    }
}

// ───────────────────────── Pessoas ─────────────────────────

fn people_panel(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, s: &Snapshot, acts: &mut Vec<Act>) {
    if !s.rules.has_owner() {
        return form::caption(ui, theme, "O servidor ainda não tem dono: dar cargos e expulsar começam a valer quando alguém virar o dono (em Servidor).", 0.0);
    }
    if s.people.is_empty() {
        return form::caption(ui, theme, "Ninguém passou pelo servidor ainda. Quem entrar aparece aqui (mesmo depois de sair).", 0.0);
    }
    for person in &s.people {
        let frame = egui::Frame::new()
            .fill(solid(theme, "SurfaceRaised"))
            .stroke(Stroke::new(1.0, solid(theme, "Border")))
            .corner_radius(12.0)
            .inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 12 });
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            person_card(ui, theme, gradients, s, person, acts);
        });
        ui.add_space(8.0);
    }
    form::caption(ui, theme, "Num servidor pela rede do Radmin, quem foi banido ainda sabe a senha da rede: o app de todo mundo deixa de mostrar o que ele manda e as transmissões só para membros recusam ele, mas trocar a senha da rede é o único jeito de tirar a chave dele.", 0.0);
}

fn person_card(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, s: &Snapshot, person: &Member, acts: &mut Vec<Act>) {
    let (id, rules) = (person.id, &s.rules);
    let sanction = rules.active_sanction(id, NetTime::now().to_unix_ms());
    let mut status = vec![if person.online { "online".to_owned() } else { "offline".into() }];
    let has: Vec<&str> = rules.roles_of(id).into_iter().map(|role| role.name.as_str()).collect();
    if rules.is_owner(id) {
        status.push("dono".into());
    } else if !has.is_empty() {
        status.push(has.join(", "));
    }
    if let Some(sanction) = sanction {
        status.push(if sanction.is_permanent() {
            "banido".into()
        } else {
            let until = LocalTime::local(sanction.until);
            format!("expulso até {:02}/{:02} {:02}:{:02}", until.day, until.month, until.hour, until.minute)
        });
    }
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let face = Rect::from_min_size(head.min, vec2(36.0, 36.0));
    let photo = gradients.photo(&id.to_string());
    avatar::paint(ui.painter(), gradients, face, &Avatar { name: &person.name, palette: avatar::palette_index(&id.to_bytes_le()), photo, font_size: 14.0 });
    let left = face.max.x + 12.0;
    let ink = rules.color_of(id).map_or_else(|| solid(theme, "Text"), rgb);
    widgets::text_trimmed(ui, pos2(left, head.min.y), &person.name, font(14.0, Weight::SemiBold), ink, head.max.x - left);
    widgets::text_trimmed(ui, pos2(left, head.min.y + 20.0), &status.join(" · "), font(12.0, Weight::Regular), solid(theme, "TextSubtle"), head.max.x - left);
    if person.key_changed {
        ui.add_space(4.0);
        colored(ui, theme, "A chave desta pessoa mudou desde a primeira vez (outro PC, reinstalou, ou alguém se passando por ela). Os cargos continuam com a chave antiga. Confira com a pessoa antes de aceitar a nova.", "Amber", 6.0);
        if person.online && person.can_roles && action(ui, theme, gradients, Look::Plain, "Aceitar a chave nova", 30.0) {
            acts.push(Act::AcceptKey(id));
        }
    }
    if rules.is_owner(id) {
        return;
    }

    let assignable: Vec<&SpaceRole> = rules.ordered_roles().into_iter().filter(|role| !role.is_everyone()).collect();
    if person.can_roles && assignable.is_empty() {
        ui.add_space(6.0);
        form::caption(ui, theme, "Crie um cargo em Cargos para dar a alguém.", 0.0);
    } else if person.can_roles {
        ui.add_space(6.0);
        let (rank, mine) = (rules.rank_of(s.me), rules.permissions_of(s.me));
        let current = rules.role_ids_of(id);
        ui.push_id(id, |ui| {
            row(ui, |ui| {
                for role in &assignable {
                    let allowed = s.is_owner || (role.position < rank && role.effective() & !mine == 0);
                    let on = current.contains(&role.id);
                    if check(ui, theme, gradients, on, allowed, &role.name, "") {
                        let mut next: Vec<String> = current.iter().filter(|has| **has != role.id).cloned().collect();
                        if !on {
                            next.push(role.id.clone());
                        }
                        acts.push(Act::MemberRoles(id, next));
                    }
                }
            });
        });
    }

    let permanent = sanction.is_some_and(|sanction| sanction.is_permanent());
    if !(person.can_kick || person.can_ban || (s.is_owner && person.online)) {
        return;
    }
    ui.add_space(8.0);
    row(ui, |ui| {
        if person.can_kick || person.can_ban {
            if sanction.is_some() {
                if action(ui, theme, gradients, Look::Plain, "Deixar voltar", 30.0) {
                    acts.push(Act::Restore(id));
                }
            } else {
                for (hours, label) in [(1, "Expulsar por 1 hora"), (24, "Expulsar por 24 horas")] {
                    if action(ui, theme, gradients, Look::Plain, label, 30.0) {
                        acts.push(Act::Exclude(id, person.name.clone(), Some(Duration::from_secs(hours * 3600))));
                    }
                }
            }
        }
        if !permanent && person.can_ban && action(ui, theme, gradients, Look::Danger, "Banir", 30.0) {
            acts.push(Act::Exclude(id, person.name.clone(), None));
        }
        if s.is_owner && person.online && action(ui, theme, gradients, Look::Danger, "Passar o servidor", 30.0) {
            acts.push(Act::Transfer(id, person.name.clone()));
        }
    });
}

// ───────────────────────── O que cada botão faz ─────────────────────────

fn tell(mail: &Mail, result: Result<(), String>) {
    if let Ok(mut mail) = mail.lock() {
        match result {
            Ok(()) => mail.clear = true,
            Err(problem) => mail.problem = Some(problem),
        }
    }
}

impl Roles {
    /// Faz algo no servidor e conta na janela o que deu errado.
    fn with(&self, app: &mut App, work: impl FnOnce(&mut crate::room::server::Server) -> Result<(), String>) -> bool {
        let Some(server) = app.rooms.server_mut(Some(self.id)) else { return false };
        let result = work(server);
        let fine = result.is_ok();
        tell(&self.mail, result);
        fine
    }

    /// O mesmo, depois de perguntar.
    fn confirm(&self, app: &mut App, dialog: Dialog, work: impl FnOnce(&mut crate::room::server::Server) -> Result<(), String> + Send + 'static) {
        let (id, mail) = (self.id, self.mail.clone());
        app.confirm(dialog, move |app, _| {
            if let Some(server) = app.rooms.server_mut(Some(id)) {
                tell(&mail, work(server));
            }
        });
    }

    fn act(&mut self, app: &mut App, s: &Snapshot, act: Act) {
        match act {
            Act::Claim => {
                let text = "Você passa a poder tudo neste servidor: criar cargos, expulsar e banir. Quem já está nele vê você como dono em alguns segundos.";
                self.confirm(app, Dialog::confirm("Virar o dono?", text, "Virar o dono", false), |server| server.claim());
            }
            Act::AcceptOwner => {
                let text = "Os cargos passam a seguir o outro dono. Faça isso só se ele confirmou o código da chave.";
                self.confirm(app, Dialog::confirm("Aceitar o outro dono?", text, "Aceitar", true), |server| {
                    if server.accept_other_owner() { Ok(()) } else { Err("Não deu para trocar: o outro dono não vale mais.".into()) }
                });
            }
            Act::KeepOwner => {
                self.with(app, |server| {
                    server.keep_owner();
                    Ok(())
                });
            }
            Act::ChoosePhoto => {
                let mail = self.mail.clone();
                app.pick(picture_dialog("Escolha a foto do servidor"), move |app, _, paths| {
                    let Some(path) = paths.into_iter().next() else { return };
                    app.jobs.run(
                        "foto do servidor",
                        move || pictures::load_file(&path).and_then(|image| pictures::make_avatar(&image)),
                        move |_, _, photo| {
                            if let Ok(mut mail) = mail.lock() {
                                match photo {
                                    Ok(photo) => mail.icon = Some(photo),
                                    Err(problem) => mail.problem = Some(problem),
                                }
                            }
                        },
                    );
                });
            }
            Act::SaveProfile => {
                let Some(draft) = &self.profile else { return };
                let (name, icon, color, blobs) = (draft.name.clone(), draft.icon.clone(), draft.color, app.rooms.blobs());
                if self.with(app, |server| server.set_profile(blobs.as_deref(), &name, icon, color)) {
                    self.profile = None;
                }
            }
            Act::Public(false) => {
                self.with(app, |server| server.set_public(false));
            }
            Act::Public(true) => {
                let text = "Quem estiver na mesma rede que você (Radmin, Tailscale ou rede local) vai ver o nome do servidor em \"Descobrir servidores\" e poderá pedir para entrar. O ScreenFlow responde sozinho com o convite, enquanto estiver aberto; a chave do servidor nunca vai no anúncio. Quem entrar passa a ler e escrever no servidor, e você pode expulsar ou banir depois.";
                self.confirm(app, Dialog::confirm("Deixar o servidor público?", text, "Deixar público", false), |server| server.set_public(true));
            }
            Act::NewRole => {
                // Logo abaixo do seu cargo (ou no topo, para o dono), sem nenhuma permissão: a pessoa escolhe depois.
                let rank = s.rules.rank_of(s.me);
                let top = s.rules.roles.values().filter(|r| !r.is_everyone() && r.position < rank).map(|r| r.position).max().unwrap_or(0);
                let position = (top + 1).min(if rank == i32::MAX { MAX_ROLE_POSITION } else { rank - 1 });
                if position < 1 {
                    return tell(&self.mail, Err("Seu cargo não deixa criar outro abaixo dele.".into()));
                }
                let role = RoleDefinition { name: "Novo cargo".into(), color: 0, permissions: 0, position, deleted: false };
                self.with(app, |server| server.save_role(None, &role));
            }
            Act::SaveRole => {
                let Some(draft) = &self.role else { return };
                let everyone = draft.base.is_everyone();
                let position = if everyone { 0 } else { draft.position.trim().parse().unwrap_or(-1) };
                if !everyone && !(1..=MAX_ROLE_POSITION).contains(&position) {
                    return tell(&self.mail, Err("A altura vai de 1 a 9999.".into()));
                }
                let name = if everyone { EVERYONE_ROLE_NAME.to_owned() } else { draft.name.clone() };
                let role = RoleDefinition { name, color: draft.color, permissions: draft.permissions, position, deleted: false };
                let id = if everyone { EVERYONE_ROLE_ID.to_owned() } else { draft.base.id.clone() };
                self.with(app, |server| server.save_role(Some(&id), &role));
            }
            Act::DeleteRole(id, name) => {
                let text = "Quem tem este cargo perde os poderes dele em todos os PCs do servidor.";
                self.confirm(app, Dialog::confirm(format!("Apagar {name}?"), text, "Apagar", true), move |server| server.delete_role(&id));
            }
            Act::MemberRoles(id, roles) => {
                self.with(app, |server| server.set_member_roles(id, &roles));
            }
            Act::AcceptKey(id) => {
                self.with(app, |server| server.accept_member_key(id));
            }
            Act::Restore(id) => {
                self.with(app, |server| server.sanction(id, Some(Duration::ZERO), ""));
            }
            Act::Exclude(id, name, duration) => {
                let what = if duration.is_none() { "Banir" } else { "Expulsar" };
                let text = match duration {
                    None => "A pessoa sai na hora e não volta até alguém deixar. Todos os PCs do servidor passam a ignorar o que ela manda.",
                    Some(time) if time.as_secs() >= 24 * 3600 => "A pessoa sai na hora e só volta depois de 24 horas.",
                    Some(_) => "A pessoa sai na hora e só volta depois de 1 hora.",
                };
                self.confirm(app, Dialog::confirm(format!("{what} {name}?"), text, what, true), move |server| server.sanction(id, duration, ""));
            }
            Act::Transfer(id, name) => {
                let text = "Essa pessoa vira a dona e pode tudo, inclusive tirar os seus poderes. Não dá para desfazer sem ela passar de volta.";
                self.confirm(app, Dialog::confirm(format!("Passar o servidor para {name}?"), text, "Passar", true), move |server| server.transfer(id));
            }
            Act::RemoveEmoji(slot) => {
                self.with(app, |server| server.remove_emoji(slot));
            }
            Act::AddEmoji => {
                let name = governance::clean_emoji_name(Some(&self.emoji_name));
                let (min, max) = (governance::MIN_EMOJI_NAME_LENGTH, governance::MAX_EMOJI_NAME_LENGTH);
                if name.chars().count() < min {
                    return tell(&self.mail, Err(format!("Dê um nome ao emoji ({min} a {max} letras minúsculas, números ou _).")));
                }
                self.emoji_name.clear();
                let (id, mail) = (self.id, self.mail.clone());
                app.pick(picture_dialog("Escolha a imagem do emoji"), move |app, _, paths| {
                    let Some(path) = paths.into_iter().next() else { return };
                    app.jobs.run(
                        "emoji do servidor",
                        move || pictures::load_file(&path).and_then(|image| pictures::make_emoji(&image)),
                        move |app, _, png| {
                            let blobs = app.rooms.blobs();
                            let Some(server) = app.rooms.server_mut(Some(id)) else { return };
                            tell(&mail, png.and_then(|png| server.add_emoji(blobs.as_deref(), &name, png)));
                        },
                    );
                });
            }
        }
    }
}

fn picture_dialog(title: &str) -> FileDialog {
    let filters = vec![Filter { name: "Imagens".into(), patterns: pictures::PATTERNS.into() }];
    FileDialog::Open { title: title.into(), filters, many: false }
}
