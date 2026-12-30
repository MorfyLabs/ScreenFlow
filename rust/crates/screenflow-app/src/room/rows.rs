//! O que cada linha da sala mostra (`RoomRows.cs`): textos, ordem e agrupamento. São funções puras: a hora e o fuso
//! entram de fora ([`Clock`]) e nada aqui sabe da rede nem da tela.

use crate::model::{Activity, Connection, EmbedCard, MemberGroup, MemberRow, Message, NameColor, StickerCard, TextPart, VoiceCard, VoiceMember};
use crate::ui::avatar::{Status, palette_index};
use screenflow_protocol::control::StreamMode;
use screenflow_room::archive::LocalTime;
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::packet::{PresenceFlags, RoomChatMessage};
use screenflow_room::room_state::RoomPeer;
use screenflow_room::rules::SpaceGovernanceState;
use screenflow_room::spaces::SpaceKnownMember;
use screenflow_room::status::UserStatus;
use screenflow_room::{call, culture, text};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::net::IpAddr;
use uuid::Uuid;

/// Mensagens mostradas por canal de texto (as mais antigas saem da tela).
pub const CHANNEL_CAPACITY: usize = 300;
/// Mensagens seguidas da mesma pessoa até este intervalo ficam juntas.
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;
/// A caixa da imagem na conversa (a imagem diminui para caber, sem mudar o formato).
const PICTURE_MAX: (f64, f64) = (340.0, 280.0);
const PICTURE_MIN: f64 = 48.0;

// ───────────────────────── Horas ─────────────────────────

/// A hora de agora e o fuso em que as horas aparecem.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub now_ms: i64,
    /// O fuso em minutos a partir do UTC; `None` usa o deste PC (com o horário de verão de cada data).
    offset: Option<i32>,
}

impl Clock {
    /// A hora deste PC, no fuso dele.
    pub fn local() -> Self {
        Self { now_ms: screenflow_room::net_time::NetTime::now().to_unix_ms(), offset: None }
    }

    pub fn fixed(now_ms: i64, offset_minutes: i32) -> Self {
        Self { now_ms, offset: Some(offset_minutes) }
    }

    pub fn at(&self, ms: i64) -> LocalTime {
        match self.offset {
            Some(offset) => LocalTime::with_offset(ms, offset),
            None => LocalTime::local(ms),
        }
    }

    /// Os dois instantes caem no mesmo dia.
    pub fn same_day(&self, a: i64, b: i64) -> bool {
        let (a, b) = (self.at(a), self.at(b));
        (a.year, a.month, a.day) == (b.year, b.month, b.day)
    }
}

const MONTHS: [&str; 12] =
    ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"];

const MONTHS_EN: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "20:05" hoje; "24/11 20:05" em outro dia.
pub fn time_text(clock: &Clock, ms: i64) -> String {
    let t = clock.at(ms);
    if clock.same_day(ms, clock.now_ms) {
        format!("{:02}:{:02}", t.hour, t.minute)
    } else {
        format!("{:02}/{:02} {:02}:{:02}", t.day, t.month, t.hour, t.minute)
    }
}

/// A linha do dia: "3 de dezembro de 2026".
pub fn day_text(clock: &Clock, ms: i64) -> String {
    let t = clock.at(ms);
    let month = (t.month as usize + 11) % 12;
    if crate::i18n::english() {
        return format!("{} {}, {:04}", MONTHS_EN[month], t.day, t.year);
    }
    format!("{} de {} de {:04}", t.day, MONTHS[month], t.year)
}

/// O tempo desde que você entrou num canal de voz ("0:12:05").
pub fn elapsed_text(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

// ───────────────────────── Pessoas ─────────────────────────

/// O status escolhido, como a bolinha da foto o mostra.
pub fn dot(status: UserStatus) -> Status {
    match status {
        UserStatus::Available => Status::Online,
        UserStatus::Idle => Status::Idle,
        UserStatus::DoNotDisturb => Status::DoNotDisturb,
        UserStatus::Invisible => Status::Invisible,
    }
}

/// A cor de alguém (a mesma em todos os PCs).
pub fn palette(id: Uuid) -> usize {
    palette_index(id.as_bytes())
}

/// Uma pessoa da sala (`RoomPersonRow`).
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    pub presence: UserStatus,
    pub status_text: String,
    /// O jogo ou programa que a pessoa está usando, se ela deixou.
    pub activity: Option<String>,
    pub custom_status: Option<String>,
    pub live: bool,
    /// A transmissão é só de som (festa de música).
    pub party: bool,
    /// O que está transmitindo, sem o "Ao vivo · " ("agora" se não está ao vivo).
    pub live_description: String,
    pub viewers: i32,
    pub in_voice: bool,
    /// O canal de voz em que está, com o nome que aparece.
    pub voice_channel: Option<String>,
    /// Por onde assistir a transmissão.
    pub watch: Option<(IpAddr, i32)>,
    /// A transmissão está no servidor ScreenFlow.
    pub via_server: bool,
    /// Dá para mandar mensagem direta (a pessoa está num ScreenFlow com chat privado).
    pub can_message: bool,
    /// O arquivo da foto do perfil.
    pub avatar: Option<String>,
    /// Desde quando está na sala (a primeira vez que este PC a viu nesta sessão).
    pub since: i64,
}

