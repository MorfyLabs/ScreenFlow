//! Enquetes de administração (1.8.3) e de expulsão (1.6.0): as regras, os votos assinados, a prova que acompanha a ação e
//! o livro das enquetes abertas. Porta de `AdminPoll.cs` e `KickPoll.cs`. As horas são ms desde 1970; os eventos
//! `Changed` do C# viram o retorno das funções (quem chama avisa a tela).

use std::collections::{HashMap, HashSet};

use screenflow_security::signer::{self, SpaceSigner, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::admin::{AdminAction, AdminActionSpec};
use crate::channels;
use crate::governance::{
    clean_server_name, is_valid_role_id, parse_decree_key, permission, read_decree, sanction_payload, GovernanceEntry, GovernanceKind,
    SpaceSanction, MAX_DECREE_TEXT_BYTES,
};
use crate::rules::SpaceGovernanceState;
use crate::text;

const MINUTE_MS: i64 = 60_000;
const MAX_CLOCK_MS: i64 = 253_402_300_799_999;

// ───────────────────────── Enquetes de administração ─────────────────────────

/// Um voto assinado: a chave de quem votou é a registrada nos cargos (por isso não vai junto).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminVote {
    pub yes: bool,
    pub signature: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminPollOutcome {
    Open,
    Passed,
    Rejected,
    Expired,
}

/// Quanto tempo a enquete fica aberta para votar.
pub const WINDOW_MS: i64 = MINUTE_MS;
/// Quanto tempo depois de aberta a ação ainda pode ser assinada (e valer como prova).
pub const SIGN_WINDOW_MS: i64 = 10 * MINUTE_MS;
pub const OWNER_POINTS: i32 = 2;
pub const MIN_VOTERS: i32 = 2;
pub const MIN_ELIGIBLE: i32 = 2;
pub const MAX_PROOF_VOTES: usize = 10;
pub const MAX_ELIGIBLE_VOTERS: i32 = 18;
pub const COOLDOWN_MS: i64 = 2 * MINUTE_MS;
pub const MAX_OPEN: usize = 4;
pub const MIN_DURATION_SECONDS: i32 = 60;
pub const MAX_DURATION_SECONDS: i32 = 24 * 3600;
pub const DURATION_CHOICES_SECONDS: [i32; 5] = [60, 300, 900, 3600, 86_400];
pub const SLOW_CHAT_SECONDS: i32 = 15;
pub const INSTANT_SECONDS: i32 = 60;

const VOTE_BYTES: usize = 16 + SIGNATURE_BYTES;
const PROOF_HEADER_BYTES: usize = 2 + 16 + 8 + 1 + 1 + AdminActionSpec::WIRE_BYTES;

/// Uma enquete de administração aberta neste PC.
#[derive(Clone, Debug)]
pub struct AdminPoll {
    pub id: Uuid,
    pub spec: AdminActionSpec,
    pub initiator: Uuid,
    /// Quando foi aberta (ms, relógio de quem abriu): entra na assinatura dos votos.
    pub started: i64,
    /// Quantas pessoas podem votar (de 0 a 255).
    pub eligible: i32,
    /// Quando apareceu neste PC (o prazo conta daqui).
    pub opened: i64,
    /// O dono (o voto dele vale dois pontos).
    pub owner: Uuid,
    pub resolved: bool,
    /// O texto das ações que têm um (canal, nome novo, id do cargo).
    pub text: String,
    votes: HashMap<Uuid, AdminVote>,
}

impl AdminPoll {
    pub fn new(id: Uuid, spec: AdminActionSpec, initiator: Uuid, started: i64, eligible: i32, opened: i64) -> Self {
        Self { id, spec, initiator, started, eligible: eligible.clamp(0, 255), opened, owner: Uuid::nil(), resolved: false, text: String::new(), votes: HashMap::new() }
    }

    pub fn deadline(&self) -> i64 {
        self.opened + WINDOW_MS
    }

    pub fn total_points(&self) -> i32 {
        total_points(self.eligible)
    }

    fn points(&self, yes: bool) -> i32 {
        self.votes.iter().filter(|(_, v)| v.yes == yes).map(|(voter, _)| points_of(*voter, self.owner)).sum()
    }

    pub fn yes_points(&self) -> i32 {
        self.points(true)
    }

    pub fn no_points(&self) -> i32 {
        self.points(false)
    }

    pub fn voters(&self) -> i32 {
        self.votes.len() as i32
    }

    pub fn owner_voted_yes(&self) -> bool {
        self.votes.get(&self.owner).is_some_and(|v| v.yes)
    }

    pub fn owner_voted_no(&self) -> bool {
        self.votes.get(&self.owner).is_some_and(|v| !v.yes)
    }

    pub fn has_voted(&self, voter: Uuid) -> bool {
        self.votes.contains_key(&voter)
    }

    pub fn vote_of(&self, voter: Uuid) -> Option<&AdminVote> {
        self.votes.get(&voter)
    }

    pub(crate) fn add(&mut self, voter: Uuid, vote: AdminVote) -> bool {
        if self.votes.contains_key(&voter) {
            return false;
        }
        self.votes.insert(voter, vote);
        true
    }

    pub fn is_open(&self, now: i64) -> bool {
        !self.resolved && now < self.deadline()
    }

    pub fn passed(&self) -> bool {
        passes(self.yes_points(), self.total_points(), self.owner_voted_yes(), self.voters())
    }

    pub fn outcome_at(&self, now: i64) -> AdminPollOutcome {
        if self.passed() {
            return AdminPollOutcome::Passed;
        }
        let best = self.total_points() - self.no_points();
        if !passes(best, self.total_points(), !self.owner_voted_no(), self.voters().max(MIN_VOTERS)) {
            return AdminPollOutcome::Rejected;
        }
        if self.is_open(now) { AdminPollOutcome::Open } else { AdminPollOutcome::Expired }
    }

    /// Os votos "sim": quem abriu primeiro, depois o dono, depois pelo id.
    pub fn yes_votes(&self) -> Vec<(Uuid, AdminVote)> {
        let mut yes: Vec<(Uuid, AdminVote)> = self.votes.iter().filter(|(_, v)| v.yes).map(|(k, v)| (*k, v.clone())).collect();
        yes.sort_by_key(|(voter, _)| (*voter != self.initiator, *voter != self.owner, *voter));
        yes
    }
}

pub fn points_of(voter: Uuid, owner: Uuid) -> i32 {
    if voter == owner && !owner.is_nil() { OWNER_POINTS } else { 1 }
}

pub fn total_points(eligible: i32) -> i32 {
    eligible + OWNER_POINTS - 1
}

/// Passa com mais da metade dos pontos de quem pode votar, ou metade exata com o sim do dono, e ao menos 2 votos.
pub fn passes(yes_points: i32, total_points: i32, owner_yes: bool, voters: i32) -> bool {
    voters >= MIN_VOTERS && (yes_points * 2 > total_points || (yes_points * 2 == total_points && owner_yes))
}

pub fn needs_duration(action: AdminAction) -> bool {
    !matches!(action, AdminAction::TransferOwner | AdminAction::ClearChat | AdminAction::RenameServer | AdminAction::GiveRole)
}

pub fn is_instant(action: AdminAction) -> bool {
    matches!(action, AdminAction::ClearChat | AdminAction::RenameServer | AdminAction::GiveRole)
}

pub fn decree_seconds(spec: &AdminActionSpec) -> i32 {
    if is_instant(spec.action) { INSTANT_SECONDS } else { spec.duration_seconds }
}

pub fn is_against_person(action: AdminAction) -> bool {
    use AdminAction::*;
    matches!(action, MuteVoice | BanChat | MuteChat | Kick | VoiceTimeout | Deafen | SlowChat)
}

pub fn has_person_target(action: AdminAction) -> bool {
    !matches!(action, AdminAction::ClearChat | AdminAction::LockChannel | AdminAction::RenameServer)
}

pub fn needs_text(action: AdminAction) -> bool {
    matches!(action, AdminAction::ClearChat | AdminAction::LockChannel | AdminAction::RenameServer | AdminAction::GiveRole)
}

pub fn has_arg(action: AdminAction) -> bool {
    needs_text(action) || action == AdminAction::PinMessage
}

/// O texto limpo de uma ação (nome do canal sem acento nem maiúscula, nome do servidor sem lixo, id do cargo).
pub fn clean_text(action: AdminAction, text: Option<&str>) -> String {
    match action {
        AdminAction::ClearChat | AdminAction::LockChannel => channels::key(text),
        AdminAction::RenameServer => clean_server_name(text),
        AdminAction::GiveRole if is_valid_role_id(text) => text.unwrap_or_default().to_string(),
        _ => String::new(),
    }
}

/// O resumo de 16 bytes do texto de uma ação (vazio se o texto não vale).
pub fn arg_of(action: AdminAction, text: Option<&str>) -> Uuid {
    let clean = clean_text(action, text);
    if clean.is_empty() {
        return Uuid::nil();
    }
    let hash = Sha256::digest(format!("SFARG1:{}:{clean}", action as u8).as_bytes());
    Uuid::from_bytes_le(hash[..16].try_into().unwrap())
}

/// O argumento de "fixar": o número da mensagem.
pub fn message_arg(message_id: u64) -> Uuid {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&message_id.to_be_bytes());
    bytes[15] = 1;
    Uuid::from_bytes(bytes)
}

