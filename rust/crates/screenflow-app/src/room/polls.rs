//! As enquetes de um servidor nas telas: o placar de cada uma, quem pode abrir e o que dá para pedir (a parte de
//! enquetes de `RoomServer.ChatControl.cs` e `RoomRows.cs`).

use super::server::Server;
use super::space::lock;
use crate::model::PollCard;
use screenflow_room::admin::AdminAction;
use screenflow_room::channels;
use screenflow_room::governance::{SpaceRole, permission};
use screenflow_room::polls::{self, AdminPoll, AdminPollOutcome, kick};
use uuid::Uuid;

/// Quanto tempo uma enquete que acabou continua na tela, e quantas cabem.
const LINGER_MS: i64 = 2 * 60_000;
const MAX_SHOWN: usize = 6;

pub const NO_ROLES: &str = "Este servidor não tem cargos que uma enquete possa dar (só cargos sem poderes de administração).";
const NOT_OPEN: &str = "O servidor ainda não abriu.";

/// "1 min", "5 min", "1 hora", "24 horas".
pub fn duration(seconds: i32) -> String {
    match seconds {
        7200.. => format!("{} horas", (f64::from(seconds) / 3600.0).round()),
        3600.. => "1 hora".into(),
        _ => format!("{} min", (f64::from(seconds) / 60.0).round()),
    }
}

/// O nome de alguém que já passou pelo servidor.
fn name_of(server: &Server, id: Uuid) -> Option<String> {
    let known = || lock(&server.space()?.members).find(id).map(|member| member.name.clone());
    server.person(id).map(|person| person.name.clone()).or_else(known).filter(|name| !name.is_empty())
}

fn someone(server: &Server, id: Uuid) -> String {
    name_of(server, id).unwrap_or_else(|| "alguém".into())
}

/// As enquetes na tela: as de administração e, depois, as de expulsão.
pub fn cards(server: &Server, me: Uuid, now: i64) -> Vec<PollCard> {
    let (Some(room), Some(_)) = (server.room(), server.rules()) else { return Vec::new() };
    let mut admin: Vec<PollCard> =
        room.admin_polls().iter().filter(|poll| poll.outcome_at(now) == AdminPollOutcome::Open || now - poll.deadline() <= LINGER_MS).map(|poll| admin_card(server, poll, me, now)).collect();
    let mut kicks: Vec<PollCard> =
        room.all_kick_polls().iter().filter(|poll| poll.is_open(now) || now - poll.opened <= kick::WINDOW_MS + LINGER_MS).map(|poll| kick_card(server, poll, me, now)).collect();
    admin.drain(..admin.len().saturating_sub(MAX_SHOWN));
    kicks.drain(..kicks.len().saturating_sub(MAX_SHOWN));
    admin.append(&mut kicks);
    admin
}

fn kick_card(server: &Server, poll: &kick::KickPoll, me: Uuid, now: i64) -> PollCard {
    let name = name_of(server, poll.target).unwrap_or_else(|| "esta pessoa".into());
    let open = poll.is_open(now);
    PollCard {
        id: poll.id,
        kick: true,
        title: format!("Expulsar {name} do servidor?"),
        subtitle: String::new(),
        summary: format!("{} de {} votos para expulsar · {} contra", poll.yes(), poll.required(), poll.no()),
        status: if poll.resolved {
            format!("{name} foi expulso por 1 hora.")
        } else if open {
            String::new()
        } else {
            "A enquete acabou sem votos suficientes.".into()
        },
        can_vote: open && !poll.has_voted(me) && server.rules().is_some_and(|rules| kick::can_vote(rules, me, poll.target)),
    }
}

pub fn admin_card(server: &Server, poll: &AdminPoll, me: Uuid, now: i64) -> PollCard {
    let (outcome, total) = (poll.outcome_at(now), poll.total_points());
    let open = outcome == AdminPollOutcome::Open;
    let left = if open { format!(" · {} s", (poll.deadline() - now + 999).max(0) / 1000) } else { String::new() };
    PollCard {
        id: poll.id,
        kick: false,
        title: question(server, poll),
        subtitle: format!("Aberta por {}", if poll.initiator == me { "você".into() } else { someone(server, poll.initiator) }),
        summary: format!("Sim: {} de {total} pontos (precisa de {}; o dono vale 2){left}", poll.yes_points(), total / 2 + 1),
        status: match outcome {
            _ if poll.resolved => "Aprovada: já vale para todo mundo.",
            AdminPollOutcome::Passed => "Aprovada pela maioria dos pontos. Quem abriu está assinando.",
            AdminPollOutcome::Rejected => "Não tem como passar.",
            AdminPollOutcome::Expired => "Acabou sem pontos suficientes. Nada mudou.",
            AdminPollOutcome::Open => "",
        }
        .into(),
        can_vote: open && !poll.has_voted(me) && server.rules().is_some_and(|rules| polls::can_vote(rules, me, &poll.spec)),
    }
}