impl Person {
    /// `voice_name` traduz o canal de voz do pacote para o nome que aparece (num servidor por rede, o pacote leva o id).
    pub fn new(peer: &RoomPeer, voice_name: impl Fn(&str) -> String) -> Self {
        let p = &peer.presence;
        let voice_channel = p.current_voice_channel().map(|c| if call::is_call_channel(Some(c)) { "chamada privada".to_owned() } else { voice_name(c) });
        let party = p.live_mode == StreamMode::AudioOnly;
        let mut status = if p.live() {
            let what = if party { "Ao vivo · festa de música".to_owned() } else { format!("Ao vivo · {}", p.live_summary()) };
            let how = if p.live_via_server() {
                " · pelo servidor"
            } else if p.flags.has(PresenceFlags::PIN_REQUIRED) {
                " · com PIN"
            } else {
                ""
            };
            what + how
        } else if p.watching() {
            "Assistindo uma transmissão".to_owned()
        } else {
            "Online".to_owned()
        };
        if let Some(channel) = &voice_channel {
            let sound = if p.deafened() {
                ", sem som"
            } else if p.muted() {
                ", mudo"
            } else {
                ""
            };
            status += &format!(" · na voz: {channel}{sound}");
        }
        if !p.supports_channels() {
            status += " · versão antiga, só vê o #geral";
        }
        Self {
            id: peer.id,
            name: p.name.clone(),
            presence: p.status,
            status_text: decorate(&status, p.status, p.custom_status.as_deref().or(p.activity.as_deref())),
            activity: p.activity.clone(),
            custom_status: p.custom_status.clone(),
            live: p.live(),
            party,
            live_description: status.strip_prefix("Ao vivo · ").unwrap_or("agora").to_owned(),
            viewers: if p.live() { p.viewers } else { 0 },
            in_voice: p.in_any_voice(),
            voice_channel,
            watch: p.live().then(|| (peer.watch_address(), p.control_port)),
            via_server: p.live_via_server(),
            can_message: p.identity_key.is_some(),
            avatar: p.avatar.as_ref().map(|a| a.id.clone()),
            since: peer.first_seen,
        }
    }

    /// "Assistir" ou "Ouvir".
    pub fn action_text(&self) -> &'static str {
        if self.live && self.party { "Ouvir" } else { "Assistir" }
    }
}

/// O texto da lista: o status (se não é Disponível) e o que a pessoa faz; transmitir e voz têm prioridade.
fn decorate(core: &str, status: UserStatus, activity: Option<&str>) -> String {
    let mut parts = Vec::with_capacity(2);
    match status {
        UserStatus::Idle => parts.push("Ausente"),
        UserStatus::DoNotDisturb => parts.push("Não perturbar"),
        _ => {}
    }
    if core != "Online" {
        parts.push(core);
    } else if let Some(activity) = activity.filter(|a| !text::is_null_or_white_space(Some(a))) {
        parts.push(activity);
    }
    if parts.is_empty() { "Online".into() } else { parts.join(" · ") }
}

/// Quem está Invisível aparece como desconectado, a não ser que esteja na voz ou ao vivo (aí já se mostrou).
pub fn is_shown(peer: &RoomPeer) -> bool {
    let p = &peer.presence;
    p.status.appears_online() || p.live() || p.in_any_voice()
}

/// O que você está fazendo, para o texto embaixo do seu nome.
#[derive(Clone, Debug, Default)]
pub struct SelfState {
    pub status: UserStatus,
    /// O que você está transmitindo ("tela e áudio"); vazio fora do ar.
    pub live_summary: Option<String>,
    pub watching: bool,
    /// O canal de voz em que você está, com o nome que aparece (e o servidor).
    pub voice: Option<String>,
    pub muted: bool,
    pub deafened: bool,
}

impl SelfState {
    pub fn text(&self) -> String {
        let status = match &self.live_summary {
            Some(summary) => format!("Ao vivo · {summary}"),
            None if self.watching => "Assistindo uma transmissão".into(),
            None => self.status.label().into(),
        };
        match &self.voice {
            Some(channel) if self.deafened => format!("Em voz · {channel}, sem som"),
            Some(channel) if self.muted => format!("Em voz · {channel}, mudo"),
            Some(channel) if self.live_summary.is_none() => format!("Em voz · {channel}"),
            _ => status,
        }
    }
}

/// Alguém na coluna dos membros. A linha de quem não está ao vivo fica na cor normal.
pub fn member_row(person: &Person) -> MemberRow {
    MemberRow {
        id: person.id.to_string(),
        name: person.name.clone(),
        palette: palette(person.id),
        status: dot(person.presence),
        subtitle: person.status_text.clone(),
        subtitle_accent: person.live,
        can_message: person.can_message,
        ..Default::default()
    }
}

/// A coluna dos membros da sala da rede: um grupo só, você primeiro e os outros em ordem de nome.
pub fn network_members(me: MemberRow, people: &[Person]) -> Vec<MemberGroup> {
    if hidden(&me) {
        let mut others: Vec<MemberRow> = people.iter().map(member_row).collect();
        others.sort_by(|a, b| culture::compare_ignore_case(&a.name, &b.name));
        let online = group("ONLINE", others);
        return vec![online, group("OFFLINE", vec![MemberRow { offline: true, ..me }])];
    }
    let mut others: Vec<MemberRow> = people.iter().map(member_row).collect();
    others.sort_by(|a, b| culture::compare_ignore_case(&a.name, &b.name));
    let mut members = vec![me];
    members.append(&mut others);
    vec![MemberGroup { title: format!("ONLINE — {}", members.len()), members }]
}

/// Você escolheu aparecer offline e não está se mostrando (nem na voz, nem ao vivo).
fn hidden(me: &MemberRow) -> bool {
    me.status == Status::Invisible && !me.subtitle_accent && !me.subtitle.starts_with("Em voz")
}

/// Quantas pessoas offline aparecem.
const MAX_OFFLINE: usize = 40;

/// A cor e o selo de quem tem cargo num servidor.
pub fn role_of(rules: &SpaceGovernanceState, id: Uuid) -> Option<(NameColor, String)> {
    if rules.is_owner(id) {
        return Some((NameColor::Key("Amber"), "DONO".into()));
    }
    let top = rules.roles_of(id).first().map(|role| role.name.to_uppercase())?;
    Some((rules.color_of(id).map_or(NameColor::Key("Cyan"), NameColor::Rgb), top))
}