pub fn message_id_of(arg: Uuid) -> u64 {
    u64::from_be_bytes(arg.as_bytes()[..8].try_into().unwrap())
}

/// O pedido pronto para uma ação (resume o texto no argumento).
pub fn make(action: AdminAction, target: Uuid, seconds: i32, text: Option<&str>, message_id: u64) -> AdminActionSpec {
    AdminActionSpec {
        action,
        target: if has_person_target(action) { target } else { Uuid::nil() },
        duration_seconds: if needs_duration(action) { seconds } else { 0 },
        arg: if action == AdminAction::PinMessage {
            message_arg(message_id)
        } else if needs_text(action) {
            arg_of(action, text)
        } else {
            Uuid::nil()
        },
    }
}

/// O texto de uma ação vale: bate com o argumento e faz sentido neste servidor. O motivo da recusa, ou `None`.
pub fn check_text(state: &SpaceGovernanceState, spec: &AdminActionSpec, text: Option<&str>) -> Option<String> {
    if !needs_text(spec.action) {
        return text.is_some_and(|t| !t.is_empty()).then(|| "Esta ação não leva texto.".into());
    }
    let clean = clean_text(spec.action, text);
    if clean.is_empty() || arg_of(spec.action, text) != spec.arg {
        return Some(
            match spec.action {
                AdminAction::RenameServer => "Escreva o nome novo do servidor.",
                AdminAction::GiveRole => "Escolha o cargo.",
                _ => "Escolha o canal.",
            }
            .into(),
        );
    }
    if text::trim(text.unwrap_or_default()).len() > MAX_DECREE_TEXT_BYTES || clean.len() > MAX_DECREE_TEXT_BYTES {
        return Some("O texto é grande demais.".into());
    }
    if spec.action == AdminAction::GiveRole {
        match state.roles.get(&clean) {
            Some(role) if !role.is_everyone() => {
                if role.effective() & permission::GOVERNING != 0 {
                    return Some("Enquete só dá cargos sem poderes de administração.".into());
                }
            }
            _ => return Some("Esse cargo não existe mais.".into()),
        }
    }
    None
}

