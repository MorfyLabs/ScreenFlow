//! (Segurança) Os pedidos de controle remoto de quem transmite (`RemoteControlRequests.cs`): os que esperam resposta
//! (expiram em [`PENDING_TIMEOUT_MS`]), quem foi recusado (não pode pedir de novo por [`DENY_COOLDOWN_MS`]) e o registro
//! de pedidos, liberações, cortes e recusas (os últimos [`MAX_HISTORY`]). Não liga nada sozinho. A hora vem de quem
//! chama, em milissegundos (o relógio do app; os testes passam a hora que quiserem).

use crate::gate::RemoteControlScope;
use screenflow_room::text;
use std::collections::HashMap;
use uuid::Uuid;

pub const PENDING_TIMEOUT_MS: i64 = 2 * 60_000;
/// Quem foi recusado espera isto para pedir de novo (1.8.3: 5 s; antes 60 s).
pub const DENY_COOLDOWN_MS: i64 = 5_000;
/// Quem pede de novo sem ter sido recusado avisa quem transmite de novo se já passou isto desde o último aviso.
pub const RENOTIFY_INTERVAL_MS: i64 = 5_000;
pub const MAX_HISTORY: usize = 200;
pub const MAX_PENDING: usize = 64;

/// Um pedido como chegou a quem transmite. `scopes` é só uma sugestão; `address` é o IP da conexão, quando há;
/// `identity_verified`: a identidade foi conferida pela assinatura (membro do servidor).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteControlRequest {
    pub viewer_id: Uuid,
    pub name: String,
    pub scopes: RemoteControlScope,
    pub at: i64,
    pub address: Option<String>,
    pub identity_verified: bool,
    /// A chave pública de quem pede, já conferida pela assinatura desta conexão. É o que "sempre permitir" reconhece.
    pub key: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RemoteControlAction {
    Requested,
    Granted,
    Revoked,
    Denied,
    /// O pedido ficou sem resposta até o prazo.
    RequestExpired,
    /// A liberação tinha prazo e ele acabou.
    GrantExpired,
    /// Tecla de pânico ou "Cortar tudo agora".
    CutAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteControlLogEntry {
    pub at: i64,
    pub viewer_id: Uuid,
    pub name: String,
    pub scopes: RemoteControlScope,
    pub action: RemoteControlAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestOutcome {
    /// Pedido novo: avisa quem transmite.
    New,
    /// Repetido dentro do prazo: atualiza sem avisar de novo.
    Duplicate,
    /// Quem transmite recusou há pouco: o pedido nem aparece, e a pessoa recebe "recusado" de novo.
    Blocked,
}

/// (Revisão 1.8.0) Quem é "a mesma pessoa": o nome só basta quando a identidade foi conferida; sem isso, nome e
/// endereço juntos.
pub fn person_key(request: &RemoteControlRequest) -> String {
    if request.name.is_empty() {
        String::new()
    } else if request.identity_verified {
        format!("id:{}", request.name)
    } else {
        format!("{}@{}", request.name, request.address.as_deref().unwrap_or(""))
    }
}

/// A chave dos dicionários por nome (o `StringComparer.OrdinalIgnoreCase` do C#).
fn fold(name: &str) -> String {
    text::upper_invariant(name)
}

/// Não é seguro entre threads: o app usa numa thread só.
#[derive(Clone, Debug, Default)]
pub struct RemoteControlRequests {
    pending: Vec<RemoteControlRequest>,
    history: Vec<RemoteControlLogEntry>,
    denied_ids: HashMap<Uuid, i64>,
    denied_names: HashMap<String, i64>,
    notified_ids: HashMap<Uuid, i64>,
    notified_names: HashMap<String, i64>,
}

impl RemoteControlRequests {
    pub fn new() -> Self {
        Self::default()
    }

    /// Os pedidos esperando resposta, do mais antigo para o mais novo.
    pub fn pending(&self) -> &[RemoteControlRequest] {
        &self.pending
    }

    /// O registro, do mais antigo para o mais novo.
    pub fn history(&self) -> &[RemoteControlLogEntry] {
        &self.history
    }

    pub fn find(&self, viewer_id: Uuid) -> Option<&RemoteControlRequest> {
        self.pending.iter().find(|r| r.viewer_id == viewer_id)
    }

    /// Chegou um pedido. Do mesmo viewer, substitui o anterior; do mesmo nome dentro de [`RENOTIFY_INTERVAL_MS`] do último
    /// aviso, entra sem avisar de novo; de quem foi recusado há menos de [`DENY_COOLDOWN_MS`], é barrado.
    pub fn submit(&mut self, request: RemoteControlRequest) -> RequestOutcome {
        let now = request.at;
        self.prune(now);
        let person = person_key(&request);
        if self.is_blocked(request.viewer_id, &person, now) {
            return RequestOutcome::Blocked;
        }
        let key = fold(&person);
        let index = self.pending.iter().position(|r| r.viewer_id == request.viewer_id);
        let repeated = self.notified_ids.get(&request.viewer_id).is_some_and(|by_id| now.wrapping_sub(*by_id) < RENOTIFY_INTERVAL_MS)
            || (!person.is_empty() && self.notified_names.get(&key).is_some_and(|by_name| now.wrapping_sub(*by_name) < RENOTIFY_INTERVAL_MS));
        let (viewer, name, scopes) = (request.viewer_id, request.name.clone(), request.scopes);
        match index {
            Some(index) => {
                // A hora do primeiro pedido vale para o prazo.
                let first = self.pending[index].at;
                self.pending[index] = RemoteControlRequest { at: first, ..request };
            }
            None => {
                if self.pending.len() >= MAX_PENDING {
                    self.pending.remove(0);
                }
                self.pending.push(request);
            }
        }
        if repeated {
            return RequestOutcome::Duplicate;
        }
        self.notified_ids.insert(viewer, now);
        if !person.is_empty() {
            self.notified_names.insert(key, now);
        }
        self.record(now, viewer, &name, scopes, RemoteControlAction::Requested);
        RequestOutcome::New
    }

    /// Esta pessoa (pelo id ou pela [`person_key`]) foi recusada há menos de [`DENY_COOLDOWN_MS`].
    pub fn is_blocked(&self, viewer_id: Uuid, name: &str, now: i64) -> bool {
        self.denied_ids.get(&viewer_id).is_some_and(|until| now < *until)
            || (!name.is_empty() && self.denied_names.get(&fold(name)).is_some_and(|until| now < *until))
    }

    /// Quem transmite liberou: o pedido sai da espera e a liberação entra no registro.
    pub fn approve(&mut self, viewer_id: Uuid, name: &str, scopes: RemoteControlScope, now: i64) {
        let person = self.find(viewer_id).map(person_key).unwrap_or_default();
        self.pending.retain(|r| r.viewer_id != viewer_id);
        // Liberou: uma recusa anterior não vale mais, e um pedido depois de um corte avisa de novo.
        self.denied_ids.remove(&viewer_id);
        self.notified_ids.remove(&viewer_id);
        if !person.is_empty() {
            let key = fold(&person);
            self.denied_names.remove(&key);
            self.notified_names.remove(&key);
        }
        self.record(now, viewer_id, name, scopes, RemoteControlAction::Granted);
    }

    /// Quem transmite recusou: o pedido sai da espera e a pessoa (pelo id e pelo nome) não pode pedir de novo por
    /// [`DENY_COOLDOWN_MS`]. Devolve o pedido recusado (`None` se não havia; a recusa vale assim mesmo).
    pub fn deny(&mut self, viewer_id: Uuid, name: &str, now: i64) -> Option<RemoteControlRequest> {
        let request = self.find(viewer_id).cloned();
        self.pending.retain(|r| r.viewer_id != viewer_id);
        let until = now.wrapping_add(DENY_COOLDOWN_MS);
        self.denied_ids.insert(viewer_id, until);
        if let Some(request) = &request {
            let person = person_key(request);
            if !person.is_empty() {
                self.denied_names.insert(fold(&person), until);
            }
        }
        let who = request.as_ref().map_or(name, |r| r.name.as_str()).to_string();
        let scopes = request.as_ref().map_or(RemoteControlScope::NONE, |r| r.scopes);
        self.record(now, viewer_id, &who, scopes, RemoteControlAction::Denied);
        request
    }

    /// A pessoa saiu da transmissão: o pedido dela some (a recusa continua valendo pelo nome).
    pub fn forget(&mut self, viewer_id: Uuid) -> bool {
        let before = self.pending.len();
        self.pending.retain(|r| r.viewer_id != viewer_id);
        self.pending.len() != before
    }

    /// Uma linha no registro.
    pub fn record(&mut self, at: i64, viewer_id: Uuid, name: &str, scopes: RemoteControlScope, action: RemoteControlAction) {
        self.history.push(RemoteControlLogEntry { at, viewer_id, name: name.to_string(), scopes, action });
        if self.history.len() > MAX_HISTORY {
            let extra = self.history.len() - MAX_HISTORY;
            self.history.drain(..extra);
        }
    }

    /// Chamado a cada segundo: os pedidos sem resposta há [`PENDING_TIMEOUT_MS`] saem (e entram no registro).
    pub fn tick(&mut self, now: i64) -> Vec<RemoteControlRequest> {
        let (expired, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|r| now.wrapping_sub(r.at) >= PENDING_TIMEOUT_MS);
        self.pending = kept;
        for request in &expired {
            self.record(now, request.viewer_id, &request.name, request.scopes, RemoteControlAction::RequestExpired);
        }
        self.prune(now);
        expired
    }

    /// A transmissão acabou: os pedidos somem (o registro e as recusas ficam).
    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }

    fn prune(&mut self, now: i64) {
        self.denied_ids.retain(|_, until| now < *until);
        self.denied_names.retain(|_, until| now < *until);
        self.notified_ids.retain(|_, at| now.wrapping_sub(*at) < PENDING_TIMEOUT_MS);
        self.notified_names.retain(|_, at| now.wrapping_sub(*at) < PENDING_TIMEOUT_MS);
    }
}
