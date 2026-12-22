//! As regras da governança (1.6.0): o estado de um servidor calculado dos registros assinados (quem é o dono, os cargos,
//! quem tem qual cargo, expulsões, perfil, emojis e castigos por enquete) e quem pode o quê. Porta de
//! `SpaceGovernanceState` e `SpaceGovernance` em `SpaceGovernance.cs`.
//!
//! Diferenças do C#: as horas são ms desde 1970; não há lock nem eventos (quem usa guarda num `Mutex` e avisa a tela
//! pelo retorno das funções); os registros e certidões guardados vão em bytes (o base64 do "servers.json" é da camada
//! que grava o arquivo).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use screenflow_security::b64;
use screenflow_security::signer::{self, SpaceSigner, PUBLIC_KEY_BYTES};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::admin::AdminAction;
use crate::blob::{self, RoomBlobRef};
use crate::channels;
use crate::governance::*;
use crate::polls::{self, AdminPoll};

/// Até quanto tempo uma expulsão é só "expulsar" (mais que isso é banimento).
pub const KICK_MAXIMUM_MS: i64 = 24 * 3600 * 1000;
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_AUTHORS_PER_KEY: usize = 6;
pub const MAX_ROLES: usize = 64;
pub const MAX_CLOCK_SKEW_MS: i64 = 10 * 60 * 1000;
pub const MAX_WAITING: usize = 256;

// ───────────────────────── Estado ─────────────────────────

/// Como o servidor está agora (o resultado dos registros). Não muda: cada mudança gera um novo.
#[derive(Clone, Debug)]
pub struct SpaceGovernanceState {
    pub charter: Option<SpaceCharter>,
    /// Os cargos que existem (com o "@todos"), pelo id.
    pub roles: HashMap<String, SpaceRole>,
    /// Quem tem cargos (e a chave que quem deu o cargo disse ser da pessoa).
    pub members: HashMap<Uuid, MemberGrant>,
    /// A última expulsão ou banimento de cada pessoa (inclusive as desfeitas e as que já acabaram).
    pub sanctions: HashMap<Uuid, SpaceSanction>,
    pub profile: Option<SpaceProfile>,
    /// Os emojis do servidor, pelo número do lugar.
    pub emojis: BTreeMap<i32, SpaceEmoji>,
    /// Os castigos decididos em enquete (o último de cada pessoa e ação), com a versão do registro.
    pub decrees: HashMap<(Uuid, AdminAction), (SpaceDecree, i64)>,
    pub everyone: SpaceRole,
}

impl SpaceGovernanceState {
    fn new(
        charter: Option<SpaceCharter>,
        roles: HashMap<String, SpaceRole>,
        members: HashMap<Uuid, MemberGrant>,
        sanctions: HashMap<Uuid, SpaceSanction>,
        profile: Option<SpaceProfile>,
        emojis: BTreeMap<i32, SpaceEmoji>,
        decrees: HashMap<(Uuid, AdminAction), (SpaceDecree, i64)>,
    ) -> Self {
        let everyone = roles.get(EVERYONE_ROLE_ID).cloned().unwrap_or_else(|| SpaceRole::everyone(permission::EVERYONE_DEFAULT));
        Self { charter, roles, members, sanctions, profile, emojis, decrees, everyone }
    }

    /// Sem dono ainda: todo mundo tem o "@todos" padrão e ninguém manda.
    pub fn unowned() -> Self {
        let roles = HashMap::from([(EVERYONE_ROLE_ID.to_string(), SpaceRole::everyone(permission::EVERYONE_DEFAULT))]);
        Self::new(None, roles, HashMap::new(), HashMap::new(), None, BTreeMap::new(), HashMap::new())
    }

    /// Só para a demonstração e as capturas de tela: um dono e cargos sem assinatura nenhuma.
    pub fn preview(owner: Uuid, roles: &[SpaceRole], members: &HashMap<Uuid, Vec<String>>) -> Self {
        let mut by_id = HashMap::from([(EVERYONE_ROLE_ID.to_string(), SpaceRole::everyone(permission::EVERYONE_DEFAULT))]);
        for role in roles {
            by_id.insert(role.id.clone(), role.clone());
        }
        let grants = members.iter().map(|(id, roles)| (*id, MemberGrant { key: Vec::new(), roles: roles.clone() })).collect();
        let charter = SpaceCharter { owner, owner_key: Vec::new(), created: 0, epoch: 0, signature: Vec::new(), proof: Vec::new() };
        Self::new(Some(charter), by_id, grants, HashMap::new(), None, BTreeMap::new(), HashMap::new())
    }

    pub fn owner(&self) -> Option<Uuid> {
        self.charter.as_ref().map(|c| c.owner)
    }

    pub fn owner_key(&self) -> Option<&[u8]> {
        self.charter.as_ref().map(|c| &c.owner_key[..])
    }

    pub fn has_owner(&self) -> bool {
        self.charter.is_some()
    }

    fn decree(&self, subject: Uuid, action: AdminAction) -> Option<&(SpaceDecree, i64)> {
        self.decrees.get(&(subject, action))
    }

    /// A pessoa está sob este castigo agora (o dono nunca).
    pub fn is_under(&self, member: Uuid, action: AdminAction, now: i64) -> bool {
        !self.is_owner(member) && self.decree(member, action).is_some_and(|(d, _)| d.active_at(now))
    }

