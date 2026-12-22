//! Abrir enquetes e votar: "Criar enquete", a enquete sobre alguém e "Fixar para todos" (`Dialogs.cs` e
//! `ChatPage.Social.cs`).

use super::servers::limit;
use super::{App, Command};
use super::windows::Window;
use crate::room::polls as service;
use crate::ui::dialog::{self, Head};
use crate::ui::fonts::{Weight, font};
use crate::ui::form::{self, Tile};
use crate::ui::toast::ToastKind;
use crate::ui::widgets::solid;
use egui::{Context, Ui};
use screenflow_room::admin::AdminAction;
use screenflow_room::culture;
use screenflow_room::governance::clean_server_name;
use screenflow_room::polls;
use screenflow_room::spaces::MAX_SPACE_NAME_LENGTH;
use uuid::Uuid;

const RULES: &str = "Quem pode votar vê a pergunta por 1 minuto. O voto do dono vale 2 pontos e o dos outros 1. Passa com mais da metade dos pontos de quem pode votar; num empate vale o lado do dono.";

/// Do que é a enquete.
enum About {
    /// O que quiserem do servidor.
    Any,
    Person(Uuid, String),
    /// Fixar para todos a mensagem deste autor com este número.
    Message(Uuid, u64),
}

struct NewPoll {
    server: Uuid,
    about: About,
    actions: Vec<AdminAction>,
    labels: Vec<String>,
    refusals: Vec<Option<&'static str>>,
    people: Vec<(Uuid, String)>,
    channels: Vec<String>,
    roles: Vec<(String, String)>,
    name: String,
    action: usize,
    person: usize,
    channel: usize,
    role: usize,
    seconds: usize,
}

fn label(action: AdminAction) -> String {
    match action {
        AdminAction::RenameServer => "Mudar o nome do servidor".into(),
        AdminAction::LockChannel => "Travar um canal (só o dono e quem gerencia escrevem)".into(),
        AdminAction::ClearChat => "Limpar um canal (apaga tudo o que já foi dito nele)".into(),
        AdminAction::GiveRole => "Dar um cargo a uma pessoa".into(),
        _ => format!("{}…", polls::title(action)),
    }
}

impl App {
    /// "Criar enquete…" do botão +. Sem poder, diz o motivo.
    pub(super) fn start_new_poll(&mut self) {
        let server = self.rooms.active();
        let Some(id) = server.id().filter(|_| !self.in_direct() && server.rules().is_some()) else {
            return self.toasts.push(ToastKind::Info, "Enquetes só existem dentro de um servidor. Abra um servidor para criar uma.");
        };
        if let Some(refusal) = service::refusal(server, self.rooms.self_id()) {
            let claim = server.rules().is_some_and(|rules| !rules.has_owner()) && server.space().is_some_and(|space| space.info.secret.is_some());
            if claim {
                self.toasts.push_with(ToastKind::Info, refusal, "Cargos", Command::Roles(id));
            } else {
                self.toasts.push(ToastKind::Info, refusal);
            }
            return;
        }
        self.open_poll(About::Any);
    }

    pub(super) fn start_person_poll(&mut self, id: Uuid, name: String) {
        self.open_poll(About::Person(id, name));
    }

    pub(super) fn start_pin_poll(&mut self, author: Uuid, message: u64) {
        self.open_poll(About::Message(author, message));
    }

    /// Dá para abrir enquetes no servidor aberto.
    pub(super) fn can_start_poll(&self) -> bool {
        service::refusal(self.rooms.active(), self.rooms.self_id()).is_none()
    }

    pub(super) fn vote(&mut self, id: Uuid, kick: bool, yes: bool) {
        if let Some(problem) = service::vote(self.rooms.active(), id, kick, yes) {
            self.toasts.push(ToastKind::Warning, problem);
        }
    }

    fn open_poll(&mut self, about: About) {
        let (server, me) = (self.rooms.active(), self.rooms.self_id());
        let Some(id) = server.id() else { return };
        let actions: Vec<AdminAction> = match about {
            About::Any => polls::ALL.into_iter().chain(polls::SERVER_WIDE).collect(),
            About::Person(..) => polls::ALL.to_vec(),
            About::Message(..) => polls::PER_MESSAGE.to_vec(),
        };
        let refusals: Vec<Option<&'static str>> = actions
            .iter()
            .map(|action| match about {
                About::Person(target, _) => service::choice_refusal(server, me, *action, target),
                _ => None,
            })
            .collect();
        let labels = actions
            .iter()
            .zip(&refusals)
            .map(|(action, refusal)| match &about {
                About::Person(_, name) => format!("{} {name}{}", polls::title(*action), if refusal.is_some() { " (indisponível)" } else { "" }),
                _ => label(*action),
            })
            .collect();
        let mut people: Vec<(Uuid, String)> = server.people().iter().filter(|person| person.id != me).map(|person| (person.id, person.name.clone())).collect();
        people.sort_by(|a, b| culture::compare_ignore_case(&a.1, &b.1));
        let window = NewPoll {
            server: id,
            action: refusals.iter().position(Option::is_none).unwrap_or(0),
            seconds: if matches!(about, About::Message(..)) { 2 } else { 1 },
            about,
            actions,
            labels,
            refusals,
            people,
            channels: server.text_channels().map(|row| row.channel.name.clone()).collect(),
            roles: service::giveable_roles(server).into_iter().map(|role| (role.id.clone(), role.name.clone())).collect(),
            name: server.title().to_owned(),
            person: 0,
            channel: 0,
            role: 0,
        };
        self.open_window(window);
    }
}

