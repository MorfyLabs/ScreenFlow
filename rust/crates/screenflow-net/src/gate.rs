//! (Segurança) Limites de quem ainda não se autenticou. Porta de `Network/ConnectionGate.cs`: [`ConnectionGate`] limita
//! os handshakes TCP em andamento (no total e por IP) e [`FailureThrottle`] faz quem errou a senha esperar.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use screenflow_protocol::endpoints;

pub const DEFAULT_MAX_TOTAL: usize = 32;
pub const DEFAULT_MAX_PER_ADDRESS: usize = 4;

#[derive(Default)]
struct GateState {
    active: usize,
    per_address: HashMap<IpAddr, usize>,
}

/// No máximo `max_total` handshakes ao mesmo tempo e `max_per_address` do mesmo IP. Quem passa ganha um [`Lease`],
/// devolvido quando o handshake termina (deu certo ou não).
#[derive(Clone)]
pub struct ConnectionGate {
    max_total: usize,
    max_per_address: usize,
    state: Arc<Mutex<GateState>>,
}

impl Default for ConnectionGate {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TOTAL, DEFAULT_MAX_PER_ADDRESS)
    }
}

impl ConnectionGate {
    pub fn new(max_total: usize, max_per_address: usize) -> Self {
        assert!(max_total > 0, "max_total");
        assert!(max_per_address > 0, "max_per_address");
        Self { max_total, max_per_address, state: Arc::default() }
    }

    /// Quantos handshakes estão em andamento agora.
    pub fn active(&self) -> usize {
        self.state.lock().unwrap().active
    }

    pub fn active_from(&self, address: IpAddr) -> usize {
        self.state.lock().unwrap().per_address.get(&endpoints::normalize_ip(address)).copied().unwrap_or(0)
    }

    /// Entra, se couber. `None`: já tem handshakes demais (no total ou deste IP); a conexão deve ser fechada.
    pub fn try_enter(&self, address: IpAddr) -> Option<Lease> {
        let address = endpoints::normalize_ip(address);
        let mut state = self.state.lock().unwrap();
        if state.active >= self.max_total {
            return None;
        }
        let count = state.per_address.get(&address).copied().unwrap_or(0);
        if count >= self.max_per_address {
            return None;
        }
        state.per_address.insert(address, count + 1);
        state.active += 1;
        Some(Lease { owner: Mutex::new(Some(self.state.clone())), address })
    }
}

/// A vaga de um handshake. Devolver duas vezes não faz nada; soltar o `Lease` devolve.
pub struct Lease {
    owner: Mutex<Option<Arc<Mutex<GateState>>>>,
    address: IpAddr,
}

impl Lease {
    pub fn release(&self) {
        let Some(owner) = self.owner.lock().unwrap().take() else { return };
        let mut state = owner.lock().unwrap();
        state.active -= 1;
        match state.per_address.get_mut(&self.address) {
            Some(count) if *count > 1 => *count -= 1,
            _ => {
                state.per_address.remove(&self.address);
            }
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.release();
    }
}

pub const DEFAULT_FAILURE_CAPACITY: usize = 1024;

/// Depois de `max_failures` erros dentro de `window_ms`, o endereço espera o fim da janela. Guarda no máximo `capacity`
/// endereços (os vencidos saem primeiro, depois os mais antigos). Horas em milissegundos.
pub struct FailureThrottle {
    max_failures: i32,
    window_ms: i64,
    capacity: usize,
    failures: Mutex<HashMap<String, (i64, i32)>>,
}

impl Default for FailureThrottle {
    fn default() -> Self {
        Self::new(5, 60_000, DEFAULT_FAILURE_CAPACITY)
    }
}

impl FailureThrottle {
    pub fn new(max_failures: i32, window_ms: i64, capacity: usize) -> Self {
        Self { max_failures, window_ms, capacity, failures: Mutex::default() }
    }

    pub fn count(&self) -> usize {
        self.failures.lock().unwrap().len()
    }

    pub fn is_throttled(&self, key: &str, now_ms: i64) -> bool {
        self.failures.lock().unwrap().get(key).is_some_and(|&(start, count)| count >= self.max_failures && now_ms - start < self.window_ms)
    }

    pub fn register_failure(&self, key: &str, now_ms: i64) {
        let mut failures = self.failures.lock().unwrap();
        match failures.get_mut(key) {
            Some((start, count)) if now_ms - *start <= self.window_ms => *count += 1,
            existing => {
                let known = existing.is_some();
                if !known && failures.len() >= self.capacity {
                    self.make_room(&mut failures, now_ms);
                }
                failures.insert(key.to_string(), (now_ms, 1));
            }
        }
    }

    /// Acertou: o endereço sai da lista.
    pub fn reset(&self, key: &str) {
        self.failures.lock().unwrap().remove(key);
    }

    fn make_room(&self, failures: &mut HashMap<String, (i64, i32)>, now_ms: i64) {
        failures.retain(|_, &mut (start, _)| now_ms - start <= self.window_ms);
        if failures.len() < self.capacity {
            return;
        }
        // Ainda cheio: sai o mais antigo. Quem está bloqueado agora fica por último.
        let mut order: Vec<(bool, i64, String)> =
            failures.iter().map(|(key, &(start, count))| (count >= self.max_failures, start, key.clone())).collect();
        order.sort_by_key(|a| (a.0, a.1));
        let remove = failures.len() - self.capacity + 1;
        for (_, _, key) in order.into_iter().take(remove) {
            failures.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn gate_limits_total_and_per_address() {
        let gate = ConnectionGate::new(3, 2);
        let a = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
        let mapped = IpAddr::V6(Ipv4Addr::new(10, 0, 0, 1).to_ipv6_mapped());
        let b = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let first = gate.try_enter(a).unwrap();
        let second = gate.try_enter(mapped).unwrap();
        assert!(gate.try_enter(a).is_none());
        assert_eq!(gate.active_from(a), 2);
        let third = gate.try_enter(b).unwrap();
        assert!(gate.try_enter(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))).is_none());
        first.release();
        first.release();
        assert_eq!(gate.active(), 2);
        drop(first);
        assert_eq!(gate.active(), 2);
        drop(second);
        drop(third);
        assert_eq!(gate.active(), 0);
        assert_eq!(gate.active_from(a), 0);
    }

    #[test]
    fn throttle_blocks_until_the_window_ends() {
        let throttle = FailureThrottle::new(3, 1_000, 2);
        for t in 0..3 {
            assert!(!throttle.is_throttled("a", t));
            throttle.register_failure("a", t);
        }
        assert!(throttle.is_throttled("a", 999));
        assert!(!throttle.is_throttled("a", 1_000));
        throttle.register_failure("b", 10);
        // Cheio: "c" entra no lugar de "b" (o bloqueado fica).
        throttle.register_failure("c", 20);
        assert_eq!(throttle.count(), 2);
        assert!(throttle.is_throttled("a", 500));
        throttle.reset("a");
        assert!(!throttle.is_throttled("a", 500));
        // Uma falha depois da janela recomeça a contagem.
        throttle.register_failure("c", 2_000);
        throttle.register_failure("c", 2_001);
        assert!(!throttle.is_throttled("c", 2_002));
    }
}