/// A coluna dos membros de um servidor por rede: um grupo por cargo (o dono em cima, quem não tem cargo embaixo) e, no
/// fim, quem já passou por ele e não está agora.
pub fn space_members(me: MemberRow, people: &[Person], rules: &SpaceGovernanceState, known: &[SpaceKnownMember], now: i64) -> Vec<MemberGroup> {
    let mine: Option<Uuid> = me.id.parse().ok();
    let mut groups: Vec<(i32, String, Vec<MemberRow>)> = Vec::new();
    let mut unseen = None;
    let me = if hidden(&me) {
        unseen = Some(MemberRow { offline: true, ..me });
        None
    } else {
        Some(me)
    };
    let everyone = mine.zip(me).into_iter().chain(people.iter().map(|person| (person.id, member_row(person))));
    let mut here: HashSet<Uuid> = mine.filter(|_| unseen.is_some()).into_iter().collect();
    for (id, mut row) in everyone {
        here.insert(id);
        let roles = rules.roles_of(id);
        let (rank, title) = match roles.first() {
            _ if rules.is_owner(id) => (i32::MAX, "Dono".to_owned()),
            Some(top) => (top.position, top.name.clone()),
            None => (0, "Membro".into()),
        };
        row.crown = rank == i32::MAX;
        row.name_color = role_of(rules, id).map(|(color, _)| color);
        row.role = if row.crown { title.clone() } else { roles.iter().map(|role| role.name.as_str()).collect::<Vec<_>>().join(", ") };
        match groups.iter_mut().find(|(r, t, _)| *r == rank && *t == title) {
            Some((_, _, members)) => members.push(row),
            None => groups.push((rank, title, vec![row])),
        }
    }
    groups.sort_by_key(|(rank, ..)| std::cmp::Reverse(*rank));
    let mut groups: Vec<MemberGroup> = groups.into_iter().map(|(_, title, members)| group(&title.to_uppercase(), members)).collect();

    let mut away: Vec<&SpaceKnownMember> = known.iter().filter(|m| !here.contains(&m.id) && !rules.is_excluded(m.id, now)).collect();
    away.sort_by_key(|member| std::cmp::Reverse(member.last_seen.to_unix_ms()));
    away.truncate(MAX_OFFLINE);
    if !away.is_empty() || unseen.is_some() {
        let mine_row = unseen.into_iter();
        let rows = away.into_iter().map(|member| {
            let owner = rules.is_owner(member.id);
            MemberRow {
                id: member.id.to_string(),
                name: member.name.clone(),
                palette: palette(member.id),
                offline: true,
                crown: owner,
                name_color: owner.then_some(NameColor::Key("Amber")),
                ..Default::default()
            }
        });
        groups.push(group("OFFLINE", mine_row.chain(rows).collect()));
    }
    groups
}

fn group(title: &str, mut members: Vec<MemberRow>) -> MemberGroup {
    members.sort_by(|a, b| by_name(&a.name, &b.name));
    MemberGroup { title: format!("{title} — {}", members.len()), members }
}

/// Os cartões de atividade, um para cada pessoa ao vivo: primeiro as festas de música, depois quem está transmitindo.
pub fn activity(people: &[Person]) -> Vec<Activity> {
    let parties = people.iter().filter(|p| p.live && p.party);
    parties.chain(people.iter().filter(|p| p.live && !p.party)).map(activity_of).collect()
}

fn activity_of(person: &Person) -> Activity {
    let what = if person.party { "Festa de música".to_owned() } else { format!("Transmitindo {}", person.live_description) };
    let doing = if person.party { "ouvindo" } else { "assistindo" };
    let audience = if person.viewers > 0 { format!(" · {} {doing}", person.viewers) } else { String::new() };
    Activity {
        id: person.id.to_string(),
        name: person.name.clone(),
        palette: palette(person.id),
        status: dot(person.presence),
        text: what + &audience,
        button: person.action_text().into(),
        party: person.party,
    }
}

// ───────────────────────── Voz ─────────────────────────

/// Alguém num canal de voz.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceState {
    pub id: Uuid,
    pub name: String,
    pub muted: bool,
    pub deafened: bool,
    pub me: bool,
    pub live: bool,
    pub party: bool,
    /// O volume desta pessoa só para você (1 = normal, 0 = silenciada).
    pub volume: f64,
    pub speaking: bool,
    /// O arquivo da prévia da transmissão, se ela manda uma.
    pub preview: Option<String>,
}

impl VoiceState {
    pub fn of(peer: &RoomPeer, volume: f64, speaking: bool) -> Self {
        let p = &peer.presence;
        let party = p.live_mode == StreamMode::AudioOnly;
        Self {
            id: peer.id,
            name: p.name.clone(),
            muted: p.muted(),
            deafened: p.deafened(),
            me: false,
            live: p.live() && !party,
            party: p.live() && party,
            volume,
            speaking,
            preview: p.live_preview.as_ref().filter(|_| p.live() && !party).map(|preview| preview.id.clone()),
        }
    }

    pub fn row(&self, time_text: &str) -> VoiceMember {
        let quiet = self.muted || self.deafened;
        VoiceMember {
            id: self.id.to_string(),
            name: self.name.clone(),
            palette: palette(self.id),
            speaking: self.speaking && !quiet,
            // O microfone cortado só aparece quando o fone não está cortado (que já inclui o mudo).
            muted: self.muted && !self.deafened,
            deafened: self.deafened,
            locally_muted: !self.me && self.volume <= 0.001,
            volume_changed: !self.me && self.volume > 0.001 && (self.volume - 1.0).abs() > 0.005,
            live: self.live,
            party: self.party,
            preview: self.preview.clone(),
            time_text: if self.me { time_text.to_owned() } else { String::new() },
            hint: self.hint(),
            ..Default::default()
        }
    }

    /// A dica ao passar o mouse.
    fn hint(&self) -> String {
        let name = &self.name;
        if self.me {
            "Você".into()
        } else if self.volume <= 0.001 {
            format!("{name} · silenciado só para você (botão direito para mudar)")
        } else if (self.volume - 1.0).abs() > 0.005 {
            format!("{name} · volume {:.0}% para você (botão direito para mudar)", self.volume * 100.0)
        } else {
            format!("{name} · botão direito para mudar o volume só para você")
        }
    }
}

/// Fora da voz, o canal em que o botão Entrar põe você: o que tem mais gente, senão o último em que você esteve.
/// `channels` são os canais da lista, na ordem dela, com quantas pessoas estão em cada um.
pub fn suggested_voice_channel(channels: &[(String, usize)], last: Option<&str>) -> String {
    let last = last.unwrap_or(channels::DEFAULT_VOICE_NAME);
    let is_last = |name: &str| channels::same_name(Some(name), Some(last));
    let mut best: Option<&(String, usize)> = None;
    for candidate in channels.iter().filter(|c| c.1 > 0) {
        let better = best.is_none_or(|b| candidate.1 > b.1 || (candidate.1 == b.1 && is_last(&candidate.0) && !is_last(&b.0)));
        if better {
            best = Some(candidate);
        }
    }
    best.or_else(|| channels.iter().find(|c| is_last(&c.0))).map_or_else(|| channels::DEFAULT_VOICE_NAME.into(), |c| c.0.clone())
}