    pub fn is_voice_muted(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::MuteVoice, now) || self.is_under(member, AdminAction::VoiceTimeout, now)
    }

    pub fn is_voice_banned(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::VoiceTimeout, now)
    }

    pub fn is_chat_muted(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::MuteChat, now) || self.is_under(member, AdminAction::BanChat, now)
    }

    pub fn is_deafened(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::Deafen, now)
    }

    pub fn is_chat_slowed(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::SlowChat, now)
    }

    pub fn is_chat_banned(&self, member: Uuid, now: i64) -> bool {
        self.is_under(member, AdminAction::BanChat, now)
    }

    /// O canal de texto está travado por enquete.
    pub fn is_channel_locked(&self, channel: Option<&str>, now: i64) -> bool {
        let arg = polls::arg_of(AdminAction::LockChannel, Some(channel.unwrap_or(channels::DEFAULT_TEXT_NAME)));
        self.decree(arg, AdminAction::LockChannel).is_some_and(|(d, _)| d.active_at(now))
    }

    /// Quando uma enquete limpou o canal pela última vez (ms), ou `None`.
    pub fn channel_cleared_at(&self, channel: Option<&str>) -> Option<i64> {
        let arg = polls::arg_of(AdminAction::ClearChat, Some(channel.unwrap_or(channels::DEFAULT_TEXT_NAME)));
        self.decree(arg, AdminAction::ClearChat).map(|(_, version)| *version)
    }

    /// As mensagens fixadas para todo mundo por enquete: autor, número e até quando (na ordem de quem fixou primeiro).
    pub fn pinned_messages(&self, now: i64) -> Vec<(Uuid, u64, i64)> {
        let mut pinned: Vec<(i64, Uuid, u64, i64)> = self
            .decrees
            .iter()
            .filter(|((_, action), (d, _))| *action == AdminAction::PinMessage && d.active_at(now))
            .filter_map(|(_, (d, version))| polls::spec_of(&d.proof).map(|spec| (*version, spec.target, polls::message_id_of(spec.arg), d.until)))
            .collect();
        pinned.sort();
        pinned.into_iter().map(|(_, author, id, until)| (author, id, until)).collect()
    }

    pub fn is_message_pinned(&self, author: Uuid, message_id: u64, now: i64) -> bool {
        let spec = crate::admin::AdminActionSpec { action: AdminAction::PinMessage, target: author, duration_seconds: 0, arg: polls::message_arg(message_id) };
        self.decree(spec.subject(), AdminAction::PinMessage).is_some_and(|(d, _)| d.active_at(now))
    }

    /// O emoji do servidor com este nome (sem os dois pontos).
    pub fn emoji_named(&self, name: Option<&str>) -> Option<&SpaceEmoji> {
        let name = name.filter(|n| !n.is_empty())?;
        let clean = clean_emoji_name(Some(name));
        if clean.is_empty() {
            return None;
        }
        self.emojis.values().find(|e| e.name == clean)
    }

    /// Os cargos do mais alto para o mais baixo (o "@todos" por último).
    pub fn ordered_roles(&self) -> Vec<&SpaceRole> {
        let mut roles: Vec<&SpaceRole> = self.roles.values().collect();
        roles.sort_by(|a, b| {
            b.position.cmp(&a.position).then_with(|| crate::culture::compare_ignore_case(&a.name, &b.name)).then_with(|| a.id.cmp(&b.id))
        });
        roles
    }

    pub fn is_owner(&self, member: Uuid) -> bool {
        self.charter.as_ref().is_some_and(|c| c.owner == member)
    }

    /// Os cargos de uma pessoa (sem o "@todos"), do mais alto para o mais baixo.
    pub fn roles_of(&self, member: Uuid) -> Vec<&SpaceRole> {
        let Some(grant) = self.members.get(&member) else { return Vec::new() };
        let mut roles: Vec<&SpaceRole> = grant.roles.iter().filter_map(|id| self.roles.get(id)).collect();
        roles.sort_by_key(|r| std::cmp::Reverse(r.position));
        roles
    }

    pub fn role_ids_of(&self, member: Uuid) -> Vec<String> {
        self.members.get(&member).map(|g| g.roles.iter().filter(|id| self.roles.contains_key(*id)).cloned().collect()).unwrap_or_default()
    }

    /// O dono pode tudo; os outros, o "@todos" mais os cargos dela.
    pub fn permissions_of(&self, member: Uuid) -> u64 {
        if self.is_owner(member) {
            return permission::ALL;
        }
        let permissions = self.roles_of(member).iter().fold(self.everyone.permissions, |p, r| p | r.permissions);
        permission::expand(permissions)
    }

    pub fn can(&self, member: Uuid, permission: u64) -> bool {
        self.permissions_of(member) & permission == permission
    }

    /// O dono acima de todos; os outros, o cargo mais alto (0 sem cargo).
    pub fn rank_of(&self, member: Uuid) -> i32 {
        if self.is_owner(member) {
            return i32::MAX;
        }
        self.roles_of(member).iter().map(|r| r.position).fold(0, i32::max)
    }

    /// `actor` pode usar a permissão contra `target`: tem a permissão, está acima e não é ele mesmo.
    pub fn can_act_on(&self, actor: Uuid, target: Uuid, permission: u64) -> bool {
        actor != target && !self.is_owner(target) && self.can(actor, permission) && self.rank_of(actor) > self.rank_of(target)
    }

    /// A chave com que se confere o que a pessoa assina com o poder de um cargo.
    pub fn key_of(&self, member: Uuid) -> Option<&[u8]> {
        if let Some(charter) = &self.charter
            && charter.owner == member
        {
            return Some(&charter.owner_key);
        }
        self.members.get(&member).filter(|g| g.key.len() == PUBLIC_KEY_BYTES).map(|g| &g.key[..])
    }

    /// A expulsão ou o banimento em vigor (o dono nunca).
    pub fn active_sanction(&self, member: Uuid, now: i64) -> Option<&SpaceSanction> {
        if self.is_owner(member) {
            return None;
        }
        self.sanctions.get(&member).filter(|s| s.active_at(now))
    }

    pub fn is_excluded(&self, member: Uuid, now: i64) -> bool {
        self.active_sanction(member, now).is_some()
    }

    /// A cor do nome da pessoa (a do cargo mais alto com cor).
    pub fn color_of(&self, member: Uuid) -> Option<i32> {
        self.roles_of(member).into_iter().find(|r| r.color != 0).map(|r| r.color)
    }

    /// (1.7.0) Pode falar no Palco: sem cargos (sala da rede, servidor sem dono) todo mundo pode.
    pub fn can_speak_on_stage(rules: Option<&Self>, member: Uuid) -> bool {
        match rules {
            Some(rules) if rules.charter.is_some() => rules.is_owner(member) || rules.can(member, crate::stage::STAGE_SPEAK_PERMISSION),
            _ => true,
        }
    }
}

// ───────────────────────── Motor ─────────────────────────

/// Um texto guardado em base64, aberto como o `Convert.FromBase64String` do .NET (espaços e quebras no meio valem).
fn decode_stored(text: &str) -> Option<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
    if compact.is_empty() || !compact.len().is_multiple_of(4) {
        return None;
    }
    b64::decode(&compact)
}

/// O que fica guardado de um servidor: cada certidão e registro em base64, como o arquivo guarda (um texto que não abre
/// é ignorado ao montar o motor, mas continua no arquivo, como na versão em C#).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceGovernanceData {
    pub charters: Vec<String>,
    pub entries: Vec<String>,
    pub expected_owner: Option<String>,
    pub auto_claim: bool,
}

/// O resultado de juntar uma corrente de certidões.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharterMerge {
    Unchanged,
    Changed,
    /// Chegou a certidão de outro dono (recusada): a tela pode perguntar à pessoa.
    Conflict(Vec<SpaceCharter>),
}

/// Confere uma expulsão por enquete (veja `polls::kick::validate`).
pub type PollProofValidator = Box<dyn Fn(&GovernanceEntry, &SpaceSanction, &SpaceGovernanceState) -> bool + Send + Sync>;

type Slot = (GovernanceKind, String);