pub fn title(action: AdminAction) -> &'static str {
    use AdminAction::*;
    match action {
        TransferOwner => "Passar o servidor para",
        MuteVoice => "Silenciar a voz de",
        BanChat => "Proibir o chat (ver e escrever) de",
        MuteChat => "Proibir de escrever no chat",
        Kick => "Expulsar",
        VoiceTimeout => "Tirar da chamada de voz",
        Deafen => "Ensurdecer na chamada",
        SlowChat => "Modo lento no chat para",
        PinMessage => "Fixar para todos uma mensagem de",
        ClearChat => "Limpar o chat",
        LockChannel => "Travar o canal",
        RenameServer => "Renomear o servidor para",
        GiveRole => "Dar o cargo",
    }
}

/// As ações contra uma pessoa, na ordem da tela.
pub const ALL: [AdminAction; 9] = [
    AdminAction::MuteVoice,
    AdminAction::Deafen,
    AdminAction::MuteChat,
    AdminAction::SlowChat,
    AdminAction::BanChat,
    AdminAction::VoiceTimeout,
    AdminAction::GiveRole,
    AdminAction::Kick,
    AdminAction::TransferOwner,
];
pub const PER_MESSAGE: [AdminAction; 1] = [AdminAction::PinMessage];
pub const SERVER_WIDE: [AdminAction; 3] = [AdminAction::RenameServer, AdminAction::LockChannel, AdminAction::ClearChat];

/// Confere a forma do pedido.
pub fn check_shape(spec: &AdminActionSpec) -> Option<&'static str> {
    let person = has_person_target(spec.action);
    if if person { spec.target.is_nil() } else { !spec.target.is_nil() } {
        return Some(if person { "Escolha uma pessoa." } else { "Esta ação é do servidor, não de uma pessoa." });
    }
    if if has_arg(spec.action) { spec.arg.is_nil() } else { !spec.arg.is_nil() } {
        return Some("Falta dizer o que mudar.");
    }
    if needs_duration(spec.action) {
        if !(MIN_DURATION_SECONDS..=MAX_DURATION_SECONDS).contains(&spec.duration_seconds) {
            return Some("A duração tem de ficar entre 1 minuto e 24 horas.");
        }
    } else if spec.duration_seconds != 0 {
        return Some("Esta ação não tem duração.");
    }
    None
}

/// Quem abre pode abrir e o alvo vale. O motivo da recusa, ou `None`.
pub fn can_start(state: &SpaceGovernanceState, initiator: Uuid, spec: &AdminActionSpec) -> Option<&'static str> {
    if let Some(shape) = check_shape(spec) {
        return Some(shape);
    }
    if !state.has_owner() {
        return Some("Este servidor ainda não tem dono.");
    }
    if !state.can(initiator, permission::START_KICK_POLL) {
        return Some("Você não pode abrir enquetes neste servidor.");
    }
    if !can_vote(state, initiator, spec) {
        return Some("Você não pode votar nesta enquete.");
    }
    match spec.action {
        AdminAction::TransferOwner => {
            if state.is_owner(spec.target) {
                Some("Essa pessoa já é o dono.")
            } else if state.key_of(spec.target).is_none() {
                Some("Essa pessoa ainda não tem chave de assinatura neste servidor.")
            } else {
                None
            }
        }
        AdminAction::PinMessage | AdminAction::ClearChat | AdminAction::LockChannel | AdminAction::RenameServer => None,
        AdminAction::GiveRole => state.is_owner(spec.target).then_some("O dono já tem todos os cargos."),
        _ => {
            if state.is_owner(spec.target) {
                Some("O dono do servidor não pode ser alvo de enquete.")
            } else if initiator == spec.target {
                Some("Não dá para abrir uma enquete contra você mesmo.")
            } else if state.rank_of(spec.target) > state.rank_of(initiator) {
                Some("Essa pessoa está acima de você no servidor.")
            } else {
                None
            }
        }
    }
}

/// Só quem tem chave registrada nos cargos e a permissão vota (o alvo das ações contra uma pessoa, não).
pub fn can_vote(state: &SpaceGovernanceState, voter: Uuid, spec: &AdminActionSpec) -> bool {
    !(is_against_person(spec.action) && voter == spec.target) && state.key_of(voter).is_some() && state.can(voter, permission::VOTE_KICK)
}

pub fn eligible_voter_count(state: &SpaceGovernanceState, spec: &AdminActionSpec) -> i32 {
    let mut count = state.members.keys().filter(|m| !state.is_owner(**m) && can_vote(state, **m, spec)).count() as i32;
    if let Some(charter) = &state.charter
        && can_vote(state, charter.owner, spec)
    {
        count += 1;
    }
    count
}

pub fn vote_data(tag: &[u8], poll_id: Uuid, spec: &AdminActionSpec, started: i64, voter: Uuid, yes: bool) -> Vec<u8> {
    let mut data = Vec::with_capacity(8 + tag.len() + 16 + AdminActionSpec::WIRE_BYTES + 8 + 16 + 1);
    data.extend_from_slice(b"SFAPOLL1");
    data.extend_from_slice(tag);
    data.extend_from_slice(poll_id.as_bytes());
    spec.write(&mut data);
    data.extend_from_slice(&started.to_be_bytes());
    data.extend_from_slice(voter.as_bytes());
    data.push(yes as u8);
    data
}