/// O que o clique num canal de voz faz.
pub fn voice_hint(name: &str, current: bool, members: usize, source: &ChannelSource) -> String {
    let action = match (current, members) {
        (true, _) => "Você está neste canal".to_owned(),
        (_, 0) => format!("Entrar no canal {name}"),
        (_, 1) => format!("Entrar no canal {name} (1 pessoa)"),
        (_, n) => format!("Entrar no canal {name} ({n} pessoas)"),
    };
    match source {
        ChannelSource::Space(space) => format!("{action} · servidor {space}"),
        ChannelSource::Default => action,
        ChannelSource::OnServer => format!("{action} · canal do servidor"),
        ChannelSource::Mine => format!("{action} · criado por você"),
        ChannelSource::Owner(owner) => format!("{action} · criado por {owner}"),
        ChannelSource::Unknown => action,
    }
}

// ───────────────────────── Canais de texto ─────────────────────────

/// De quem é um canal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelSource {
    /// O #geral ou a voz Geral.
    Default,
    /// De um servidor por rede (o nome dele).
    Space(String),
    /// Do servidor ScreenFlow.
    OnServer,
    /// Criado por você.
    Mine,
    /// Criado por outra pessoa da sala.
    Owner(String),
    /// Quem criou não está mais na sala.
    Unknown,
}

/// Canal de anúncios ou avisos (o 📢 no lugar do #).
pub fn is_announcements(name: &str) -> bool {
    let name = name.to_lowercase();
    ["anúncio", "anuncio", "aviso", "novidade"].iter().any(|p| name.contains(p))
}

/// O assunto do canal, ao lado do nome na conversa.
pub fn topic(channel: &RoomChannel, source: &ChannelSource, server_room: bool) -> String {
    if let ChannelSource::Space(space) = source {
        return if channel.is_default() {
            format!("Conversa de todo mundo do servidor {space}. Só quem está nesta rede (com a chave dela) vê.")
        } else {
            format!("Canal do servidor {space}: fica guardado com todo mundo dele, e qualquer pessoa do servidor muda o nome ou apaga (botão direito no canal).")
        };
    }
    if channel.is_default() {
        return if server_room {
            "Conversa de todo mundo do servidor. Fica guardada nele, e quem ainda está numa versão antiga do ScreenFlow também vê este canal."
        } else {
            "Conversa de todo mundo da rede. Quem ainda está numa versão antiga do ScreenFlow também vê este canal."
        }
        .into();
    }
    match source {
        ChannelSource::OnServer => "Canal do servidor: fica guardado nele, e qualquer pessoa no servidor pode mudar o nome ou apagar (botão direito no canal).".into(),
        ChannelSource::Mine => "Canal criado por você. Aparece para todo mundo da sala enquanto você estiver nela (botão direito no canal para mudar o nome ou apagar).".into(),
        ChannelSource::Owner(owner) => format!("Canal criado por {owner}."),
        _ if server_room => "Este canal não está mais no servidor. A conversa fica aqui até você fechar o ScreenFlow.".into(),
        _ => "Canal criado por alguém da sala.".into(),
    }
}

/// O que aparece num canal ainda sem mensagens: o título e o texto.
pub fn empty_channel(name: &str, space: bool) -> (String, &'static str) {
    let default = channels::is_default(RoomChannelKind::Text, Some(name));
    let title = if default { "Ninguém escreveu nada ainda".into() } else { format!("Este é o começo do #{name}") };
    let text = match (default, space) {
        (true, false) => "Mande um oi: a mensagem vai para todo mundo que está com o ScreenFlow aberto na sua rede.",
        (true, true) => "Mande um oi: a mensagem vai só para quem está neste servidor, cifrada com a chave dele.",
        (false, false) => "Mande a primeira mensagem do canal. Quem está na sala vê o canal na lista da esquerda.",
        (false, true) => "Mande a primeira mensagem do canal. Todo mundo do servidor vê o canal na lista da esquerda.",
    };
    (title, text)
}

// ───────────────────────── Mensagens ─────────────────────────

/// As mensagens de um canal, em ordem de horário e sem repetidas.
#[derive(Clone, Debug, Default)]
pub struct Conversation {
    messages: Vec<RoomChatMessage>,
    /// Já passaram por aqui (quem mandou, id): não entram de novo, mesmo depois de saírem do limite.
    seen: HashSet<(Uuid, u64)>,
}

impl Conversation {
    /// Põe a mensagem no lugar dela. `false`: já estava, ou é mais antiga que tudo o que cabe na tela.
    pub fn insert(&mut self, message: RoomChatMessage) -> bool {
        if !self.seen.insert((message.author_id, message.message_id)) {
            return false;
        }
        let mut index = self.messages.len();
        while index > 0 && self.messages[index - 1].time_ms > message.time_ms {
            index -= 1;
        }
        if index == 0 && self.messages.len() >= CHANNEL_CAPACITY {
            return false;
        }
        self.messages.insert(index, message);
        if self.messages.len() > CHANNEL_CAPACITY {
            self.messages.remove(0);
        }
        true
    }

    /// Junta a conversa de outro canal (ele mudou de nome), na ordem de horário.
    pub fn absorb(&mut self, other: Conversation) {
        let known = other.seen;
        for message in other.messages {
            self.insert(message);
        }
        self.seen.extend(known);
    }

    /// Tira uma mensagem (excluída por alguém). Ela não volta se chegar de novo pelo histórico de outro PC.
    pub fn remove(&mut self, author: Uuid, message_id: u64) -> Option<RoomChatMessage> {
        let index = self.messages.iter().position(|m| m.author_id == author && m.message_id == message_id)?;
        Some(self.messages.remove(index))
    }

    /// (2.1.2) A mensagem com o texto novo no lugar da antiga.
    pub fn replace(&mut self, message: &RoomChatMessage) {
        if let Some(old) = self.messages.iter_mut().find(|m| m.author_id == message.author_id && m.message_id == message.message_id) {
            old.text.clone_from(&message.text);
            old.edited = message.edited;
        }
    }