/// Os cargos e o dono de um servidor, iguais em todos os PCs dele, sem servidor central.
pub struct SpaceGovernance {
    tag: Vec<u8>,
    charters: Vec<SpaceCharter>,
    entries: HashMap<Slot, HashMap<Uuid, GovernanceEntry>>,
    verified: HashMap<String, Vec<u8>>,
    conflicts_seen: HashSet<String>,
    waiting: Vec<GovernanceEntry>,
    count: usize,
    state: SpaceGovernanceState,
    conflict: Option<Vec<SpaceCharter>>,
    /// Quem o convite disse ser o dono: certidões de outra pessoa são recusadas.
    pub expected_owner: Option<SpaceOwnerHint>,
    /// Criado neste PC e ainda sem dono: o app reivindica sozinho se ninguém aparecer com uma certidão.
    pub auto_claim: bool,
    /// Confere expulsões por enquete; `None`: não valem.
    pub poll_proof_validator: Option<PollProofValidator>,
}

fn compare(a: &GovernanceEntry, b: &GovernanceEntry) -> Ordering {
    a.version.cmp(&b.version).then_with(|| a.author.cmp(&b.author)).then_with(|| a.id().cmp(&b.id()))
}

fn has(permissions: u64, flag: u64) -> bool {
    permissions & flag == flag
}

impl SpaceGovernance {
    pub const MAX_CHARTER_CHAIN: usize = MAX_CHARTER_CHAIN;

    /// `tag` é a etiqueta do servidor (8 bytes). `None` se o tamanho estiver errado. A regra das enquetes passada aqui já
    /// vale para o que foi guardado (no app em C# ela entra depois de abrir, e o estado aberto só a usa na próxima mudança).
    pub fn new(tag: &[u8], data: Option<&SpaceGovernanceData>, poll_proof_validator: Option<PollProofValidator>) -> Option<Self> {
        if tag.len() != crate::private_room::TAG_BYTES {
            return None;
        }
        let mut this = Self {
            tag: tag.to_vec(),
            charters: Vec::new(),
            entries: HashMap::new(),
            verified: HashMap::new(),
            conflicts_seen: HashSet::new(),
            waiting: Vec::new(),
            count: 0,
            state: SpaceGovernanceState::unowned(),
            conflict: None,
            expected_owner: None,
            auto_claim: false,
            poll_proof_validator,
        };
        let Some(data) = data else { return Some(this) };
        this.expected_owner = SpaceOwnerHint::parse(data.expected_owner.as_deref());
        this.auto_claim = data.auto_claim;
        let chain: Vec<SpaceCharter> = data.charters.iter().filter_map(|t| decode_stored(t)).filter_map(|b| SpaceCharter::read(&b)).collect();
        let plain_count = chain.iter().take_while(|c| c.proof.is_empty()).count();
        let plain = &chain[..plain_count];
        let mut rest = chain[plain_count..].to_vec();
        if SpaceCharter::is_valid_chain(&this.tag, plain) && this.expected_owner.as_ref().is_none_or(|h| h.matches(&chain[0])) {
            this.charters.extend_from_slice(plain);
        } else {
            rest.clear();
        }
        this.recompute();
        for entry in data.entries.iter().filter_map(|t| decode_stored(t)).filter_map(|b| GovernanceEntry::from_bytes(&b)) {
            this.store(entry);
        }
        this.recompute();
        for next in rest {
            if !this.try_extend(next) {
                break;
            }
        }
        Some(this)
    }

    pub fn tag(&self) -> &[u8] {
        &self.tag
    }

    pub fn state(&self) -> &SpaceGovernanceState {
        &self.state
    }

    pub fn charters(&self) -> &[SpaceCharter] {
        &self.charters
    }

    pub fn charter(&self) -> Option<&SpaceCharter> {
        self.charters.last()
    }

    pub fn conflict(&self) -> Option<&[SpaceCharter]> {
        self.conflict.as_deref()
    }

    /// Todos os registros guardados (para mandar a quem chega e guardar no disco).
    pub fn entries(&self) -> Vec<GovernanceEntry> {
        let mut all: Vec<GovernanceEntry> = self.entries.values().flat_map(|g| g.values().cloned()).collect();
        all.sort_by(|a, b| a.version.cmp(&b.version).then_with(|| a.id().cmp(&b.id())));
        all
    }

    // ───────────── Dono ─────────────

    /// Junta uma corrente de certidões que chegou.
    pub fn merge_charters(&mut self, chain: &[SpaceCharter], now: i64) -> CharterMerge {
        if !SpaceCharter::is_valid_chain(&self.tag, chain) || self.expected_owner.as_ref().is_some_and(|h| !h.matches(&chain[0])) {
            return CharterMerge::Unchanged;
        }
        if self.charters.is_empty() {
            self.charters.extend_from_slice(chain);
            self.auto_claim = false;
            self.recompute();
        } else if chain[0] == self.charters[0] {
            if chain.len() <= self.charters.len() || chain.iter().zip(&self.charters).any(|(a, b)| a != b) {
                return CharterMerge::Unchanged;
            }
            self.charters = chain.to_vec();
            self.recompute();
        } else {
            let id = crate::text::hex(&Sha256::digest(chain[0].to_bytes())).to_uppercase();
            if !self.conflicts_seen.insert(id) {
                return CharterMerge::Unchanged;
            }
            self.conflict = Some(chain.to_vec());
            return CharterMerge::Conflict(chain.to_vec());
        }
        // Os registros que chegaram antes da certidão agora podem ser conferidos.
        if !self.waiting.is_empty() {
            self.merge(Vec::new(), now);
        }
        CharterMerge::Changed
    }

    /// A pessoa escolheu a outra certidão: passa a valer no lugar da fixada.
    pub fn accept_conflict(&mut self) -> bool {
        let Some(chain) = self.conflict.clone() else { return false };
        if self.expected_owner.as_ref().is_some_and(|h| !h.matches(&chain[0])) {
            return false;
        }
        self.charters = chain;
        self.conflict = None;
        self.recompute();
        true
    }

    pub fn dismiss_conflict(&mut self) {
        self.conflict = None;
    }

    /// (1.8.3) Uma geração da corrente que chegou sozinha. `true` quando entrou.
    pub fn merge_charter_step(&mut self, next: SpaceCharter, now: i64) -> bool {
        if !self.try_extend(next) {
            return false;
        }
        if !self.waiting.is_empty() {
            self.merge(Vec::new(), now);
        }
        true
    }

    fn try_extend(&mut self, next: SpaceCharter) -> bool {
        if self.charters.is_empty() || self.charters.len() >= MAX_CHARTER_CHAIN {
            return false;
        }
        let previous = self.charters.last().unwrap();
        if next.epoch != previous.epoch.wrapping_add(1) || next.created <= previous.created || next.owner.is_nil() || !signer::is_valid_public_key(&next.owner_key) {
            return false;
        }
        if next.proof.is_empty() {
            let data = SpaceCharter::signed_data(&self.tag, next.owner, &next.owner_key, next.created, next.epoch, &[]);
            if !signer::verify(&previous.owner_key, &data, &next.signature) {
                return false;
            }
        } else {
            let Some(author) = polls::proof_author(&next.proof) else { return false };
            let data = SpaceCharter::signed_data(&self.tag, next.owner, &next.owner_key, next.created, next.epoch, &next.proof);
            let Some(spec) = polls::verify_proof(&self.tag, &next.proof, author, next.created, &self.state, |key| signer::verify(key, &data, &next.signature)) else {
                return false;
            };
            if spec.action != AdminAction::TransferOwner || spec.target != next.owner || self.state.key_of(next.owner) != Some(&next.owner_key[..]) {
                return false;
            }
        }
        self.charters.push(next);
        self.recompute();
        true
    }