impl NewPoll {
    fn action(&self) -> AdminAction {
        self.actions[self.action]
    }

    fn target(&self) -> Uuid {
        match &self.about {
            About::Person(id, _) | About::Message(id, _) => *id,
            About::Any if polls::has_person_target(self.action()) => self.people.get(self.person).map_or_else(Uuid::nil, |(id, _)| *id),
            About::Any => Uuid::nil(),
        }
    }

    fn text(&self) -> String {
        match self.action() {
            AdminAction::RenameServer => clean_server_name(Some(&self.name)),
            AdminAction::GiveRole => self.roles.get(self.role).map(|(id, _)| id.clone()).unwrap_or_default(),
            AdminAction::LockChannel | AdminAction::ClearChat => self.channels.get(self.channel).cloned().unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Por que não dá para abrir com o que está escolhido.
    fn problem(&self, app: &App) -> Option<String> {
        let action = self.action();
        match &self.about {
            About::Message(..) => None,
            About::Person(..) => self.refusals[self.action].map(str::to_owned),
            About::Any if polls::has_person_target(action) && self.people.is_empty() => Some("Não tem mais ninguém online no servidor para ser o alvo.".into()),
            About::Any => service::refusal_for(app.rooms.server(Some(self.server))?, app.rooms.self_id(), action, self.target(), &self.text()),
        }
    }
}

impl Window for NewPoll {
    fn show(&mut self, app: &mut App, ui: &mut Ui, _: &Context) -> bool {
        let Some(server) = app.rooms.server(Some(self.server)) else { return false };
        let (title, message) = match &self.about {
            About::Any => (format!("Criar enquete em {}", server.title()), "Escolha o que o servidor vai decidir votando."),
            About::Person(_, name) => (format!("Enquete sobre {name}"), "Escolha o que o servidor vai decidir votando."),
            About::Message(..) => ("Fixar para todos".into(), "O servidor vota se esta mensagem fica fixada para todo mundo."),
        };
        let problem = self.problem(app);
        let head = Head { tile: Tile::Amber, glyph: "\u{E9D2}", title: &title, message, confirm: "Abrir a enquete", cancel: "Cancelar", width: 500.0 };
        let answer = app.shell.overlay(ui, |ui, theme, gradients| {
            dialog::window(ui, theme, gradients, &head, problem.is_none(), |ui, _| {
                let pick = |ui: &mut Ui, id: &str, chosen: &mut usize, options: &[String]| {
                    if let Some(new) = form::combo(ui, theme, id, *chosen, options) {
                        *chosen = new;
                    }
                    ui.add_space(10.0);
                };
                if !matches!(self.about, About::Message(..)) {
                    pick(ui, "enquete-acao", &mut self.action, &self.labels);
                }
                let action = self.actions[self.action];
                if matches!(self.about, About::Any) && polls::has_person_target(action) && !self.people.is_empty() {
                    let names: Vec<String> = self.people.iter().map(|(_, name)| name.clone()).collect();
                    pick(ui, "enquete-pessoa", &mut self.person, &names);
                }
                if action == AdminAction::GiveRole && !self.roles.is_empty() {
                    let names: Vec<String> = self.roles.iter().map(|(_, name)| name.clone()).collect();
                    pick(ui, "enquete-cargo", &mut self.role, &names);
                }
                if matches!(action, AdminAction::LockChannel | AdminAction::ClearChat) && !self.channels.is_empty() {
                    let names: Vec<String> = self.channels.iter().map(|name| format!("# {name}")).collect();
                    pick(ui, "enquete-canal", &mut self.channel, &names);
                }
                if action == AdminAction::RenameServer {
                    form::text_field(ui, theme, &mut self.name, "O nome novo do servidor", 10.0);
                    limit(&mut self.name, MAX_SPACE_NAME_LENGTH);
                }
                if polls::needs_duration(action) {
                    let times: Vec<String> = polls::DURATION_CHOICES_SECONDS.iter().map(|seconds| format!("Por {}", service::duration(*seconds))).collect();
                    pick(ui, "enquete-prazo", &mut self.seconds, &times);
                }
                if let Some(problem) = &problem {
                    form::paragraph(ui, problem, font(12.0, Weight::Regular), solid(theme, "Amber"), 17.0);
                    ui.add_space(10.0);
                }
                form::caption(ui, theme, RULES, 0.0);
            })
        });
        match answer {
            None => true,
            Some(false) => false,
            Some(true) => {
                let seconds = if polls::needs_duration(self.action()) { polls::DURATION_CHOICES_SECONDS[self.seconds] } else { 0 };
                let message = if let About::Message(_, number) = self.about { number } else { 0 };
                let result = app.rooms.server(Some(self.server)).and_then(|server| service::start(server, (self.action(), self.target()), seconds, &self.text(), message));
                match result {
                    Some(problem) => app.toasts.push(ToastKind::Warning, problem),
                    None => app.toasts.push(ToastKind::Success, "Enquete aberta. Quem pode votar já está vendo (1 minuto)."),
                }
                false
            }
        }
    }
}