pub fn sign_vote(signer: &SpaceSigner, tag: &[u8], poll: &AdminPoll, voter: Uuid, yes: bool) -> AdminVote {
    AdminVote { yes, signature: signer.sign(&vote_data(tag, poll.id, &poll.spec, poll.started, voter, yes)).to_vec() }
}

pub fn verify_vote(tag: &[u8], voter_key: &[u8], poll_id: Uuid, spec: &AdminActionSpec, started: i64, voter: Uuid, vote: &AdminVote) -> bool {
    vote.signature.len() == SIGNATURE_BYTES && signer::verify(voter_key, &vote_data(tag, poll_id, spec, started, voter, vote.yes), &vote.signature)
}

pub fn start_data(tag: &[u8], poll_id: Uuid, spec: &AdminActionSpec, started: i64, eligible: i32, initiator: Uuid) -> Vec<u8> {
    let mut data = Vec::with_capacity(13 + tag.len() + 16 + AdminActionSpec::WIRE_BYTES + 16 + 8 + 1);
    data.extend_from_slice(b"SFAPOLLSTART1");
    data.extend_from_slice(tag);
    data.extend_from_slice(poll_id.as_bytes());
    spec.write(&mut data);
    data.extend_from_slice(initiator.as_bytes());
    data.extend_from_slice(&started.to_be_bytes());
    data.push(eligible.clamp(0, 255) as u8);
    data
}

#[allow(clippy::too_many_arguments)]
pub fn verify_start(
    tag: &[u8],
    state: &SpaceGovernanceState,
    initiator: Uuid,
    poll_id: Uuid,
    spec: &AdminActionSpec,
    started: i64,
    eligible: i32,
    signature: &[u8],
    text: &str,
) -> bool {
    if poll_id.is_nil() || signature.len() != SIGNATURE_BYTES || can_start(state, initiator, spec).is_some() || check_text(state, spec, Some(text)).is_some() {
        return false;
    }
    if !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible) || eligible != eligible_voter_count(state, spec) {
        return false;
    }
    state.key_of(initiator).is_some_and(|key| signer::verify(key, &start_data(tag, poll_id, spec, started, eligible, initiator), signature))
}

/// A prova que acompanha a ação: os votos "sim" assinados (`None` se ainda não passou).
pub fn build_proof(poll: &AdminPoll) -> Option<Vec<u8>> {
    if !poll.passed() {
        return None;
    }
    let yes = poll.yes_votes();
    if yes.is_empty() || yes[0].0 != poll.initiator || yes.len() > MAX_PROOF_VOTES {
        return None;
    }
    let mut proof = Vec::with_capacity(PROOF_HEADER_BYTES + yes.len() * VOTE_BYTES);
    proof.extend_from_slice(b"A1");
    proof.extend_from_slice(poll.id.as_bytes());
    proof.extend_from_slice(&poll.started.to_be_bytes());
    proof.push(poll.eligible as u8);
    proof.push(yes.len() as u8);
    poll.spec.write(&mut proof);
    for (voter, vote) in &yes {
        proof.extend_from_slice(voter.as_bytes());
        proof.extend_from_slice(&vote.signature);
    }
    Some(proof)
}

/// Quem abriu a enquete (o primeiro voto da prova).
pub fn proof_author(proof: &[u8]) -> Option<Uuid> {
    (proof.len() >= PROOF_HEADER_BYTES + VOTE_BYTES && proof.starts_with(b"A1"))
        .then(|| Uuid::from_bytes(proof[PROOF_HEADER_BYTES..PROOF_HEADER_BYTES + 16].try_into().unwrap()))
}

/// O pedido que a prova diz (sem conferir mais nada).
pub fn spec_of(proof: &[u8]) -> Option<AdminActionSpec> {
    if proof.len() < PROOF_HEADER_BYTES || !proof.starts_with(b"A1") {
        return None;
    }
    AdminActionSpec::read(&proof[28..28 + AdminActionSpec::WIRE_BYTES])
}

/// A regra que todo PC usa para aceitar uma ação por enquete. Devolve o pedido quando a prova vale.
pub fn verify_proof(
    tag: &[u8],
    proof: &[u8],
    author: Uuid,
    version: i64,
    state: &SpaceGovernanceState,
    author_signed: impl Fn(&[u8]) -> bool,
) -> Option<AdminActionSpec> {
    if proof.len() < PROOF_HEADER_BYTES || !proof.starts_with(b"A1") {
        return None;
    }
    let poll_id = Uuid::from_bytes(proof[2..18].try_into().unwrap());
    let started = i64::from_be_bytes(proof[18..26].try_into().unwrap());
    let (eligible, count) = (proof[26] as i32, proof[27] as usize);
    let spec = AdminActionSpec::read(&proof[28..28 + AdminActionSpec::WIRE_BYTES])?;
    if poll_id.is_nil() || count == 0 || count > MAX_PROOF_VOTES || proof.len() != PROOF_HEADER_BYTES + count * VOTE_BYTES {
        return None;
    }
    if can_start(state, author, &spec).is_some() {
        return None;
    }
    if !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible) || eligible != eligible_voter_count(state, &spec) {
        return None;
    }
    if version < started || version.wrapping_sub(started) > SIGN_WINDOW_MS {
        return None;
    }
    let owner = state.owner().unwrap_or_default();
    let mut seen = HashSet::new();
    let mut author_key: Option<&[u8]> = None;
    let (mut points, mut owner_yes) = (0, false);
    for i in 0..count {
        let at = PROOF_HEADER_BYTES + i * VOTE_BYTES;
        let voter = Uuid::from_bytes(proof[at..at + 16].try_into().unwrap());
        if voter.is_nil() || !seen.insert(voter) || !can_vote(state, voter, &spec) {
            return None;
        }
        let key = state.key_of(voter)?;
        let vote = AdminVote { yes: true, signature: proof[at + 16..at + VOTE_BYTES].to_vec() };
        if !verify_vote(tag, key, poll_id, &spec, started, voter, &vote) || (i == 0 && voter != author) {
            return None;
        }
        if voter == author {
            author_key = Some(key);
        }
        if voter == owner {
            owner_yes = true;
        }
        points += points_of(voter, owner);
    }
    let author_key = author_key?;
    (passes(points, total_points(eligible), owner_yes, count as i32) && author_signed(author_key)).then_some(spec)
}