    /// (1.8.3) Passa o servidor para a pessoa escolhida numa enquete que passou.
    pub fn transfer_by_poll(&mut self, signer: &SpaceSigner, me: Uuid, poll: &AdminPoll, now: i64) -> Result<SpaceCharter, String> {
        if poll.initiator != me || poll.spec.action != AdminAction::TransferOwner {
            return Err("Só quem abriu a enquete de troca de dono assina o resultado.".into());
        }
        let Some(proof) = polls::build_proof(poll) else { return Err("A enquete ainda não passou.".into()) };
        if self.charters.is_empty() {
            return Err("Este servidor ainda não tem dono.".into());
        }
        if self.charters.len() >= MAX_CHARTER_CHAIN {
            return Err("Este servidor já foi transferido vezes demais.".into());
        }
        if self.state.key_of(me) != Some(&signer.public_key()[..]) {
            return Err("Você não pode assinar isto neste servidor.".into());
        }
        let Some(new_key) = self.state.key_of(poll.spec.target).map(|k| k.to_vec()) else {
            return Err("Essa pessoa ainda não tem chave de assinatura neste servidor.".into());
        };
        let next = SpaceCharter::transfer_by_proof(&self.tag, self.charters.last().unwrap(), signer, poll.spec.target, new_key, proof, now, poll.started);
        if !self.try_extend(next.clone()) {
            return Err("A prova da enquete não foi aceita.".into());
        }
        Ok(next)
    }

    /// Este PC vira o dono (só se o servidor ainda não tem).
    pub fn claim(&mut self, signer: &SpaceSigner, me: Uuid, now: i64) -> Result<SpaceCharter, String> {
        if !self.charters.is_empty() {
            return Err("Este servidor já tem dono.".into());
        }
        let charter = SpaceCharter::create(&self.tag, signer, me, now);
        if self.expected_owner.as_ref().is_some_and(|h| !h.matches(&charter)) {
            return Err("O convite diz que o dono deste servidor é outra pessoa.".into());
        }
        self.charters.push(charter.clone());
        self.auto_claim = false;
        self.recompute();
        Ok(charter)
    }

    /// O dono passa o servidor para outra pessoa (que precisa ter chave de assinatura).
    pub fn transfer(&mut self, signer: &SpaceSigner, me: Uuid, new_owner: Uuid, new_owner_key: &[u8], now: i64) -> Result<SpaceCharter, String> {
        let Some(last) = self.charters.last().filter(|c| c.owner == me && c.owner_key[..] == signer.public_key()[..]) else {
            return Err("Só o dono pode transferir o servidor.".into());
        };
        if new_owner.is_nil() || new_owner == me || !signer::is_valid_public_key(new_owner_key) {
            return Err("Essa pessoa ainda não pode receber o servidor (ela precisa estar com o ScreenFlow 1.6.0 aberto no servidor).".into());
        }
        if self.charters.len() >= MAX_CHARTER_CHAIN {
            return Err("Este servidor já foi transferido vezes demais.".into());
        }
        let next = SpaceCharter::transfer(&self.tag, last, signer, new_owner, new_owner_key.to_vec(), now);
        self.charters.push(next.clone());
        self.recompute();
        Ok(next)
    }

    // ───────────── Registros ─────────────

    /// Junta registros que chegaram (só o que tem assinatura de quem hoje pode mandar). Devolve quantos entraram.
    pub fn merge(&mut self, entries: Vec<GovernanceEntry>, now: i64) -> usize {
        let mut accepted = 0;
        let mut seen = HashSet::new();
        let mut pending: Vec<GovernanceEntry> = entries.into_iter().chain(std::mem::take(&mut self.waiting)).filter(|e| seen.insert(e.id())).collect();
        // Em várias voltas: um registro do dono que dá um cargo deixa entrar, na volta seguinte, o que essa pessoa assinou.
        while !pending.is_empty() {
            let mut round = 0;
            for i in (0..pending.len()).rev() {
                if !self.acceptable(&pending[i], now) {
                    continue;
                }
                let entry = pending.remove(i);
                if self.store(entry) {
                    round += 1;
                }
            }
            if round == 0 {
                break;
            }
            accepted += round;
            self.recompute();
        }
        // Espera um pouco os que ainda não deu para conferir: a rede não garante ordem.
        let limit = now + MAX_CLOCK_SKEW_MS;
        let mut wait: Vec<GovernanceEntry> = pending.into_iter().filter(|e| e.has_valid_key() && e.version <= limit).collect();
        wait.sort_by_key(|e| std::cmp::Reverse(e.version));
        wait.truncate(MAX_WAITING);
        self.waiting.extend(wait);
        accepted
    }

    fn acceptable(&mut self, entry: &GovernanceEntry, now: i64) -> bool {
        if !entry.has_valid_key() || entry.version <= 0 || entry.version > now + MAX_CLOCK_SKEW_MS || self.charters.is_empty() {
            return false;
        }
        if entry.kind == GovernanceKind::Decree {
            return polls::validate_decree(&self.tag, entry, &self.state);
        }
        if entry.kind == GovernanceKind::Sanction
            && let Some(sanction) = read_sanction(&entry.payload).filter(|s| !s.proof.is_empty())
        {
            return self.poll_proof_validator.as_ref().is_some_and(|v| v(entry, &sanction, &self.state));
        }
        let Some(key) = self.state.key_of(entry.author).map(|k| k.to_vec()) else { return false };
        if !self.verified(entry, &key) {
            return false;
        }
        self.state.is_owner(entry.author) || self.state.permissions_of(entry.author) & permission::GOVERNING != 0
    }

    /// Guarda (o mais novo de cada pessoa por registro). `true` quando entrou algo novo.
    fn store(&mut self, entry: GovernanceEntry) -> bool {
        let slot = (entry.kind, entry.key.clone());
        if !self.entries.contains_key(&slot) && self.count >= MAX_ENTRIES {
            return false;
        }
        let by_author = self.entries.entry(slot).or_default();
        if let Some(current) = by_author.get(&entry.author) {
            if current.id() == entry.id() || compare(current, &entry) != Ordering::Less {
                return false;
            }
            by_author.insert(entry.author, entry);
            return true;
        }
        if self.count >= MAX_ENTRIES {
            return false;
        }
        let author = entry.author;
        by_author.insert(author, entry);
        self.count += 1;
        // Por registro, no máximo as versões de 6 pessoas (sai a mais antiga, nunca a do dono).
        while by_author.len() > MAX_AUTHORS_PER_KEY {
            let oldest = by_author.values().filter(|e| !self.state.is_owner(e.author)).min_by(|a, b| compare(a, b)).unwrap().author;
            by_author.remove(&oldest);
            self.count -= 1;
        }
        by_author.contains_key(&author)
    }