    pub fn find(&self, author: Uuid, message_id: u64) -> Option<&RoomChatMessage> {
        self.messages.iter().find(|m| m.author_id == author && m.message_id == message_id)
    }

    pub fn messages(&self) -> &[RoomChatMessage] {
        &self.messages
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// O id de uma mensagem na tela: quem mandou e o número dela.
pub fn message_id(author: Uuid, message_id: u64) -> String {
    format!("{}:{message_id}", author.simple())
}

/// Volta do id da tela para quem mandou e o número.
pub fn parse_message_id(id: &str) -> Option<(Uuid, u64)> {
    let (author, number) = id.split_once(':')?;
    Some((text::parse_guid_n(author)?, number.parse().ok()?))
}

/// O tamanho da imagem na conversa.
pub fn picture_size(width: i32, height: i32) -> (f32, f32) {
    let (w, h) = (width.max(1) as f64, height.max(1) as f64);
    let scale = (PICTURE_MAX.0 / w).min(PICTURE_MAX.1 / h).min(1.0);
    // `Math.Round` do C#: o meio vai para o par.
    let side = |v: f64| (v * scale).round_ties_even().max(PICTURE_MIN) as f32;
    (side(width as f64), side(height as f64))
}

/// As linhas das mensagens de um canal: a linha do dia, e a foto com o nome só na primeira de cada grupo.
/// `me` é o seu id e `name`, o seu nome (para as menções).
pub fn message_rows(messages: &[RoomChatMessage], me: Uuid, name: &str, clock: &Clock) -> Vec<Message> {
    let mut previous: Option<&RoomChatMessage> = None;
    messages
        .iter()
        .map(|message| {
            let show_day = previous.is_none_or(|p| !clock.same_day(p.time_ms, message.time_ms));
            let show_header =
                show_day || previous.is_none_or(|p| p.author_id != message.author_id || message.time_ms - p.time_ms > GROUP_WINDOW_MS);
            previous = Some(message);
            let mine = message.author_id == me;
            let invite = screenflow_room::spaces::find_invite(Some(message.caption()));
            let body = match &invite {
                // O código vira o cartão do convite.
                Some((code, _)) => message.caption().replace(code.as_str(), "").split_whitespace().collect::<Vec<_>>().join(" "),
                None => message.caption().to_owned(),
            };
            Message {
                id: message_id(message.author_id, message.message_id),
                author: message.author_name.clone(),
                palette: palette(message.author_id),
                mine,
                time_text: time_text(clock, message.time_ms),
                day_text: if show_day { day_text(clock, message.time_ms) } else { String::new() },
                show_header,
                embed: embed(&body),
                parts: link_parts(&body),
                body,
                full_time: full_time(clock, message.time_ms),
                file: message.file.as_ref().filter(|file| file.is_valid()).map(|file| Box::new(crate::app::file_card(file, message.author_id, &message.author_name, mine))),
                voice: message.voice.as_ref().filter(|voice| voice.is_valid()).map(|voice| Box::new(VoiceCard { voice: voice.clone(), author: message.author_id, mine, ..Default::default() })),
                sticker: message.sticker.as_ref().filter(|sticker| sticker.is_valid()).map(|sticker| {
                    Box::new(StickerCard {
                        sticker: sticker.clone(),
                        author: message.author_id,
                        mine,
                        fresh: !mine && !message.history && (0..FRESH_MS).contains(&(clock.now_ms - message.time_ms)),
                        state: Default::default(),
                        animate: false,
                        repeat: false,
                        playing: None,
                        sound_problem: "",
                    })
                }),
                invite: invite.map(|(_, invite)| {
                    let name = if invite.name.is_empty() { "um servidor" } else { &invite.name };
                    format!("Convite para entrar em {name}")
                }),
                image_id: message.image.as_ref().map(|i| i.id.clone()).unwrap_or_default(),
                image_info: message.image.as_ref().map(|i| image_info(i.width, i.height, i.size as usize)).unwrap_or_default(),
                forwarded: message.forwarded,
                edited: message.edited,
                reply: message.reply.as_ref().filter(|r| r.is_valid()).map(|r| {
                    let snippet = if r.snippet.is_empty() { "Mensagem sem texto".to_owned() } else { r.snippet.clone() };
                    (r.author_name.clone(), snippet)
                }),
                reply_to: message.reply.as_ref().filter(|r| r.is_valid()).map(|r| message_id(r.author_id, r.message_id)).unwrap_or_default(),
                image: message.image.as_ref().map(|i| picture_size(i.width, i.height)),
                mentions_me: !mine && screenflow_room::mentions::mentions(Some(message.caption()), Some(name)),
                ..Default::default()
            }
        })
        .collect()
}

/// Até quando uma figurinha que chegou conta como nova (o som dela pode tocar sozinho).
const FRESH_MS: i64 = 20_000;

/// "1920 × 1080 · 320 KB".
pub fn image_info(width: i32, height: i32, bytes: usize) -> String {
    format!("{width} × {height} · {:.0} KB", (bytes as f64 / 1024.0).round_ties_even())
}

/// "segunda-feira, 21/12/2026 às 20:05".
pub fn full_time(clock: &Clock, ms: i64) -> String {
    let t = clock.at(ms);
    format!("{}, {:02}/{:02}/{} às {:02}:{:02}", t.weekday_name(), t.day, t.month, t.year, t.hour, t.minute)
}

/// O texto com os links separados (vazio quando não tem nenhum).
fn link_parts(body: &str) -> Vec<TextPart> {
    if !body.contains("://") && !body.contains("www.") && !body.contains('.') {
        return Vec::new();
    }
    let parts = screenflow_room::links::split(Some(body));
    if !parts.iter().any(|part| part.is_link()) {
        return Vec::new();
    }
    let part = |part: screenflow_room::links::ChatTextPart| match part.url {
        Some(url) => TextPart::Link(part.text, url.to_string()),
        None => TextPart::Text(part.text),
    };
    parts.into_iter().map(part).collect()
}

/// O primeiro link que toca aqui dentro.
fn embed(body: &str) -> Option<Box<EmbedCard>> {
    if !body.contains("://") && !body.contains("www.") {
        return None;
    }
    let parts = screenflow_room::links::split(Some(body));
    let info = parts.iter().filter_map(|part| part.url.as_ref()).find_map(screenflow_room::links::resolve)?;
    Some(Box::new(EmbedCard { info, playing: None }))
}

/// O começo do texto de uma mensagem, para as listas.
pub fn snippet(message: &RoomChatMessage) -> String {
    let text = message.caption().split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return "Imagem, arquivo ou figurinha".into();
    }
    if text::utf16_len(&text) > 110 { format!("{}…", text::cut_utf16(&text, 110)) } else { text }
}

// ───────────────────────── Lista de servidores ─────────────────────────

/// "3 online", "Só você por enquanto…", "Desconectado"… `chosen_adapter`: o servidor usa um adaptador escolhido à mão.
pub fn connection_text(connection: Connection, online: usize, chosen_adapter: bool) -> String {
    match connection {
        Connection::Online if online == 1 => "1 online".into(),
        Connection::Online => format!("{online} online"),
        Connection::Searching => "Só você por enquanto (procurando quem está na rede)".into(),
        Connection::NoNetwork if chosen_adapter => "O adaptador escolhido está desligado".into(),
        Connection::NoNetwork => "Sem internet neste PC".into(),
        Connection::Disconnected => "Desconectado".into(),
        Connection::NeedsKey => "Precisa da senha da rede de novo".into(),
        Connection::Failed => "Não abriu".into(),
    }
}

/// A dica de um servidor na coluna da esquerda.
pub fn rail_hint(name: &str, status: &str, in_voice: bool, unread: u32) -> String {
    let mut line = format!("{name} · {status}");
    if in_voice {
        line += " · você está na voz";
    }
    match unread {
        0 => {}
        1 => line += " · 1 mensagem nova",
        n => line += &format!(" · {n} mensagens novas"),
    }
    line
}

/// A ordem de nome das listas da sala (sem diferença de maiúsculas, como o português do Brasil).
pub fn by_name(a: &str, b: &str) -> Ordering {
    culture::compare_ignore_case(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use screenflow_room::packet::RoomPresence;
    use screenflow_room::room_state::RoomPeerTable;

    const BRAZIL: i32 = -180;
    /// 18/12/2026 20:10 em Brasília.
    const NOW: i64 = 1_797_635_400_000;

    fn clock() -> Clock {
        Clock::fixed(NOW, BRAZIL)
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn peer(name: &str, flags: PresenceFlags, change: impl FnOnce(&mut RoomPresence)) -> RoomPeer {
        let mut presence = RoomPresence::new(name, "1.8.5", flags);
        change(&mut presence);
        let mut table = RoomPeerTable::default();
        table.update(id(7), presence, "26.1.2.3:47800".parse().unwrap(), 5);
        table.find(id(7)).unwrap().clone()
    }

    fn person(name: &str, flags: PresenceFlags, change: impl FnOnce(&mut RoomPresence)) -> Person {
        Person::new(&peer(name, flags, change), str::to_owned)
    }

    fn message(author: u128, number: u64, time_ms: i64, text: &str) -> RoomChatMessage {
        RoomChatMessage::new(id(author), format!("Pessoa {author}"), number, time_ms, text)
    }

    #[test]
    fn times_follow_the_local_day() {
        let c = clock();
        assert_eq!(time_text(&c, NOW), "20:10");
        // 23:30 de ontem em Brasília já é hoje em UTC: vale o dia daqui.
        let last_night = NOW - (20 * 60 + 40) * 60_000;
        assert_eq!(time_text(&c, last_night), "17/12 23:30");
        assert_eq!(day_text(&c, NOW), "18 de dezembro de 2026");
        assert_eq!(day_text(&c, last_night), "17 de dezembro de 2026");
        assert_eq!(day_text(&Clock::fixed(NOW, 0), NOW - 300 * 86_400_000), "21 de fevereiro de 2026");
        assert_eq!(elapsed_text(725_000), "0:12:05");
        assert_eq!(elapsed_text(-4), "0:00:00");
        assert_eq!(elapsed_text(36_000_000 + 61_000), "10:01:01");
    }

    #[test]
    fn a_person_says_what_they_are_doing() {
        let base = PresenceFlags::CHANNELS;
        assert_eq!(person("Ana", base, |_| {}).status_text, "Online");
        assert_eq!(person("Ana", base, |p| p.activity = Some("Minecraft".into())).status_text, "Minecraft");
        // O que a pessoa escreveu vale mais que o programa que ela usa.
        let both = person("Ana", base, |p| {
            p.activity = Some("Minecraft".into());
            p.custom_status = Some("de folga".into());
        });
        assert_eq!(both.status_text, "de folga");
        assert_eq!(person("Ana", base, |p| p.status = UserStatus::Idle).status_text, "Ausente");
        assert_eq!(person("Ana", PresenceFlags::NONE, |_| {}).status_text, "Online · versão antiga, só vê o #geral");
        let voice = person("Ana", base | PresenceFlags::IN_VOICE | PresenceFlags::MUTED, |p| p.activity = Some("Minecraft".into()));
        assert_eq!(voice.status_text, "Online · na voz: Geral, mudo");
        assert_eq!(voice.voice_channel.as_deref(), Some("Geral"));
        assert!(voice.in_voice);
        let quiet = person("Ana", base | PresenceFlags::IN_VOICE_CHANNEL | PresenceFlags::DEAFENED, |p| {
            p.voice_channel = Some("Valorant".into());
            p.status = UserStatus::DoNotDisturb;
        });
        assert_eq!(quiet.status_text, "Não perturbar · Online · na voz: Valorant, sem som");
        assert_eq!(person("Ana", base | PresenceFlags::WATCHING, |_| {}).status_text, "Assistindo uma transmissão");
    }

    #[test]
    fn a_private_call_and_a_server_channel_hide_the_technical_name() {
        let flags = PresenceFlags::CHANNELS | PresenceFlags::IN_VOICE_CHANNEL;
        let call = call::channel_for(id(99));
        assert_eq!(person("Ana", flags, |p| p.voice_channel = Some(call)).status_text, "Online · na voz: chamada privada");
        // Num servidor por rede o pacote leva o id do canal: aparece o nome dele.
        let peer = peer("Ana", flags, |p| p.voice_channel = Some("3fa9c1e2b4d5".into()));
        let named = Person::new(&peer, |c| if c == "3fa9c1e2b4d5" { "Ranqueada".into() } else { c.into() });
        assert_eq!(named.status_text, "Online · na voz: Ranqueada");
    }

    #[test]
    fn who_is_live_shows_what_and_how() {
        let live = PresenceFlags::CHANNELS | PresenceFlags::LIVE | PresenceFlags::LIVE_AUDIO;
        let screen = person("Ana", live | PresenceFlags::PIN_REQUIRED, |p| {
            p.live_address = Some("26.9.9.9".parse().unwrap());
            p.viewers = 2;
        });
        assert_eq!(screen.status_text, "Ao vivo · tela e áudio · com PIN");
        assert_eq!(screen.live_description, "tela e áudio · com PIN");
        assert_eq!(screen.watch, Some(("26.9.9.9".parse().unwrap(), screenflow_room::packet::DEFAULT_CONTROL_PORT)));
        assert_eq!(screen.action_text(), "Assistir");
        let party = person("Bia", live, |p| p.live_mode = StreamMode::AudioOnly);
        assert_eq!(party.status_text, "Ao vivo · festa de música");
        assert_eq!(party.action_text(), "Ouvir");

        let card = activity(std::slice::from_ref(&screen)).remove(0);
        assert_eq!(card.text, "Transmitindo tela e áudio · com PIN · 2 assistindo");
        assert_eq!((card.button.as_str(), card.party), ("Assistir", false));
        // A festa de música aparece antes de quem transmite a tela.
        let cards = activity(&[screen, Person { viewers: 1, ..party }]);
        assert_eq!(cards.iter().map(|card| card.name.as_str()).collect::<Vec<_>>(), ["Bia", "Ana"]);
        assert_eq!((cards[0].text.as_str(), cards[0].party), ("Festa de música · 1 ouvindo", true));
        assert!(activity(&[person("Ana", PresenceFlags::CHANNELS, |_| {})]).is_empty());
    }

    #[test]
    fn invisible_people_only_show_up_when_they_show_themselves() {
        let invisible = |flags| peer("Ana", flags, |p| p.status = UserStatus::Invisible);
        assert!(!is_shown(&invisible(PresenceFlags::CHANNELS)));
        assert!(is_shown(&invisible(PresenceFlags::CHANNELS | PresenceFlags::IN_VOICE)));
        assert!(is_shown(&invisible(PresenceFlags::CHANNELS | PresenceFlags::LIVE)));
        assert!(is_shown(&peer("Ana", PresenceFlags::CHANNELS, |_| {})));
    }

    #[test]
    fn my_line_puts_the_voice_first() {
        let mut me = SelfState::default();
        assert_eq!(me.text(), "Disponível");
        me.watching = true;
        assert_eq!(me.text(), "Assistindo uma transmissão");
        me.voice = Some("Geral".into());
        assert_eq!(me.text(), "Em voz · Geral");
        me.live_summary = Some("tela".into());
        assert_eq!(me.text(), "Ao vivo · tela");
        me.muted = true;
        assert_eq!(me.text(), "Em voz · Geral, mudo");
        me.deafened = true;
        assert_eq!(me.text(), "Em voz · Geral, sem som");
    }

    #[test]
    fn members_start_with_me_and_follow_the_alphabet() {
        let me = MemberRow { name: "Zé".into(), ..Default::default() };
        let named = |name: &str| person(name, PresenceFlags::CHANNELS, |_| {});
        let groups = network_members(me, &[named("bruno"), named("Ébano"), named("Ana"), named("Carla")]);
        assert_eq!(groups[0].title, "ONLINE — 5");
        let names: Vec<&str> = groups[0].members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Zé", "Ana", "bruno", "Carla", "Ébano"]);
    }

    #[test]
    fn messages_go_in_by_time_without_repeating() {
        let mut talk = Conversation::default();
        assert!(talk.insert(message(1, 1, 100, "a")));
        assert!(talk.insert(message(1, 2, 300, "c")));
        assert!(talk.insert(message(2, 1, 200, "b")), "o mesmo número de outra pessoa é outra mensagem");
        assert!(!talk.insert(message(1, 2, 300, "c")));
        assert_eq!(talk.messages().iter().map(|m| m.text.as_str()).collect::<String>(), "abc");
        // Na mesma hora, a que chegou depois fica depois.
        assert!(talk.insert(message(3, 9, 200, "d")));
        assert_eq!(talk.messages().iter().map(|m| m.text.as_str()).collect::<String>(), "abdc");
        // Uma excluída não volta pelo histórico de outro PC.
        assert_eq!(talk.remove(id(3), 9).unwrap().text, "d");
        assert!(!talk.insert(message(3, 9, 200, "d")));
        assert!(talk.find(id(2), 1).is_some() && talk.find(id(3), 9).is_none());
    }

    #[test]
    fn a_channel_keeps_the_last_300_messages() {
        let mut talk = Conversation::default();
        for n in 0..CHANNEL_CAPACITY as u64 + 5 {
            assert!(talk.insert(message(1, n + 1, 1000 + n as i64, "x")));
        }
        assert_eq!(talk.messages().len(), CHANNEL_CAPACITY);
        assert_eq!(talk.messages()[0].message_id, 6);
        assert!(!talk.insert(message(2, 1, 10, "velha")), "mais antiga que tudo o que cabe na tela");
        assert!(talk.insert(message(2, 2, 1100, "no meio")));
        assert_eq!(talk.messages().len(), CHANNEL_CAPACITY);
        assert_eq!(talk.messages()[0].message_id, 7);
    }

    #[test]
    fn messages_of_the_same_person_share_the_name_for_five_minutes() {
        let minute = 60_000;
        let start = NOW - 30 * minute;
        let list = [
            message(1, 1, start, "oi"),
            message(1, 2, start + 5 * minute, "no limite"),
            message(1, 3, start + 10 * minute + 1, "passou"),
            message(2, 4, start + 11 * minute, "outra pessoa"),
        ];
        let rows = message_rows(&list, id(2), "Pessoa 2", &clock());
        assert_eq!(rows.iter().map(|r| r.show_header).collect::<Vec<_>>(), [true, false, true, true]);
        assert_eq!(rows.iter().map(|r| r.mine).collect::<Vec<_>>(), [false, false, false, true]);
        assert_eq!(rows[0].day_text, "18 de dezembro de 2026");
        assert!(rows[1..].iter().all(|r| r.day_text.is_empty()));
        assert_eq!(rows[0].time_text, "19:40");
        assert_eq!(parse_message_id(&rows[3].id), Some((id(2), 4)));
        assert_eq!(parse_message_id("lixo"), None);
    }

    #[test]
    fn a_new_day_opens_a_group_even_two_minutes_later() {
        let midnight = NOW - (20 * 60 + 10) * 60_000;
        let list = [message(1, 1, midnight - 60_000, "boa noite"), message(1, 2, midnight + 60_000, "bom dia")];
        let rows = message_rows(&list, id(9), "Eu", &clock());
        assert_eq!(rows[0].day_text, "17 de dezembro de 2026");
        assert_eq!((rows[1].day_text.as_str(), rows[1].show_header), ("18 de dezembro de 2026", true));
        assert_eq!(rows[0].time_text, "17/12 23:59");
    }

    #[test]
    fn mentions_and_pictures_come_from_the_message() {
        let mut picture = message(1, 1, NOW, "@Zé olha isso");
        picture.image = Some(screenflow_room::packet::ChatImage { id: "a".repeat(32), size: 10, width: 1920, height: 1080 });
        picture.reply = Some(message(2, 5, NOW, "").reply_quote());
        let rows = message_rows(std::slice::from_ref(&picture), id(9), "Zé", &clock());
        assert!(rows[0].mentions_me);
        assert_eq!(rows[0].image, Some((340.0, 191.0)));
        assert_eq!(rows[0].reply, Some(("Pessoa 2".into(), "Mensagem sem texto".into())));
        // A própria mensagem não chama quem escreveu.
        assert!(!message_rows(&[picture], id(1), "Zé", &clock())[0].mentions_me);
        assert_eq!(picture_size(10, 4000), (48.0, 280.0));
        assert_eq!(picture_size(100, 60), (100.0, 60.0));
    }

    #[test]
    fn the_join_button_goes_where_the_people_are() {
        let list = |items: &[(&str, usize)]| items.iter().map(|(n, c)| (n.to_string(), *c)).collect::<Vec<_>>();
        assert_eq!(suggested_voice_channel(&list(&[("Geral", 0), ("Música", 2), ("Valorant", 1)]), None), "Música");
        assert_eq!(suggested_voice_channel(&list(&[("Geral", 1), ("Música", 1)]), Some("musica")), "Música");
        assert_eq!(suggested_voice_channel(&list(&[("Geral", 1), ("Música", 1)]), None), "Geral");
        assert_eq!(suggested_voice_channel(&list(&[("Geral", 0), ("Música", 0)]), Some("Música")), "Música");
        assert_eq!(suggested_voice_channel(&list(&[("Geral", 0)]), Some("Sumiu")), "Geral");
    }

    #[test]
    fn a_volume_only_for_you_marks_the_person() {
        let mut state = VoiceState::of(&peer("Ana", PresenceFlags::CHANNELS | PresenceFlags::IN_VOICE, |_| {}), 1.0, true);
        let row = state.row("0:01:00");
        assert!(row.speaking && !row.locally_muted && !row.volume_changed && row.time_text.is_empty());
        assert_eq!(row.hint, "Ana · botão direito para mudar o volume só para você");
        state.volume = 0.0;
        assert!(state.row("").locally_muted);
        state.volume = 1.5;
        assert_eq!(state.row("").hint, "Ana · volume 150% para você (botão direito para mudar)");
        state.muted = true;
        assert!(!state.row("").speaking, "com o microfone cortado, o anel de quem fala não aparece");
        state.me = true;
        assert_eq!((state.row("0:01:00").time_text.as_str(), state.row("").hint.as_str()), ("0:01:00", "Você"));
    }

    #[test]
    fn topics_say_whose_channel_it_is() {
        let text = |name: &str| RoomChannel::new(RoomChannelKind::Text, name);
        assert!(topic(&text("geral"), &ChannelSource::Default, false).starts_with("Conversa de todo mundo da rede."));
        assert!(topic(&text("geral"), &ChannelSource::Default, true).starts_with("Conversa de todo mundo do servidor. Fica guardada"));
        assert_eq!(topic(&text("musica"), &ChannelSource::Owner("Ana".into()), false), "Canal criado por Ana.");
        assert_eq!(topic(&text("musica"), &ChannelSource::Unknown, false), "Canal criado por alguém da sala.");
        assert!(topic(&text("musica"), &ChannelSource::Space("Clube".into()), false).starts_with("Canal do servidor Clube:"));
        assert!(is_announcements("Avisos-da-semana") && !is_announcements("geral"));
        assert_eq!(empty_channel("geral", false).0, "Ninguém escreveu nada ainda");
        assert_eq!(empty_channel("musica", true).0, "Este é o começo do #musica");
        assert_eq!(voice_hint("Geral", false, 1, &ChannelSource::Default), "Entrar no canal Geral (1 pessoa)");
        assert_eq!(voice_hint("Jogos", false, 3, &ChannelSource::Owner("Ana".into())), "Entrar no canal Jogos (3 pessoas) · criado por Ana");
    }

    #[test]
    fn the_rail_says_how_the_connection_is() {
        assert_eq!(connection_text(Connection::Online, 1, false), "1 online");
        assert_eq!(connection_text(Connection::Online, 4, false), "4 online");
        assert_eq!(connection_text(Connection::NoNetwork, 0, false), "Sem internet neste PC");
        assert_eq!(connection_text(Connection::NoNetwork, 0, true), "O adaptador escolhido está desligado");
        assert_eq!(rail_hint("Clube", "4 online", true, 1), "Clube · 4 online · você está na voz · 1 mensagem nova");
        assert_eq!(rail_hint("Clube", "Desconectado", false, 12), "Clube · Desconectado · 12 mensagens novas");
    }
}