/// "Silenciar a voz de Ana por 5 min?"
fn question(server: &Server, poll: &AdminPoll) -> String {
    let (spec, text) = (&poll.spec, poll.text.as_str());
    let subject = match spec.action {
        AdminAction::ClearChat | AdminAction::LockChannel => {
            format!("#{}", server.text_channels().find(|row| channels::same_name(Some(&row.channel.name), Some(text))).map_or(text, |row| &row.channel.name))
        }
        AdminAction::RenameServer => format!("\"{text}\""),
        AdminAction::GiveRole => {
            let role = server.rules().and_then(|rules| rules.roles.get(text)).map_or("um cargo", |role| &role.name);
            format!("{role} a {}", someone(server, spec.target))
        }
        AdminAction::PinMessage => {
            let snippet = server.find_message(spec.target, polls::message_id_of(spec.arg)).map(|message| message.reply_quote().snippet).unwrap_or_default();
            let short: String = snippet.chars().take(40).collect();
            let more = if short.len() < snippet.len() { "…" } else { "" };
            let name = someone(server, spec.target);
            if short.is_empty() { name } else { format!("{name}: \"{short}{more}\"") }
        }
        _ => someone(server, spec.target),
    };
    let what = format!("{} {subject}", polls::title(spec.action));
    if polls::needs_duration(spec.action) { format!("{what} por {}?", duration(spec.duration_seconds)) } else { format!("{what}?") }
}

/// Por que você não pode abrir enquetes agora.
pub fn refusal(server: &Server, me: Uuid) -> Option<&'static str> {
    let Some(rules) = server.rules() else { return Some("Enquetes só existem dentro de um servidor.") };
    if server.room().is_none() {
        Some(NOT_OPEN)
    } else if !rules.has_owner() {
        Some("Este servidor ainda não tem dono. Quando alguém reivindicar o servidor, as enquetes ficam liberadas.")
    } else if !rules.can(me, permission::START_KICK_POLL) {
        Some("Seu cargo não pode abrir enquetes neste servidor.")
    } else {
        None
    }
}

/// Os cargos que uma enquete pode dar: os que existem e não mandam em nada.
pub fn giveable_roles(server: &Server) -> Vec<&SpaceRole> {
    server.rules().map(|rules| rules.ordered_roles().into_iter().filter(|role| !role.is_everyone() && role.effective() & permission::GOVERNING == 0).collect()).unwrap_or_default()
}

/// Por que uma ação contra alguém não dá agora (sem olhar o cargo escolhido).
pub fn choice_refusal(server: &Server, me: Uuid, action: AdminAction, target: Uuid) -> Option<&'static str> {
    if action == AdminAction::GiveRole && giveable_roles(server).is_empty() {
        return Some(NO_ROLES);
    }
    let text = (action == AdminAction::GiveRole).then_some("abcdefabcdef");
    polls::can_start(server.rules()?, me, &polls::make(action, target, 300, text, 1))
}

/// Por que a enquete pedida não pode abrir, com a pessoa, o texto e o prazo já escolhidos.
pub fn refusal_for(server: &Server, me: Uuid, action: AdminAction, target: Uuid, text: &str) -> Option<String> {
    if let Some(general) = refusal(server, me) {
        return Some(general.into());
    }
    if action == AdminAction::GiveRole && giveable_roles(server).is_empty() {
        return Some(NO_ROLES.into());
    }
    let rules = server.rules()?;
    let spec = polls::make(action, if polls::has_person_target(action) { target } else { Uuid::nil() }, 300, Some(text), 0);
    polls::can_start(rules, me, &spec).map(str::to_owned).or_else(|| polls::check_text(rules, &spec, Some(text)))
}

/// Abre a enquete. Devolve por que não deu.
pub fn start(server: &Server, (action, target): (AdminAction, Uuid), seconds: i32, text: &str, message: u64) -> Option<String> {
    let Some(room) = server.room() else { return Some(NOT_OPEN.into()) };
    room.start_admin_poll(polls::make(action, target, seconds, Some(text), message), text)
}

pub fn vote(server: &Server, id: Uuid, kick: bool, yes: bool) -> Option<String> {
    let Some(room) = server.room() else { return Some(NOT_OPEN.into()) };
    if kick { room.vote_poll(id, yes) } else { room.vote_admin_poll(id, yes) }
}