    // ───────────── Mudanças feitas aqui ─────────────

    /// Cria (com `role_id` `None`) ou muda um cargo. O registro volta para ser mandado a todos.
    pub fn save_role(&mut self, signer: &SpaceSigner, me: Uuid, role_id: Option<&str>, role: &RoleDefinition, now: i64) -> Result<GovernanceEntry, String> {
        let mut clean = RoleDefinition {
            name: clean_role_name(Some(&role.name)),
            permissions: role.permissions & permission::ALL,
            color: role.color & 0xFFFFFF,
            ..role.clone()
        };
        let role_id = match role_id {
            None => {
                if self.state.roles.len() > MAX_ROLES {
                    return Err(format!("O servidor já tem {MAX_ROLES} cargos."));
                }
                new_role_id()
            }
            Some(id) if !is_valid_role_id(Some(id)) => return Err("Cargo inválido.".into()),
            Some(id) => id.to_string(),
        };
        if role_id == EVERYONE_ROLE_ID {
            clean = RoleDefinition { name: EVERYONE_ROLE_NAME.into(), position: 0, deleted: false, ..clean };
        } else if !clean.deleted && clean.name.is_empty() {
            return Err("Dê um nome ao cargo.".into());
        } else if !clean.deleted && clean.position < 1 {
            clean.position = 1;
        }
        if !clean.deleted && role_id != EVERYONE_ROLE_ID && self.state.roles.values().any(|r| r.id != role_id && channels::same_name(Some(&r.name), Some(&clean.name))) {
            return Err("Já existe um cargo com esse nome.".into());
        }
        self.sign(signer, me, GovernanceKind::Role, &role_id, role_payload(&clean), now)
    }

    /// Apaga um cargo (o "@todos" não).
    pub fn delete_role(&mut self, signer: &SpaceSigner, me: Uuid, role_id: &str, now: i64) -> Result<GovernanceEntry, String> {
        if role_id == EVERYONE_ROLE_ID {
            return Err("O @todos não pode ser apagado.".into());
        }
        let Some(role) = self.state.roles.get(role_id) else { return Err("Esse cargo não existe mais.".into()) };
        let payload = role_payload(&RoleDefinition { name: role.name.clone(), color: role.color, permissions: role.permissions, position: role.position, deleted: true });
        self.sign(signer, me, GovernanceKind::Role, role_id, payload, now)
    }

