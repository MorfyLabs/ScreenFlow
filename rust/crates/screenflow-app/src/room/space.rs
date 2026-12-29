//! O que um servidor por rede tem além da sala (`RoomServer.cs` e `RoomServer.Governance.cs`): a chave, os canais de todo
//! mundo, o histórico cifrado neste PC, o dono, os cargos e o perfil. A rede mexe nos canais e nos cargos nas threads
//! dela; a cópia que a tela lê ([`Space::rules`]) só muda na thread da tela.

use super::server::Server;
use screenflow_net::local_networks;
use screenflow_room::blob::{RoomBlobRef, id_of};
use screenflow_room::blob_store::RoomBlobStore;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::governance::{GovernanceEntry, RoleDefinition, SpaceEmoji, SpaceOwnerHint, SpaceProfile, permission};
use screenflow_room::net_time::NetTime;
use screenflow_room::packet::RoomChatMessage;
use screenflow_room::polls::kick;
use screenflow_room::room_state::{HISTORY_CAPACITY, RateLimiter};
use screenflow_room::rules::{SpaceGovernance, SpaceGovernanceState};
use screenflow_room::spaces::{RoomSpace, SpaceChannelTable, SpaceMemberDirectory};
use screenflow_room::{log, private_room, stage};
use screenflow_security::encrypted_log::EncryptedHistory;
use screenflow_security::signer::{self, SpaceSigner};
use screenflow_security::{b64, stream_access};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

/// Quanto esperar, sozinho num servidor sem dono criado aqui, antes de virar o dono dele.
const AUTO_CLAIM_AFTER: Duration = Duration::from_secs(15);
/// De quanto em quanto tempo a foto do servidor e os emojis que faltam são pedidos de novo.
const ASK_AGAIN: Duration = Duration::from_secs(30);
/// Até quantas pessoas o app cadastra sozinho (dá para cadastrar mais dando um cargo).
const AUTO_REGISTER_CAP: usize = 256;
/// O tamanho máximo da foto do servidor e de um emoji.
pub const MAX_ICON_BYTES: usize = 96 * 1024;

const NOT_OPEN: &str = "Este servidor não está aberto.";

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 32 bytes sorteados (a chave do histórico deste PC).
pub fn random_key() -> Zeroizing<Vec<u8>> {
    use rand_core::RngCore;
    let mut key = Zeroizing::new(vec![0; 32]);
    rand_core::OsRng.fill_bytes(&mut key);
    key
}

fn now() -> i64 {
    NetTime::now().to_unix_ms()
}

pub struct Space {
    /// O servidor como fica guardado (menos os canais, os cargos e os membros, que valem os daqui de baixo).
    pub info: RoomSpace,
    pub table: Arc<Mutex<SpaceChannelTable>>,
    pub governance: Option<Arc<Mutex<SpaceGovernance>>>,
    pub members: Arc<Mutex<SpaceMemberDirectory>>,
    /// Os cargos, o dono e o perfil agora.
    pub rules: SpaceGovernanceState,
    pub signer: Arc<SpaceSigner>,
    folder: PathBuf,
    history: Option<EncryptedHistory<RoomChatMessage>>,
    /// Mudou algo que precisa ir para o disco.
    dirty: bool,
    opened: Instant,
    /// Alguma placa da rede do servidor está ligada.
    adapters_up: bool,
    excluded_noticed: bool,
    profile_seeded: bool,
    /// As imagens pedidas (foto do servidor e emojis) e quando.
    asked: HashMap<String, Instant>,
    register_limit: RateLimiter<u8>,
    conflict_noticed: Option<String>,
}

/// O que mudou nos cargos e a pessoa precisa saber.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RulesNews {
    /// Você foi expulso ou banido: a frase inteira.
    Excluded(String),
    /// Alguém do servidor mostra a certidão de outro dono: a impressão da chave dele.
    OtherOwner(String),
}