/// Um castigo por tempo decidido por enquete: o registro confere a prova e vale pela duração pedida (e nunca mais).
pub fn validate_decree(tag: &[u8], entry: &GovernanceEntry, state: &SpaceGovernanceState) -> bool {
    if entry.kind != GovernanceKind::Decree {
        return false;
    }
    let (Some((subject, action)), Some(decree)) = (parse_decree_key(&entry.key), read_decree(&entry.payload)) else { return false };
    if decree.action != action || matches!(action, AdminAction::TransferOwner | AdminAction::Kick) {
        return false;
    }
    let length = decree.until.wrapping_sub(entry.version);
    if length <= 0 || length > MAX_DURATION_SECONDS as i64 * 1000 + 1000 {
        return false;
    }
    let Some(spec) = verify_proof(tag, &decree.proof, entry.author, entry.version, state, |key| entry.verify_with(tag, key)) else { return false };
    if spec.action != action || spec.subject() != subject || length > decree_seconds(&spec) as i64 * 1000 + 1000 {
        return false;
    }
    check_text(state, &spec, Some(&decree.text)).is_none()
}

/// Uma expulsão por enquete de administração (a prova começa com "A1"): vale pela duração pedida.
pub fn validate_admin_kick(tag: &[u8], entry: &GovernanceEntry, sanction: &SpaceSanction, state: &SpaceGovernanceState) -> bool {
    let Some(target) = entry.target().filter(|_| entry.kind == GovernanceKind::Sanction) else { return false };
    if sanction.lifted() || sanction.is_permanent() {
        return false;
    }
    let length = sanction.until.wrapping_sub(entry.version);
    if length <= 0 {
        return false;
    }
    let Some(spec) = verify_proof(tag, &sanction.proof, entry.author, entry.version, state, |key| entry.verify_with(tag, key)) else { return false };
    spec.action == AdminAction::Kick && spec.target == target && length <= spec.duration_seconds as i64 * 1000 + 1000
}

/// As enquetes de administração em andamento num servidor (só guarda e confere).
#[derive(Default)]
pub struct AdminPollBook {
    polls: Vec<AdminPoll>,
    last_start: HashMap<Uuid, i64>,
}

impl AdminPollBook {
    pub fn all(&self) -> Vec<&AdminPoll> {
        let mut all: Vec<&AdminPoll> = self.polls.iter().collect();
        all.sort_by_key(|p| p.opened);
        all
    }

    pub fn open(&self, now: i64) -> Vec<&AdminPoll> {
        self.all().into_iter().filter(|p| p.is_open(now)).collect()
    }

    pub fn find(&self, id: Uuid) -> Option<&AdminPoll> {
        self.polls.iter().find(|p| p.id == id)
    }

    /// Registra a enquete que alguém abriu (com o voto "sim" assinado de quem abriu). O motivo da recusa no `Err`.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        state: &SpaceGovernanceState,
        tag: &[u8],
        initiator: Uuid,
        poll_id: Uuid,
        spec: AdminActionSpec,
        started: i64,
        eligible: i32,
        initiator_vote: AdminVote,
        now: i64,
        text: &str,
    ) -> Result<&AdminPoll, String> {
        if let Some(problem) = can_start(state, initiator, &spec) {
            return Err(problem.into());
        }
        if let Some(problem) = check_text(state, &spec, Some(text)) {
            return Err(problem);
        }
        if poll_id.is_nil() || !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible) || eligible != eligible_voter_count(state, &spec) {
            return Err(if eligible > MAX_ELIGIBLE_VOTERS {
                format!("Este servidor tem gente demais para enquete ({MAX_ELIGIBLE_VOTERS} no máximo).")
            } else {
                format!("Precisa de pelo menos {MIN_ELIGIBLE} pessoas que possam votar.")
            });
        }
        if (started.clamp(0, MAX_CLOCK_MS) - now).abs() > 2 * MINUTE_MS {
            return Err("O relógio de quem abriu está muito diferente do seu.".into());
        }
        let key_ok = state.key_of(initiator).is_some_and(|key| verify_vote(tag, key, poll_id, &spec, started, initiator, &initiator_vote));
        if !initiator_vote.yes || !key_ok {
            return Err("O voto de quem abriu não confere.".into());
        }
        self.polls.retain(|p| p.is_open(now) || now - p.deadline() <= 30 * MINUTE_MS);
        if self.polls.iter().any(|p| p.id == poll_id) {
            return Err("Enquete repetida.".into());
        }
        if self.polls.iter().filter(|p| p.is_open(now)).count() >= MAX_OPEN {
            return Err("Já há enquetes demais abertas. Espere uma terminar.".into());
        }
        if self.polls.iter().any(|p| p.spec == spec && p.is_open(now)) {
            return Err("Já existe uma enquete igual aberta.".into());
        }
        if self.polls.iter().any(|p| p.spec.target == spec.target && p.is_open(now) && p.spec.action == spec.action) {
            return Err("Já existe uma enquete assim para essa pessoa.".into());
        }
        if let Some(last) = self.last_start.get(&initiator)
            && now - last < COOLDOWN_MS
        {
            let wait = COOLDOWN_MS - (now - last);
            return Err(format!("Espere {} s para abrir outra enquete.", (wait + 999).div_euclid(1000)));
        }
        self.last_start.insert(initiator, now);
        let mut poll = AdminPoll::new(poll_id, spec, initiator, started, eligible, now);
        poll.owner = state.owner().unwrap_or_default();
        poll.text = if needs_text(spec.action) { text.to_string() } else { String::new() };
        poll.add(initiator, initiator_vote);
        self.polls.push(poll);
        Ok(self.polls.last().unwrap())
    }

    /// Soma um voto conferido. `false`: não valeu (repetido, fechada, sem permissão...).
    #[allow(clippy::too_many_arguments)]
    pub fn vote(&mut self, state: &SpaceGovernanceState, tag: &[u8], poll_id: Uuid, voter: Uuid, started: i64, vote: AdminVote, now: i64) -> bool {
        let Some(poll) = self.polls.iter_mut().find(|p| p.id == poll_id) else { return false };
        if !poll.is_open(now) || poll.started != started || !can_vote(state, voter, &poll.spec) {
            return false;
        }
        let Some(key) = state.key_of(voter) else { return false };
        verify_vote(tag, key, poll_id, &poll.spec, started, voter, &vote) && poll.add(voter, vote)
    }

    /// Marca a enquete como encerrada (passou e a ação foi assinada).
    pub fn resolve(&mut self, poll_id: Uuid) -> bool {
        self.polls.iter_mut().find(|p| p.id == poll_id).map(|p| p.resolved = true).is_some()
    }
}