    /// Troca os cargos de uma pessoa. A chave já ligada à pessoa continua valendo; uma diferente só entra com `replace_key`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_member_roles(
        &mut self,
        signer: &SpaceSigner,
        me: Uuid,
        member: Uuid,
        member_key: Option<&[u8]>,
        roles: &[String],
        now: i64,
        replace_key: bool,
    ) -> Result<GovernanceEntry, String> {
        if member.is_nil() {
            return Err("Pessoa inválida.".into());
        }
        if roles.len() > MAX_ROLES_PER_MEMBER {
            return Err(format!("Cada pessoa pode ter até {MAX_ROLES_PER_MEMBER} cargos."));
        }
        let bound = self.state.members.get(&member).map(|g| &g.key).filter(|k| k.len() == PUBLIC_KEY_BYTES).cloned();
        let given = member_key.filter(|k| signer::is_valid_public_key(k)).map(<[u8]>::to_vec);
        let key = if replace_key { given.or(bound) } else { bound.or(given) }.unwrap_or_default();
        let payload = member_payload(&MemberGrant { key, roles: roles.to_vec() });
        self.sign(signer, me, GovernanceKind::Member, &member.simple().to_string(), payload, now)
    }

    /// Expulsa (até 24 h), bane (mais, ou `None` para sempre) ou desfaz (`Some(0)`); `proof` vem de uma enquete.
    #[allow(clippy::too_many_arguments)]
    pub fn sanction(
        &mut self,
        signer: &SpaceSigner,
        me: Uuid,
        member: Uuid,
        duration_ms: Option<i64>,
        reason: Option<&str>,
        now: i64,
        proof: Option<Vec<u8>>,
    ) -> Result<GovernanceEntry, String> {
        if member.is_nil() {
            return Err("Pessoa inválida.".into());
        }
        let until = match duration_ms {
            None => SpaceSanction::PERMANENT,
            Some(d) if d <= 0 => 0,
            Some(d) => now + d,
        };
        let payload = sanction_payload(&SpaceSanction { until, reason: reason.unwrap_or_default().to_string(), proof: proof.unwrap_or_default() });
        self.sign(signer, me, GovernanceKind::Sanction, &member.simple().to_string(), payload, now)
    }

    /// (1.8.3) Assina a ação de uma enquete de administração que passou (quem abriu assina) e a guarda.
    pub fn apply_poll(&mut self, signer: &SpaceSigner, me: Uuid, poll: &AdminPoll, now: i64) -> Result<GovernanceEntry, String> {
        if poll.initiator != me {
            return Err("Só quem abriu a enquete assina o resultado.".into());
        }
        if poll.spec.action == AdminAction::TransferOwner {
            return Err("A troca de dono tem o próprio caminho.".into());
        }
        let Some(proof) = polls::build_proof(poll) else { return Err("A enquete ainda não passou.".into()) };
        if self.charters.is_empty() {
            return Err("Este servidor ainda não tem dono.".into());
        }
        if self.state.key_of(me) != Some(&signer.public_key()[..]) {
            return Err("Você não pode assinar isto neste servidor.".into());
        }
        let kind = if poll.spec.action == AdminAction::Kick { GovernanceKind::Sanction } else { GovernanceKind::Decree };
        let key = if kind == GovernanceKind::Sanction { poll.spec.target.simple().to_string() } else { decree_key(poll.spec.subject(), poll.spec.action) };
        let latest = self.latest_version(kind, &key);
        let version = now.max(poll.started).max(latest + 1);
        if let Some(problem) = polls::check_text(&self.state, &poll.spec, Some(&poll.text)) {
            return Err(problem);
        }
        let until = version + polls::decree_seconds(&poll.spec) as i64 * 1000;
        let payload = if kind == GovernanceKind::Sanction {
            sanction_payload(&SpaceSanction { until, reason: "Enquete de administração".into(), proof })
        } else {
            let text = if polls::needs_text(poll.spec.action) { polls::clean_text(poll.spec.action, Some(&poll.text)) } else { String::new() };
            decree_payload(&SpaceDecree { action: poll.spec.action, until, proof, text })
        };
        let entry = GovernanceEntry::create(&self.tag, signer, kind, &key, version, me, payload);
        if self.merge(vec![entry.clone()], now) == 0 {
            return Err("A prova da enquete não foi aceita.".into());
        }
        Ok(entry)
    }

    /// Muda o nome, a foto e a cor do servidor.
    pub fn set_profile(&mut self, signer: &SpaceSigner, me: Uuid, profile: &SpaceProfile, now: i64) -> Result<GovernanceEntry, String> {
        self.sign(signer, me, GovernanceKind::Profile, PROFILE_KEY, profile_payload(profile), now)
    }

    /// (1.7.0) Manda um emoji (com `slot` `None`, o primeiro lugar livre).
    pub fn set_emoji(&mut self, signer: &SpaceSigner, me: Uuid, slot: Option<i32>, name: &str, icon: &RoomBlobRef, now: i64) -> Result<GovernanceEntry, String> {
        let clean = clean_emoji_name(Some(name));
        if clean.len() < MIN_EMOJI_NAME_LENGTH {
            return Err(format!("O nome do emoji precisa de {MIN_EMOJI_NAME_LENGTH} a {MAX_EMOJI_NAME_LENGTH} letras minúsculas, números ou _."));
        }
        if icon.size <= 0 || icon.size > MAX_EMOJI_BYTES || !blob::is_valid_id(Some(&icon.id)) {
            return Err("A imagem do emoji não serve.".into());
        }
        let current = &self.state.emojis;
        if current.values().any(|e| e.name == clean && Some(e.slot) != slot) {
            return Err("Já existe um emoji com esse nome.".into());
        }
        let target = slot.unwrap_or_else(|| (1..=MAX_EMOJIS_PER_SERVER).find(|s| !current.contains_key(s)).unwrap_or(0));
        if !(1..=MAX_EMOJIS_PER_SERVER).contains(&target) {
            return Err(format!("O servidor já tem {MAX_EMOJIS_PER_SERVER} emojis."));
        }
        let payload = emoji_payload(&EmojiDefinition { name: clean, icon: Some(icon.clone()), deleted: false }).ok_or("A imagem do emoji não serve.")?;
        self.sign(signer, me, GovernanceKind::Emoji, &emoji_key(target), payload, now)
    }

    /// (1.7.0) Apaga um emoji (o lugar fica livre).
    pub fn delete_emoji(&mut self, signer: &SpaceSigner, me: Uuid, slot: i32, now: i64) -> Result<GovernanceEntry, String> {
        if !self.state.emojis.contains_key(&slot) {
            return Err("Esse emoji já não existe.".into());
        }
        let payload = emoji_payload(&EmojiDefinition { name: String::new(), icon: None, deleted: true }).unwrap();
        self.sign(signer, me, GovernanceKind::Emoji, &emoji_key(slot), payload, now)
    }

    fn latest_version(&self, kind: GovernanceKind, key: &str) -> i64 {
        self.entries.get(&(kind, key.to_string())).and_then(|g| g.values().map(|e| e.version).max()).unwrap_or(0)
    }

    fn sign(&mut self, signer: &SpaceSigner, me: Uuid, kind: GovernanceKind, key: &str, payload: Vec<u8>, now: i64) -> Result<GovernanceEntry, String> {
        if self.charters.is_empty() {
            return Err("Este servidor ainda não tem dono, então ninguém mexe nos cargos.".into());
        }
        if self.state.key_of(me) != Some(&signer.public_key()[..]) {
            return Err("Você não tem permissão para isso neste servidor.".into());
        }
        let version = now.max(self.latest_version(kind, key) + 1);
        let entry = GovernanceEntry::create(&self.tag, signer, kind, key, version, me, payload);
        if let Some(reason) = authorize(&self.state, &entry) {
            return Err(reason);
        }
        self.verified.insert(entry.id(), signer.public_key().to_vec());
        if !self.store(entry.clone()) {
            return Err("O servidor tem registros demais.".into());
        }
        self.recompute();
        Ok(entry)
    }

    // ───────────── Cálculo ─────────────

    fn recompute(&mut self) {
        let all: Vec<GovernanceEntry> = self.entries.values().flat_map(|g| g.values().cloned()).collect();
        self.state = self.evaluate(all);
    }

    fn evaluate(&mut self, all: Vec<GovernanceEntry>) -> SpaceGovernanceState {
        let Some(charter) = self.charters.last().cloned() else { return SpaceGovernanceState::unowned() };
        let mut chosen: HashMap<Slot, GovernanceEntry> = HashMap::new();
        let mut state = build(&charter, &chosen);
        let mut ordered = all;
        ordered.sort_by(compare);
        let mut poll_kicks = Vec::new();
        let mut decrees = Vec::new();
        let mut by_author: HashMap<Uuid, Vec<GovernanceEntry>> = HashMap::new();
        for entry in ordered {
            if entry.kind == GovernanceKind::Decree {
                decrees.push(entry);
                continue;
            }
            if entry.kind == GovernanceKind::Sanction
                && let Some(sanction) = read_sanction(&entry.payload).filter(|s| !s.proof.is_empty())
            {
                poll_kicks.push((entry, sanction));
                continue;
            }
            by_author.entry(entry.author).or_default().push(entry);
        }

        // 1) O dono: sempre vale (o que estiver bem formado).
        if let Some(mine) = by_author.remove(&charter.owner) {
            for entry in mine {
                if self.verified(&entry, &charter.owner_key) && authorize(&state, &entry).is_none() {
                    choose(&mut chosen, entry);
                }
            }
            state = build(&charter, &chosen);
        }

        // 2) Quem manda, do cargo mais alto para o mais baixo: cada nível confere as permissões como estavam no começo dele.
        let mut guard = 0;
        while guard < 4096 && !by_author.is_empty() {
            guard += 1;
            let snapshot = state.clone();
            let ready: Vec<Uuid> =
                by_author.keys().copied().filter(|a| snapshot.key_of(*a).is_some() && snapshot.permissions_of(*a) & permission::GOVERNING != 0).collect();
            let Some(top) = ready.iter().map(|a| snapshot.rank_of(*a)).max() else { break };
            let tier: Vec<Uuid> = ready.into_iter().filter(|a| snapshot.rank_of(*a) == top).collect();
            let mut entries: Vec<GovernanceEntry> = tier.iter().flat_map(|a| by_author.remove(a).unwrap_or_default()).collect();
            entries.sort_by(compare);
            for entry in entries {
                let key = snapshot.key_of(entry.author).unwrap().to_vec();
                if self.verified(&entry, &key) && authorize(&snapshot, &entry).is_none() {
                    choose(&mut chosen, entry);
                }
            }
            state = build(&charter, &chosen);
        }

        // 3) Expulsões por enquete. (Segurança) Uma enquete nunca encurta nem troca a expulsão de quem tem o poder.
        if !poll_kicks.is_empty()
            && let Some(validator) = &self.poll_proof_validator
        {
            let snapshot = state.clone();
            for (entry, sanction) in poll_kicks {
                let Some(target) = entry.target() else { continue };
                if snapshot.is_owner(target) {
                    continue;
                }
                if chosen.get(&(GovernanceKind::Sanction, entry.key.clone())).is_some_and(|current| overrides_poll(current, &sanction)) {
                    continue;
                }
                if validator(&entry, &sanction, &snapshot) {
                    choose(&mut chosen, entry);
                }
            }
            state = build(&charter, &chosen);
        }

        // 4) (1.8.3) Castigos por tempo decididos em enquete: cada PC confere a prova com os cargos como estão agora.
        if !decrees.is_empty() {
            let snapshot = state.clone();
            for entry in decrees {
                if polls::validate_decree(&self.tag, &entry, &snapshot) {
                    choose(&mut chosen, entry);
                }
            }
            state = build(&charter, &chosen);
        }
        state
    }

    fn verified(&mut self, entry: &GovernanceEntry, key: &[u8]) -> bool {
        let id = entry.id();
        if self.verified.get(&id).is_some_and(|known| known[..] == *key) {
            return true;
        }
        if !entry.verify_with(&self.tag, key) {
            return false;
        }
        if self.verified.len() > MAX_ENTRIES * 2 {
            self.verified.clear();
        }
        self.verified.insert(id, key.to_vec());
        true
    }

    // ───────────── Guardar ─────────────

    pub fn export(&self) -> SpaceGovernanceData {
        let mut entries: Vec<&GovernanceEntry> = self.entries.values().flat_map(|g| g.values()).collect();
        entries.sort_by_key(|e| e.version);
        SpaceGovernanceData {
            charters: self.charters.iter().map(|c| b64::encode(c.to_bytes())).collect(),
            entries: entries.into_iter().map(|e| b64::encode(e.to_bytes())).collect(),
            expected_owner: self.expected_owner.as_ref().map(ToString::to_string),
            auto_claim: self.auto_claim && self.charters.is_empty(),
        }
    }
}