impl Space {
    /// `data`: a pasta de dados do ScreenFlow.
    pub fn new(info: RoomSpace, signer: Arc<SpaceSigner>, data: &Path) -> Self {
        Self {
            table: Arc::new(Mutex::new(SpaceChannelTable::new(&info.channels, now()))),
            governance: None,
            members: Arc::new(Mutex::new(SpaceMemberDirectory::new(&info.members))),
            rules: SpaceGovernanceState::unowned(),
            signer,
            folder: data.join("servers"),
            history: None,
            dirty: false,
            opened: Instant::now(),
            adapters_up: true,
            excluded_noticed: false,
            profile_seeded: false,
            asked: HashMap::new(),
            register_limit: RateLimiter::new(6, 0.1),
            conflict_noticed: None,
            info,
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// O servidor pronto para guardar.
    pub fn export(&mut self) -> RoomSpace {
        self.dirty = false;
        self.info.channels = lock(&self.table).snapshot();
        self.info.members = lock(&self.members).export();
        if let Some(governance) = &self.governance {
            self.info.governance = Some(lock(governance).export());
        }
        self.info.clone()
    }

    /// O nome que aparece: o que o dono deu, igual para todo mundo; sem isso, o guardado neste PC.
    pub fn name(&self) -> &str {
        self.rules.profile.as_ref().map(|p| p.name.as_str()).filter(|name| !name.is_empty()).unwrap_or(&self.info.name)
    }

    pub fn has_adapters(&self) -> bool {
        self.adapters_up
    }

    /// Abre os cargos guardados, antes da sala (para ela já mandar a certidão a quem chega).
    pub fn open_governance(&mut self) {
        let Some(secret) = &self.info.secret else { return };
        let tag = private_room::room_tag(secret);
        let proof_tag = tag;
        let validator = Box::new(move |entry: &GovernanceEntry, sanction: &_, state: &_| kick::validate(&proof_tag, entry, sanction, state));
        self.governance = SpaceGovernance::new(&tag, self.info.governance.as_ref(), Some(validator)).map(|g| Arc::new(Mutex::new(g)));
        self.read_rules();
        self.opened = Instant::now();
        self.excluded_noticed = false;
        self.look_at_adapters();
    }

    fn read_rules(&mut self) {
        if let Some(governance) = &self.governance {
            self.rules = lock(governance).state().clone();
        }
    }

    pub fn look_at_adapters(&mut self) -> bool {
        let up = self.info.adapter.as_deref() == Some(local_networks::RELAY_ONLY) || !local_networks::space_adapters(self.info.adapter.as_deref()).is_empty();
        std::mem::replace(&mut self.adapters_up, up) != up
    }

    // ───────────────────────── Histórico ─────────────────────────

    fn history_path(&self) -> PathBuf {
        self.folder.join(format!("{}.history", self.info.id.simple()))
    }

    /// Abre o histórico guardado e devolve as últimas mensagens.
    pub fn open_history(&mut self) -> Vec<RoomChatMessage> {
        let path = self.history_path();
        if self.info.history_key.is_none() {
            // Sem a chave (outro PC ou outra conta do Windows) o histórico antigo não abre: começa um novo.
            self.info.history_key = Some(random_key());
            let _ = std::fs::remove_file(&path);
            self.dirty = true;
        }
        let _ = std::fs::create_dir_all(&self.folder);
        let key = self.info.history_key.as_ref().map(|key| key.as_slice()).unwrap_or_default();
        match EncryptedHistory::new(path, key) {
            Ok(history) => {
                let messages = history.load(HISTORY_CAPACITY);
                self.history = Some(history);
                messages
            }
            Err(problem) => {
                log::warn(&format!("O histórico do servidor não abriu: {problem}"));
                Vec::new()
            }
        }
    }

    pub fn append_history(&self, message: &RoomChatMessage) {
        let Some(history) = &self.history else { return };
        if let Err(error) = history.append(&RoomChatMessage { history: false, ..message.clone() }) {
            log::warn(&format!("A mensagem não foi para o histórico do servidor: {error}"));
        }
    }

    /// (2.1.2) Grava o texto novo no histórico deste servidor.
    pub fn replace_in_history(&self, message: &RoomChatMessage) {
        let Some(history) = &self.history else { return };
        let mut all = history.load(usize::MAX);
        let mut found = false;
        for old in all.iter_mut().filter(|m| m.author_id == message.author_id && m.message_id == message.message_id) {
            old.text.clone_from(&message.text);
            old.edited = message.edited;
            found = true;
        }
        if found && let Err(error) = history.replace_all(all.iter()) {
            log::warn(&format!("A mensagem editada não foi para o histórico do servidor: {error}"));
        }
    }

    pub fn remove_from_history(&self, author: Uuid, message_id: u64) {
        let Some(history) = &self.history else { return };
        if let Err(error) = history.remove(|m| m.author_id == author && m.message_id == message_id) {
            log::warn(&format!("A mensagem excluída não saiu do histórico do servidor: {error}"));
        }
    }

    /// Apaga o histórico deste servidor (ao remover ou mudar de rede).
    pub fn delete_history(&mut self) {
        self.history = None;
        let path = self.history_path();
        if path.exists()
            && let Err(error) = std::fs::remove_file(&path)
        {
            log::warn(&format!("Histórico do servidor não apagado: {error}"));
        }
    }

    // ───────────────────────── Cargos ─────────────────────────

    /// Quem o convite deve indicar como dono.
    fn owner_hint(&self) -> Option<SpaceOwnerHint> {
        let charter = self.rules.charter.as_ref()?;
        Some(SpaceOwnerHint { owner: charter.owner, key_hash: signer::short_hash(&charter.owner_key).to_vec() })
    }

    /// O convite deste servidor (com o dono, quando tem).
    pub fn invite_code(&self) -> Option<String> {
        self.info.invite_code(self.owner_hint())
    }

    /// O emoji do servidor com este nome.
    pub fn emoji_named(&self, name: &str) -> Option<&SpaceEmoji> {
        self.rules.emoji_named(Some(name))
    }

    /// As imagens que as telas usam: a foto do servidor e os emojis.
    pub fn images(&self) -> impl Iterator<Item = &RoomBlobRef> {
        self.rules.profile.iter().filter_map(|p| p.icon.as_ref()).chain(self.rules.emojis.values().map(|e| &e.icon))
    }
}

/// Quem confere quem quer assistir a uma transmissão só para membros, na thread da rede. `Err`: o motivo que a pessoa vê.
pub type ViewerCheck = Arc<dyn Fn(Uuid, &[u8]) -> Result<(), String> + Send + Sync>;

impl Server {
    pub fn rules(&self) -> Option<&SpaceGovernanceState> {
        self.space.as_ref().map(|space| &space.rules)
    }

    /// Você pode fazer isto neste servidor (na sala da rede, sempre: lá não há cargos).
    pub fn can(&self, permission: u64) -> bool {
        self.rules().is_none_or(|rules| rules.can(self.self_id, permission))
    }

    /// Você está acima da pessoa e pode usar a permissão contra ela.
    pub fn can_act_on(&self, target: Uuid, permission: u64) -> bool {
        self.rules().is_some_and(|rules| rules.can_act_on(self.self_id, target, permission))
    }

    pub fn is_owner(&self) -> bool {
        self.rules().is_some_and(|rules| rules.is_owner(self.self_id))
    }

    /// Só o dono e quem gerencia o servidor mudam o nome dele. Sem dono, ninguém.
    pub fn can_rename(&self) -> bool {
        self.rules().is_some_and(|rules| rules.has_owner() && rules.can(self.self_id, permission::MANAGE_SERVER))
    }

    /// O servidor aparece em "Descobrir servidores" para quem está na mesma rede.
    pub fn is_public(&self) -> bool {
        self.is_owner() && self.space.as_ref().is_some_and(|space| space.info.public_listing)
    }

    pub fn set_public(&mut self, value: bool) -> Result<(), String> {
        let owner = self.is_owner();
        let Some(space) = &mut self.space else { return Err("A sala da rede não vira servidor público.".into()) };
        if !owner {
            return Err("Só o dono do servidor escolhe se ele é público.".into());
        }
        if value && space.info.secret.is_none() {
            return Err("A chave deste servidor não abriu neste PC.".into());
        }
        space.info.public_listing = value;
        space.mark_dirty();
        Ok(())
    }

    /// O acesso às transmissões de `host` só para membros deste servidor (para a prova do handshake).
    pub fn stream_access(&self, host: Uuid) -> Option<String> {
        stream_access::server_access(self.space.as_ref()?.info.secret.as_ref()?, host)
    }

    /// Quem confere quem assiste a uma transmissão sua só para membros deste servidor.
    pub fn viewer_check(&self) -> Option<ViewerCheck> {
        let space = self.space.as_ref()?;
        let (governance, members) = (space.governance.clone()?, space.members.clone());
        Some(Arc::new(move |member, key| {
            let governance = lock(&governance);
            let state = governance.state();
            if let Some(sanction) = state.active_sanction(member, now()) {
                return Err(if sanction.is_permanent() { "Você foi banido deste servidor." } else { "Você foi expulso deste servidor por um tempo." }.into());
            }
            if !state.can(member, permission::VIEW_STREAMS) {
                return Err("Os cargos deste servidor não deixam você assistir.".into());
            }
            // A chave precisa ser a que os cargos (ou a primeira vez que a pessoa apareceu) dizem ser dela.
            let known = state.key_of(member).map(<[u8]>::to_vec).or_else(|| lock(&members).key_of(member));
            if known.is_some_and(|known| known != key) {
                return Err("A chave deste PC não é a que o servidor conhece para você.".into());
            }
            Ok(())
        }))
    }

    /// A chave de assinatura de alguém: a fixada da primeira vez, ou a que a pessoa anuncia agora.
    pub fn signing_key_of(&self, member: Uuid) -> Option<Vec<u8>> {
        let pinned = self.space.as_ref().and_then(|space| lock(&space.members).key_of(member));
        pinned.or_else(|| self.announced_key(member))
    }

    fn announced_key(&self, member: Uuid) -> Option<Vec<u8>> {
        signer::decode_public_key(self.room()?.signing_key_of(member).as_deref())
    }

    /// Anota quem está no servidor (nome, chave de assinatura e quando) e, se você cuida dos cargos, registra a chave de
    /// cada um no estado assinado: só a fixada da primeira vez, poucas por minuto e até um teto, para ninguém encher os
    /// registros com pessoas inventadas.
    pub(super) fn observe_members(&mut self) {
        let me = self.self_id;
        let Some(space) = &mut self.space else { return };
        let time = NetTime::now();
        let mut entries = Vec::new();
        for peer in &self.peers {
            let mut members = lock(&space.members);
            space.dirty |= members.observe(peer.id, Some(&peer.presence.name), peer.presence.signing_key.as_deref(), time);
            let rules = &space.rules;
            if !rules.can(me, permission::MANAGE_ROLES) || rules.key_of(peer.id).is_some() || members.find(peer.id).is_none_or(|m| m.key_changed) {
                continue;
            }
            let Some(key) = members.key_of(peer.id) else { continue };
            if signer::decode_public_key(peer.presence.signing_key.as_deref()).as_ref() != Some(&key) || !rules.can_act_on(me, peer.id, permission::MANAGE_ROLES) {
                continue;
            }
            drop(members);
            let at = time.to_unix_ms();
            if rules.members.len() + entries.len() >= AUTO_REGISTER_CAP || !space.register_limit.try_take(0, at) {
                continue;
            }
            let Some(governance) = &space.governance else { continue };
            let result = lock(governance).set_member_roles(&space.signer, me, peer.id, Some(&key), &rules.role_ids_of(peer.id), at, false);
            entries.extend(result.ok());
        }
        if entries.is_empty() {
            return;
        }
        space.read_rules();
        if let Some(room) = &self.room {
            room.publish_governance(&entries);
        }
    }

    /// Os cargos, o dono ou o perfil mudaram (aqui ou por alguém): vale para a sala e para a tela.
    pub(super) fn governance_changed(&mut self) -> Vec<RulesNews> {
        let me = self.self_id;
        let Some(space) = &mut self.space else { return Vec::new() };
        space.read_rules();
        space.dirty = true;
        if let Some(room) = &self.room {
            room.apply_exclusions();
            room.apply_clears();
        }
        let mut news = Vec::new();
        if let Some(sanction) = space.rules.active_sanction(me, now()).filter(|_| !space.excluded_noticed) {
            let name = space.name();
            let mut text = if sanction.is_permanent() { format!("Você foi banido de {name}.") } else { format!("Você foi expulso de {name} por um tempo.") };
            if !sanction.reason.is_empty() {
                text += &format!(" Motivo: {}", sanction.reason);
            }
            news.push(RulesNews::Excluded(text));
            space.excluded_noticed = true;
        }
        let other = space.governance.as_ref().and_then(|g| lock(g).conflict().and_then(|chain| Some(chain.last()?.owner_fingerprint())));
        if other.is_some() && other != space.conflict_noticed {
            news.extend(other.clone().map(RulesNews::OtherOwner));
            space.conflict_noticed = other;
        }
        self.seed_profile_name();
        news
    }

    /// O dono que ainda não deu nome ao servidor publica o que já aparece para ele. Uma vez por sessão.
    fn seed_profile_name(&mut self) {
        let owner = self.is_owner() && self.is_available();
        let Some(space) = &mut self.space else { return };
        if !owner || space.rules.profile.is_some() || std::mem::replace(&mut space.profile_seeded, true) {
            return;
        }
        let (name, color) = (space.info.name.clone(), space.info.color);
        if let Err(problem) = self.set_profile(None, &name, None, color) {
            log::debug(&format!("Nome do servidor não publicado: {problem}"));
        }
    }

    /// A cada 5 segundos. Devolve se algo que aparece mudou.
    pub(super) fn space_tick(&mut self) -> bool {
        let me = self.self_id;
        let alone = self.peers.is_empty();
        let running = self.is_available();
        let Some(space) = &mut self.space else { return false };
        let mut changed = space.look_at_adapters();
        if !running {
            return changed;
        }
        let claim = alone && space.opened.elapsed() > AUTO_CLAIM_AFTER && space.governance.as_ref().is_some_and(|g| {
            let governance = lock(g);
            governance.auto_claim && governance.charter().is_none()
        });
        if space.excluded_noticed && !space.rules.is_excluded(me, now()) {
            // A expulsão por tempo acabou sozinha.
            space.excluded_noticed = false;
            changed = true;
        }
        if claim {
            changed |= self.claim().is_ok();
        }
        changed
    }

    /// Pede a quem está no servidor a foto dele e os emojis que este PC ainda não tem.
    pub(super) fn fetch_images(&mut self, blobs: &RoomBlobStore) {
        let (Some(space), Some(room)) = (&mut self.space, &self.room) else { return };
        if self.peers.is_empty() {
            return;
        }
        let missing: Vec<RoomBlobRef> = space
            .images()
            .filter(|image| !blobs.has(&image.id) && space.asked.get(&image.id).is_none_or(|at| at.elapsed() >= ASK_AGAIN))
            .cloned()
            .collect();
        let sources: Vec<Uuid> = self.peers.iter().map(|peer| peer.id).collect();
        for image in missing {
            room.fetch_blob(&image, &sources);
            space.asked.insert(image.id, Instant::now());
        }
    }

    // ───────────────────────── Mudanças ─────────────────────────

    /// Vira o dono do servidor (só se ele ainda não tem).
    pub fn claim(&mut self) -> Result<(), String> {
        let me = self.self_id;
        let Some(space) = &self.space else { return Err(NOT_OPEN.into()) };
        let governance = space.governance.as_ref().ok_or(NOT_OPEN)?;
        lock(governance).claim(&space.signer, me, now())?;
        log::info("Servidor por rede: este PC é o dono agora.");
        self.charters_changed();
        Ok(())
    }

    /// Passa o servidor para outra pessoa.
    pub fn transfer(&mut self, member: Uuid) -> Result<(), String> {
        let key = self.signing_key_of(member);
        let Some(space) = &self.space else { return Err(NOT_OPEN.into()) };
        let governance = space.governance.as_ref().ok_or(NOT_OPEN)?;
        let key = key.ok_or("Essa pessoa precisa estar no servidor com o ScreenFlow 1.6.0 para receber o servidor.")?;
        lock(governance).transfer(&space.signer, self.self_id, member, &key, now())?;
        self.charters_changed();
        Ok(())
    }

    /// A outra certidão do aviso passa a valer (a pessoa conferiu com o dono).
    pub fn accept_other_owner(&mut self) -> bool {
        let accepted = self.space.as_ref().and_then(|s| s.governance.as_ref()).is_some_and(|g| lock(g).accept_conflict());
        if accepted {
            self.charters_changed();
        }
        accepted
    }

    /// Fica com o dono que já valia.
    pub fn keep_owner(&mut self) {
        if let Some(governance) = self.space.as_ref().and_then(|s| s.governance.as_ref()) {
            lock(governance).dismiss_conflict();
        }
    }

    /// A impressão da chave do outro dono que apareceu, enquanto ninguém decide.
    pub fn other_owner(&self) -> Option<String> {
        let governance = self.space.as_ref()?.governance.as_ref()?;
        Some(lock(governance).conflict()?.last()?.owner_fingerprint())
    }

    fn charters_changed(&mut self) {
        if let Some(room) = &self.room {
            room.publish_charters();
        }
        self.governance_changed();
    }

    /// Faz uma mudança assinada nos cargos e manda para todo mundo do servidor.
    fn publish(&mut self, change: impl FnOnce(&mut SpaceGovernance, &SpaceSigner, Uuid) -> Result<GovernanceEntry, String>) -> Result<(), String> {
        let Some(space) = &self.space else { return Err(NOT_OPEN.into()) };
        let governance = space.governance.as_ref().ok_or(NOT_OPEN)?;
        let entry = change(&mut lock(governance), &space.signer, self.self_id)?;
        if let Some(room) = &self.room {
            room.publish_governance(&[entry]);
        }
        self.governance_changed();
        Ok(())
    }

    /// Cria (sem id) ou muda um cargo.
    pub fn save_role(&mut self, id: Option<&str>, role: &RoleDefinition) -> Result<(), String> {
        self.publish(|g, signer, me| g.save_role(signer, me, id, role, now()))
    }

    pub fn delete_role(&mut self, id: &str) -> Result<(), String> {
        self.publish(|g, signer, me| g.delete_role(signer, me, id, now()))
    }

    pub fn set_member_roles(&mut self, member: Uuid, roles: &[String]) -> Result<(), String> {
        let key = self.signing_key_of(member);
        self.publish(|g, signer, me| g.set_member_roles(signer, me, member, key.as_deref(), roles, now(), false))
    }

    /// A pessoa trocou de PC ou reinstalou, e quem administra conferiu com ela: a chave que ela anuncia agora passa a valer.
    pub fn accept_member_key(&mut self, member: Uuid) -> Result<(), String> {
        let announced = self.announced_key(member);
        let Some(space) = &mut self.space else { return Err(NOT_OPEN.into()) };
        let key = announced.ok_or("A pessoa precisa estar online no servidor com o ScreenFlow 1.6.0.")?;
        if !lock(&space.members).accept_key(member, &b64::encode(&key)) {
            return Err("Essa pessoa ainda não passou por este servidor.".into());
        }
        space.dirty = true;
        if !space.rules.members.contains_key(&member) {
            return Ok(());
        }
        let roles = space.rules.role_ids_of(member);
        self.publish(|g, signer, me| g.set_member_roles(signer, me, member, Some(&key), &roles, now(), true))
    }

    /// Expulsa ou bane (`None`: para sempre; zero: desfaz).
    pub fn sanction(&mut self, member: Uuid, duration: Option<Duration>, reason: &str) -> Result<(), String> {
        let duration = duration.map(|d| d.as_millis() as i64);
        self.publish(|g, signer, me| g.sanction(signer, me, member, duration, Some(reason), now(), None))
    }

    /// Muda o nome, a foto e a cor do servidor para todo mundo. `icon`: nada mantém a atual e vazio tira.
    pub fn set_profile(&mut self, blobs: Option<&RoomBlobStore>, name: &str, icon: Option<Vec<u8>>, color: i32) -> Result<(), String> {
        let current = self.rules().and_then(|rules| rules.profile.as_ref()).and_then(|p| p.icon.clone());
        let icon = match icon {
            None => current,
            Some(data) if data.is_empty() => None,
            Some(data) => Some(keep_image(blobs, data, "A foto ficou grande demais (até 96 KB).")?),
        };
        let profile = SpaceProfile { name: name.to_owned(), icon, color };
        self.publish(|g, signer, me| g.set_profile(signer, me, &profile, now()))
    }

    /// Manda um emoji (PNG pequeno, já preparado) para o servidor.
    pub fn add_emoji(&mut self, blobs: Option<&RoomBlobStore>, name: &str, png: Vec<u8>) -> Result<(), String> {
        self.can_change_emojis()?;
        const BAD: &str = "A imagem do emoji não serve (PNG de até 96 KB).";
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(BAD.into());
        }
        let icon = keep_image(blobs, png, BAD)?;
        self.publish(|g, signer, me| g.set_emoji(signer, me, None, name, &icon, now()))
    }

    pub fn remove_emoji(&mut self, slot: i32) -> Result<(), String> {
        self.can_change_emojis()?;
        self.publish(|g, signer, me| g.delete_emoji(signer, me, slot, now()))
    }

    fn can_change_emojis(&self) -> Result<(), String> {
        if self.is_space() && self.can(permission::MANAGE_EMOJIS) { Ok(()) } else { Err("Você não pode mexer nos emojis deste servidor.".into()) }
    }

    /// O canal de voz em que você está é o Palco.
    pub fn on_stage(&self) -> bool {
        self.space.as_ref().zip(self.voice_channel()).is_some_and(|(space, channel)| {
            stage::is_stage(lock(&space.table).name_of(RoomChannelKind::Voice, Some(&channel)).as_deref())
        })
    }
}

/// Guarda uma imagem pequena na pasta das imagens, para os outros baixarem daqui.
fn keep_image(blobs: Option<&RoomBlobStore>, data: Vec<u8>, too_big: &str) -> Result<RoomBlobRef, String> {
    if data.is_empty() || data.len() > MAX_ICON_BYTES {
        return Err(too_big.into());
    }
    let (id, size) = (id_of(&data), data.len() as i32);
    blobs.ok_or("A pasta das imagens não abriu neste PC.")?.save(&id, data);
    Ok(RoomBlobRef { id, size })
}