// ───────────────────────── Enquetes de expulsão (1.6.0) ─────────────────────────

pub mod kick {
    use super::*;

    /// Um voto numa enquete de expulsão: a chave de quem votou e a assinatura.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct KickVote {
        pub yes: bool,
        pub key: Vec<u8>,
        pub signature: Vec<u8>,
    }

    pub const WINDOW_MS: i64 = 2 * MINUTE_MS;
    pub const SIGN_WINDOW_MS: i64 = 10 * MINUTE_MS;
    pub const DURATION_MS: i64 = 60 * MINUTE_MS;
    pub const MIN_ELIGIBLE: i32 = 3;
    pub const MAX_PROOF_VOTES: usize = 6;
    pub const MAX_ELIGIBLE_VOTERS: i32 = MAX_PROOF_VOTES as i32 * 2 - 1;
    pub const COOLDOWN_MS: i64 = 5 * MINUTE_MS;
    pub const MAX_POLLS: usize = 8;

    const COMPACT_KEY_BYTES: usize = PUBLIC_KEY_BYTES - 1;
    const VOTE_BYTES: usize = 16 + COMPACT_KEY_BYTES + SIGNATURE_BYTES;
    const PROOF_HEADER_BYTES: usize = 2 + 16 + 8 + 1 + 1;

    #[derive(Clone, Debug)]
    pub struct KickPoll {
        pub id: Uuid,
        pub target: Uuid,
        pub initiator: Uuid,
        pub started: i64,
        pub eligible: i32,
        pub opened: i64,
        pub resolved: bool,
        votes: HashMap<Uuid, KickVote>,
    }

    impl KickPoll {
        pub fn new(id: Uuid, target: Uuid, initiator: Uuid, started: i64, eligible: i32, opened: i64) -> Self {
            Self { id, target, initiator, started, eligible: eligible.clamp(0, 255), opened, resolved: false, votes: HashMap::new() }
        }

        pub fn required(&self) -> i32 {
            required(self.eligible)
        }

        pub fn yes(&self) -> i32 {
            self.votes.values().filter(|v| v.yes).count() as i32
        }

        pub fn no(&self) -> i32 {
            self.votes.values().filter(|v| !v.yes).count() as i32
        }

        pub fn passed(&self) -> bool {
            self.yes() >= self.required()
        }

        pub fn is_open(&self, now: i64) -> bool {
            !self.resolved && now - self.opened < WINDOW_MS
        }

        pub fn has_voted(&self, voter: Uuid) -> bool {
            self.votes.contains_key(&voter)
        }

        pub fn vote_of(&self, voter: Uuid) -> Option<&KickVote> {
            self.votes.get(&voter)
        }

        pub(crate) fn add(&mut self, voter: Uuid, vote: KickVote) -> bool {
            if self.votes.contains_key(&voter) {
                return false;
            }
            self.votes.insert(voter, vote);
            true
        }

        /// Os votos "sim" (quem abriu primeiro, depois pelo id).
        pub fn yes_votes(&self) -> Vec<(Uuid, KickVote)> {
            let mut yes: Vec<(Uuid, KickVote)> = self.votes.iter().filter(|(_, v)| v.yes).map(|(k, v)| (*k, v.clone())).collect();
            yes.sort_by_key(|(voter, _)| (*voter != self.initiator, *voter));
            yes
        }
    }

    /// Maioria absoluta (no mínimo 2); eleitorado maior que a prova comporta nunca passa.
    pub fn required(eligible: i32) -> i32 {
        if eligible > MAX_ELIGIBLE_VOTERS { i32::MAX } else { (eligible / 2 + 1).max(2) }
    }

    pub fn vote_data(tag: &[u8], poll_id: Uuid, target: Uuid, started: i64, voter: Uuid, yes: bool) -> Vec<u8> {
        let mut data = Vec::with_capacity(7 + tag.len() + 16 + 16 + 8 + 16 + 1);
        data.extend_from_slice(b"SFPOLL1");
        data.extend_from_slice(tag);
        data.extend_from_slice(poll_id.as_bytes());
        data.extend_from_slice(target.as_bytes());
        data.extend_from_slice(&started.to_be_bytes());
        data.extend_from_slice(voter.as_bytes());
        data.push(yes as u8);
        data
    }

    pub fn sign_vote(signer: &SpaceSigner, tag: &[u8], poll: &KickPoll, voter: Uuid, yes: bool) -> KickVote {
        KickVote { yes, key: signer.public_key().to_vec(), signature: signer.sign(&vote_data(tag, poll.id, poll.target, poll.started, voter, yes)).to_vec() }
    }

    pub fn verify_vote(tag: &[u8], poll: &KickPoll, voter: Uuid, vote: &KickVote) -> bool {
        signer::verify(&vote.key, &vote_data(tag, poll.id, poll.target, poll.started, voter, vote.yes), &vote.signature)
    }

    pub fn start_data(tag: &[u8], poll_id: Uuid, target: Uuid, started: i64, eligible: i32, initiator: Uuid) -> Vec<u8> {
        let mut data = Vec::with_capacity(12 + tag.len() + 16 + 16 + 16 + 8 + 1);
        data.extend_from_slice(b"SFPOLLSTART1");
        data.extend_from_slice(tag);
        data.extend_from_slice(poll_id.as_bytes());
        data.extend_from_slice(target.as_bytes());
        data.extend_from_slice(initiator.as_bytes());
        data.extend_from_slice(&started.to_be_bytes());
        data.push(eligible.clamp(0, 255) as u8);
        data
    }

    /// Confere a abertura assinada (os campos do `PollStartNotice`).
    #[allow(clippy::too_many_arguments)]
    pub fn verify_start(
        tag: &[u8],
        state: &SpaceGovernanceState,
        initiator: Uuid,
        poll_id: Uuid,
        target: Uuid,
        started: i64,
        eligible: i32,
        signature: &[u8],
    ) -> bool {
        if poll_id.is_nil()
            || target.is_nil()
            || signature.len() != SIGNATURE_BYTES
            || !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible)
            || eligible != eligible_voter_count(state, target)
            || !can_start(state, initiator, target)
        {
            return false;
        }
        state.key_of(initiator).is_some_and(|key| signer::verify(key, &start_data(tag, poll_id, target, started, eligible, initiator), signature))
    }

    pub fn eligible_voter_count(state: &SpaceGovernanceState, target: Uuid) -> i32 {
        let mut count = state.members.keys().filter(|m| can_vote(state, **m, target)).count() as i32;
        if let Some(charter) = &state.charter
            && can_vote(state, charter.owner, target)
        {
            count += 1;
        }
        count
    }

    pub fn can_start(state: &SpaceGovernanceState, initiator: Uuid, target: Uuid) -> bool {
        initiator != target
            && !state.is_owner(target)
            && state.can(initiator, permission::START_KICK_POLL)
            && state.rank_of(target) <= state.rank_of(initiator)
            && can_vote(state, initiator, target)
    }

    pub fn can_vote(state: &SpaceGovernanceState, voter: Uuid, target: Uuid) -> bool {
        voter != target && state.key_of(voter).is_some() && state.can(voter, permission::VOTE_KICK)
    }

    pub fn build_proof(poll: &KickPoll) -> Option<Vec<u8>> {
        let yes = poll.yes_votes();
        if (yes.len() as i64) < poll.required() as i64 || yes.is_empty() || yes[0].0 != poll.initiator {
            return None;
        }
        let count = yes.len().min(MAX_PROOF_VOTES);
        let mut proof = Vec::with_capacity(PROOF_HEADER_BYTES + count * VOTE_BYTES);
        proof.extend_from_slice(b"P1");
        proof.extend_from_slice(poll.id.as_bytes());
        proof.extend_from_slice(&poll.started.to_be_bytes());
        proof.push(poll.eligible as u8);
        proof.push(count as u8);
        for (voter, vote) in &yes[..count] {
            proof.extend_from_slice(voter.as_bytes());
            proof.extend_from_slice(&vote.key[1..]);
            proof.extend_from_slice(&vote.signature);
        }
        Some(proof)
    }

    /// Monta e assina a expulsão por enquete (`None` se a enquete não passou).
    pub fn build_entry(tag: &[u8], signer: &SpaceSigner, poll: &KickPoll, now: i64) -> Option<GovernanceEntry> {
        let proof = build_proof(poll)?;
        let version = now.max(poll.started);
        let payload = sanction_payload(&SpaceSanction { until: version + DURATION_MS, reason: "Enquete de expulsão".into(), proof });
        Some(GovernanceEntry::create(tag, signer, GovernanceKind::Sanction, &poll.target.simple().to_string(), version, poll.initiator, payload))
    }

    /// A regra que todo PC usa para aceitar uma expulsão por enquete (a da 1.6.0 e a das enquetes de administração).
    pub fn validate(tag: &[u8], entry: &GovernanceEntry, sanction: &SpaceSanction, state: &SpaceGovernanceState) -> bool {
        let Some(target) = entry.target().filter(|_| entry.kind == GovernanceKind::Sanction) else { return false };
        if sanction.proof.first() == Some(&b'A') {
            return validate_admin_kick(tag, entry, sanction, state);
        }
        if sanction.lifted() || sanction.is_permanent() || state.is_owner(target) || entry.author == target {
            return false;
        }
        let length = sanction.until.wrapping_sub(entry.version);
        if length <= 0 || length > DURATION_MS + 1000 {
            return false;
        }
        let proof = &sanction.proof;
        if proof.len() < PROOF_HEADER_BYTES || !proof.starts_with(b"P1") {
            return false;
        }
        let poll_id = Uuid::from_bytes(proof[2..18].try_into().unwrap());
        let started = i64::from_be_bytes(proof[18..26].try_into().unwrap());
        let (eligible, count) = (proof[26] as i32, proof[27] as usize);
        if poll_id.is_nil() || count == 0 || count > MAX_PROOF_VOTES || proof.len() != PROOF_HEADER_BYTES + count * VOTE_BYTES {
            return false;
        }
        if !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible) || eligible != eligible_voter_count(state, target) || (count as i32) < required(eligible) {
            return false;
        }
        if entry.version < started || entry.version.wrapping_sub(started) > SIGN_WINDOW_MS {
            return false;
        }
        let fake = KickPoll::new(poll_id, target, entry.author, started, eligible, 0);
        let mut seen = HashSet::new();
        let mut author_key = None;
        for i in 0..count {
            let at = PROOF_HEADER_BYTES + i * VOTE_BYTES;
            let voter = Uuid::from_bytes(proof[at..at + 16].try_into().unwrap());
            let mut key = vec![0x04];
            key.extend_from_slice(&proof[at + 16..at + 16 + COMPACT_KEY_BYTES]);
            let vote = KickVote { yes: true, key, signature: proof[at + 16 + COMPACT_KEY_BYTES..at + VOTE_BYTES].to_vec() };
            if voter.is_nil() || !seen.insert(voter) || !can_vote(state, voter, target) || !signer::is_valid_public_key(&vote.key) {
                return false;
            }
            // Voto sem chave registrada para esse id não vale (impede inventar pessoas e chaves).
            if state.key_of(voter) != Some(&vote.key[..]) || !verify_vote(tag, &fake, voter, &vote) {
                return false;
            }
            if voter == entry.author {
                author_key = Some(vote.key);
            }
        }
        author_key.is_some_and(|key| can_start(state, entry.author, target) && entry.verify_with(tag, &key))
    }

    /// As enquetes de expulsão em andamento num servidor (só guarda e confere).
    #[derive(Default)]
    pub struct KickPollBook {
        polls: Vec<KickPoll>,
        last_start: HashMap<Uuid, i64>,
    }

    impl KickPollBook {
        /// As abertas e as que acabaram há pouco, da mais antiga para a mais nova.
        pub fn all(&self) -> Vec<&KickPoll> {
            let mut all: Vec<&KickPoll> = self.polls.iter().collect();
            all.sort_by_key(|p| p.opened);
            all
        }

        pub fn open(&self, now: i64) -> Vec<&KickPoll> {
            let mut open: Vec<&KickPoll> = self.polls.iter().filter(|p| p.is_open(now)).collect();
            open.sort_by_key(|p| p.opened);
            open
        }

        pub fn find(&self, id: Uuid) -> Option<&KickPoll> {
            self.polls.iter().find(|p| p.id == id)
        }

        /// Registra a enquete que alguém abriu. `None`: não vale.
        #[allow(clippy::too_many_arguments)]
        pub fn start(&mut self, state: &SpaceGovernanceState, initiator: Uuid, poll_id: Uuid, target: Uuid, started: i64, eligible: i32, now: i64) -> Option<&KickPoll> {
            if !can_start(state, initiator, target)
                || !(MIN_ELIGIBLE..=MAX_ELIGIBLE_VOTERS).contains(&eligible)
                || eligible != eligible_voter_count(state, target)
                || poll_id.is_nil()
            {
                return None;
            }
            if (started.clamp(0, MAX_CLOCK_MS) - now).abs() > 2 * MINUTE_MS {
                return None;
            }
            self.polls.retain(|p| p.is_open(now) || now - p.opened <= 30 * MINUTE_MS);
            if self.polls.iter().any(|p| p.id == poll_id) || self.polls.len() >= MAX_POLLS {
                return None;
            }
            if self.polls.iter().any(|p| p.target == target && p.is_open(now)) {
                return None;
            }
            if self.last_start.get(&initiator).is_some_and(|last| now - last < COOLDOWN_MS) {
                return None;
            }
            self.last_start.insert(initiator, now);
            self.polls.push(KickPoll::new(poll_id, target, initiator, started, eligible, now));
            self.polls.last()
        }

        #[allow(clippy::too_many_arguments)]
        pub fn vote(
            &mut self,
            state: &SpaceGovernanceState,
            tag: &[u8],
            poll_id: Uuid,
            voter: Uuid,
            started: i64,
            yes: bool,
            key: &[u8],
            signature: &[u8],
            now: i64,
        ) -> bool {
            let Some(poll) = self.polls.iter_mut().find(|p| p.id == poll_id) else { return false };
            if !poll.is_open(now) || poll.started != started || !can_vote(state, voter, poll.target) {
                return false;
            }
            if !signer::is_valid_public_key(key) || state.key_of(voter) != Some(key) {
                return false;
            }
            let vote = KickVote { yes, key: key.to_vec(), signature: signature.to_vec() };
            verify_vote(tag, poll, voter, &vote) && poll.add(voter, vote)
        }

        pub fn resolve(&mut self, poll_id: Uuid) -> bool {
            self.polls.iter_mut().find(|p| p.id == poll_id).map(|p| p.resolved = true).is_some()
        }
    }
}