/// A expulsão que já vale (assinada por quem tem o poder) fica no lugar da enquete, a não ser que tenha sido desfeita
/// ou acabe antes.
pub fn overrides_poll(current: &GovernanceEntry, poll: &SpaceSanction) -> bool {
    let Some(existing) = read_sanction(&current.payload) else { return false };
    if existing.lifted() || !existing.proof.is_empty() {
        return false;
    }
    existing.is_permanent() || existing.until >= poll.until
}

/// Fica o mais novo por registro (no empate, o do autor com o maior id; depois o id do registro).
fn choose(chosen: &mut HashMap<Slot, GovernanceEntry>, entry: GovernanceEntry) {
    let slot = (entry.kind, entry.key.clone());
    if chosen.get(&slot).is_none_or(|current| compare(&entry, current) == Ordering::Greater) {
        chosen.insert(slot, entry);
    }
}

/// O registro é permitido para quem assinou, olhando o servidor como está em `state`. `None` se pode; senão, o motivo.
pub fn authorize(state: &SpaceGovernanceState, entry: &GovernanceEntry) -> Option<String> {
    let author = entry.author;
    let is_owner = state.is_owner(author);
    let permissions = state.permissions_of(author);
    let rank = state.rank_of(author);
    let fail = |text: &str| Some(text.to_string());
    match entry.kind {
        GovernanceKind::Role => {
            let Some(role) = read_role(&entry.payload) else { return fail("Cargo inválido.") };
            let everyone = entry.key == EVERYONE_ROLE_ID;
            if everyone && (role.deleted || role.position != 0) {
                return fail("O @todos não pode ser apagado nem mudar de lugar.");
            }
            if !everyone && !role.deleted && role.position < 1 {
                return fail("Cargo inválido.");
            }
            if is_owner {
                return None;
            }
            if !has(permissions, permission::MANAGE_ROLES) {
                return fail("Você não pode mexer nos cargos deste servidor.");
            }
            if state.roles.get(&entry.key).is_some_and(|existing| existing.position >= rank) {
                return fail("Esse cargo está no seu nível ou acima: só quem está acima dele muda.");
            }
            if !role.deleted && role.position >= rank {
                return fail("Você só cria e move cargos abaixo do seu.");
            }
            if !role.deleted && role.permissions & !permissions != 0 {
                return fail("Você só dá permissões que você mesmo tem.");
            }
            None
        }
        GovernanceKind::Member => {
            let (Some(grant), Some(target)) = (read_member(&entry.payload), entry.target()) else { return fail("Cargos inválidos.") };
            if state.is_owner(target) {
                return fail("O dono não tem cargos: ele pode tudo.");
            }
            if is_owner {
                return None;
            }
            if !has(permissions, permission::MANAGE_ROLES) {
                return fail("Você não pode dar cargos neste servidor.");
            }
            if target == author {
                return fail("Você não pode mudar os seus próprios cargos.");
            }
            if state.rank_of(target) >= rank {
                return fail("Essa pessoa está no seu nível ou acima.");
            }
            let before = state.role_ids_of(target);
            // `Except` do .NET: sem repetidos, na ordem em que aparecem.
            let mut changed: Vec<&String> = Vec::new();
            for id in before.iter().filter(|id| !grant.roles.contains(id)).chain(grant.roles.iter().filter(|id| !before.contains(id))) {
                if !changed.contains(&id) {
                    changed.push(id);
                }
            }
            for id in changed {
                let Some(role) = state.roles.get(id) else { continue };
                if role.position >= rank {
                    return Some(format!("O cargo {} está no seu nível ou acima.", role.name));
                }
                if role.effective() & !permissions != 0 {
                    return Some(format!("O cargo {} dá permissões que você não tem.", role.name));
                }
            }
            None
        }
        GovernanceKind::Sanction => {
            let (Some(sanction), Some(target)) = (read_sanction(&entry.payload), entry.target()) else { return fail("Expulsão inválida.") };
            if !sanction.proof.is_empty() {
                return fail("Expulsão por enquete vai pela enquete.");
            }
            if state.is_owner(target) {
                return fail("Ninguém expulsa o dono do servidor.");
            }
            if target == author {
                return fail("Você não pode se expulsar.");
            }
            if is_owner {
                return None;
            }
            if state.rank_of(target) >= rank {
                return fail("Essa pessoa está no seu nível ou acima.");
            }
            let long = |until: i64, permanent: bool| permanent || until.wrapping_sub(entry.version) > KICK_MAXIMUM_MS;
            let needed = if sanction.lifted() {
                if state.sanctions.get(&target).is_some_and(|c| !c.lifted() && long(c.until, c.is_permanent())) { permission::BAN } else { permission::KICK }
            } else if long(sanction.until, sanction.is_permanent()) {
                permission::BAN
            } else {
                permission::KICK
            };
            // Quem bane também expulsa.
            if !has(permissions, needed) && !(needed == permission::KICK && has(permissions, permission::BAN)) {
                return fail(if needed == permission::BAN { "Você não pode banir neste servidor." } else { "Você não pode expulsar neste servidor." });
            }
            None
        }
        GovernanceKind::Profile => {
            if read_profile(&entry.payload).is_none() {
                return fail("Perfil inválido.");
            }
            (!is_owner && !has(permissions, permission::MANAGE_SERVER)).then(|| "Você não pode mudar o servidor.".into())
        }
        GovernanceKind::Emoji => {
            if read_emoji(&entry.payload).is_none() {
                return fail("Emoji inválido.");
            }
            (!is_owner && !has(permissions, permission::MANAGE_EMOJIS)).then(|| "Você não pode mexer nos emojis do servidor.".into())
        }
        GovernanceKind::Decree => fail("Castigo por enquete só vale com a prova da enquete."),
    }
}

fn build(charter: &SpaceCharter, chosen: &HashMap<Slot, GovernanceEntry>) -> SpaceGovernanceState {
    let mut roles = HashMap::from([(EVERYONE_ROLE_ID.to_string(), SpaceRole::everyone(permission::EVERYONE_DEFAULT))]);
    let mut members: HashMap<Uuid, MemberGrant> = HashMap::new();
    let mut sanctions = HashMap::new();
    let mut profile = None;
    let mut emojis = BTreeMap::new();
    let mut decrees: HashMap<(Uuid, AdminAction), (SpaceDecree, i64)> = HashMap::new();

    let mut role_entries: Vec<&GovernanceEntry> = chosen.values().filter(|e| e.kind == GovernanceKind::Role).collect();
    role_entries.sort_by(|a, b| a.version.cmp(&b.version).then_with(|| a.key.cmp(&b.key)));
    let mut custom = 0;
    for entry in role_entries {
        let Some(role) = read_role(&entry.payload) else { continue };
        if entry.key == EVERYONE_ROLE_ID {
            roles.insert(EVERYONE_ROLE_ID.into(), SpaceRole::everyone(role.permissions));
            continue;
        }
        if role.deleted || custom >= MAX_ROLES {
            continue;
        }
        roles.insert(entry.key.clone(), SpaceRole { id: entry.key.clone(), name: role.name, color: role.color, permissions: role.permissions, position: role.position });
        custom += 1;
    }
    // A ordem de "chosen" no C# é a de um Dictionary; aqui é a do registro mais antigo para o mais novo (só importa quando
    // duas chaves diferentes apontam a mesma pessoa, como "ABC..." e "abc...").
    let mut rest: Vec<&GovernanceEntry> = chosen.values().filter(|e| e.kind != GovernanceKind::Role).collect();
    rest.sort_by(|a, b| compare(a, b));
    for entry in rest {
        match entry.kind {
            GovernanceKind::Member => {
                if let (Some(target), Some(grant)) = (entry.target(), read_member(&entry.payload)) {
                    let kept: Vec<String> = grant.roles.into_iter().filter(|id| roles.contains_key(id)).collect();
                    if !kept.is_empty() || !grant.key.is_empty() {
                        members.insert(target, MemberGrant { key: grant.key, roles: kept });
                    }
                }
            }
            GovernanceKind::Sanction => {
                if let (Some(target), Some(sanction)) = (entry.target(), read_sanction(&entry.payload)) {
                    sanctions.insert(target, sanction);
                }
            }
            GovernanceKind::Profile => {
                if let Some(read) = read_profile(&entry.payload) {
                    profile = Some(read);
                }
            }
            GovernanceKind::Decree => {
                if let (Some((who, action)), Some(decree)) = (parse_decree_key(&entry.key), read_decree(&entry.payload)) {
                    decrees.insert((who, action), (decree, entry.version));
                }
            }
            _ => {}
        }
    }
    // (1.8.3) O que as enquetes deixam de uma vez vale se for mais novo que o último registro de quem manda.
    // No C# o empate de versão segue a ordem de um Dictionary; aqui desempata pelo texto, igual em todo PC.
    let profile_version = chosen.get(&(GovernanceKind::Profile, PROFILE_KEY.to_string())).map_or(0, |e| e.version);
    let mut renames: Vec<&(SpaceDecree, i64)> = decrees.iter().filter(|(k, (_, v))| k.1 == AdminAction::RenameServer && *v > profile_version).map(|(_, d)| d).collect();
    renames.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.text.cmp(&b.0.text)));
    for (rename, _) in renames {
        let current = profile.take().unwrap_or(SpaceProfile { name: String::new(), icon: None, color: 0 });
        profile = Some(SpaceProfile { name: clean_server_name(Some(&rename.text)), ..current });
    }
    let mut given: Vec<&(SpaceDecree, i64)> = decrees.iter().filter(|(k, _)| k.1 == AdminAction::GiveRole).map(|(_, d)| d).collect();
    given.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.proof.cmp(&b.0.proof)));
    for (decree, version) in given {
        let Some(spec) = polls::spec_of(&decree.proof) else { continue };
        let Some(role) = roles.get(&decree.text) else { continue };
        if role.is_everyone() || role.effective() & permission::GOVERNING != 0 {
            continue;
        }
        let member_version = chosen.get(&(GovernanceKind::Member, spec.target.simple().to_string())).map_or(0, |e| e.version);
        if *version <= member_version {
            continue;
        }
        let current = members.get(&spec.target);
        let have = current.map(|g| g.roles.clone()).unwrap_or_default();
        if have.contains(&role.id) || have.len() >= MAX_ROLES_PER_MEMBER {
            continue;
        }
        let key = current.map(|g| g.key.clone()).unwrap_or_default();
        let mut roles_now = have;
        roles_now.push(role.id.clone());
        members.insert(spec.target, MemberGrant { key, roles: roles_now });
    }
    // (1.7.0) Emojis na ordem dos lugares; um nome repetido fica só no primeiro lugar.
    let mut emoji_entries: Vec<(i32, &GovernanceEntry)> =
        chosen.values().filter(|e| e.kind == GovernanceKind::Emoji).map(|e| (emoji_slot(Some(&e.key)).unwrap_or(i32::MAX), e)).collect();
    emoji_entries.sort_by_key(|(slot, _)| *slot);
    let mut names = HashSet::new();
    for (slot, entry) in emoji_entries {
        if slot == i32::MAX {
            continue;
        }
        let Some(EmojiDefinition { name, icon: Some(icon), deleted: false }) = read_emoji(&entry.payload) else { continue };
        if names.insert(name.clone()) {
            emojis.insert(slot, SpaceEmoji { slot, name, icon });
        }
    }
    SpaceGovernanceState::new(Some(charter.clone()), roles, members, sanctions, profile, emojis, decrees)
}
