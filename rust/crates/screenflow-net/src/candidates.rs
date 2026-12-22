//! A conexão que se ajusta sozinha (`ConnectionCandidates.cs`, desde a 1.6.0): quem transmite atende em todas as redes
//! dele (Radmin, Tailscale, rede local) e anuncia todos os IPs; quem assiste tenta primeiro os da rede que também tem,
//! um pouco depois os outros, e fica com o primeiro que conectar. Ninguém precisa escolher a rede.

use crate::local_networks::{self, LocalNetworkAddress, NetworkKind};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Quanto esperar antes de tentar o próximo endereço (como o "Happy Eyeballs" dos navegadores).
pub const DEFAULT_STAGGER: Duration = Duration::from_millis(300);

fn same_subnet_24(a: Ipv4Addr, b: Ipv4Addr) -> bool {
    a.octets()[..3] == b.octets()[..3]
}

/// A ordem de tentativa: o que funcionou da última vez, depois os endereços de uma rede que este PC também tem ligada
/// (Tailscale com Tailscale, depois Radmin com Radmin, depois a mesma rede local), depois o resto, sem repetir. Só
/// IPv4; no empate fica a ordem de quem anunciou (o endereço principal dele primeiro).
pub fn order(host_addresses: &[IpAddr], local: &[LocalNetworkAddress], last_worked: Option<IpAddr>) -> Vec<Ipv4Addr> {
    let mut candidates: Vec<Ipv4Addr> = Vec::new();
    for address in host_addresses {
        if let IpAddr::V4(v4) = address
            && !v4.is_unspecified()
            && !v4.is_broadcast()
            && !candidates.contains(v4)
        {
            candidates.push(*v4);
        }
    }
    let up: Vec<&LocalNetworkAddress> = local.iter().filter(|l| l.is_up).collect();
    let has = |kind: NetworkKind| up.iter().any(|l| l.kind == kind);
    let score = |address: Ipv4Addr| -> i32 {
        if last_worked == Some(IpAddr::V4(address)) {
            return 0;
        }
        if address.is_loopback() {
            return 1;
        }
        let kind = local_networks::classify(None, None, IpAddr::V4(address));
        if kind == NetworkKind::Tailscale && has(kind) {
            return 2;
        }
        if kind == NetworkKind::Radmin && has(kind) {
            return 3;
        }
        if kind == NetworkKind::Local && up.iter().any(|l| l.kind == NetworkKind::Local && same_subnet_24(l.address, address)) {
            return 4;
        }
        if kind == NetworkKind::Local && has(NetworkKind::Local) {
            return 5;
        }
        if kind == NetworkKind::Other { 7 } else { 6 }
    };
    candidates.sort_by_key(|a| score(*a)); // estável, como o OrderBy
    candidates
}

/// Por que nenhum endereço conectou.
#[derive(Debug)]
pub enum RaceError<E> {
    /// Nenhum endereço para tentar.
    NoCandidates,
    /// Quem pediu desistiu.
    Cancelled,
    /// O erro do primeiro endereço da lista que falhou (o mais provável), para a mensagem continuar fazendo sentido.
    Failed(E),
}

/// Tenta conectar em cada endereço, começando o próximo depois de `stagger` (ou na hora, se o anterior falhar), e
/// devolve o primeiro que der certo. Os que conectarem depois são descartados (fechados ao sair de cena). A função de
/// conexão recebe um sinal que fica ligado quando a corrida acabou ou foi cancelada.
pub fn race<T, E>(
    candidates: &[Ipv4Addr],
    connect: impl Fn(Ipv4Addr, &AtomicBool) -> Result<T, E> + Send + Sync + 'static,
    stagger: Duration,
    cancel: &AtomicBool,
) -> Result<(T, Ipv4Addr), RaceError<E>>
where
    T: Send + 'static,
    E: Send + 'static,
{
    if candidates.is_empty() {
        return Err(RaceError::NoCandidates);
    }
    if candidates.len() == 1 {
        return connect(candidates[0], cancel).map(|c| (c, candidates[0])).map_err(RaceError::Failed);
    }
    let connect = Arc::new(connect);
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::channel::<(usize, Result<T, E>)>();
    let mut errors: Vec<Option<E>> = (0..candidates.len()).map(|_| None).collect();
    let mut next = 0;
    let mut running = 0;
    let poll = Duration::from_millis(20);
    let finish = |stop: &AtomicBool| stop.store(true, Ordering::SeqCst);
    loop {
        if cancel.load(Ordering::SeqCst) {
            finish(&stop);
            return Err(RaceError::Cancelled);
        }
        if next < candidates.len() {
            let (index, address) = (next, candidates[next]);
            next += 1;
            running += 1;
            let (connect, stop, sender) = (connect.clone(), stop.clone(), sender.clone());
            std::thread::spawn(move || {
                let result = connect(address, &stop);
                // Se a corrida já acabou, ninguém recebe: a conexão é descartada aqui.
                let _ = sender.send((index, result));
            });
        }
        if running == 0 {
            break;
        }
        let deadline = (next < candidates.len()).then(|| Instant::now() + stagger);
        // Espera um resultado, o fim do intervalo (hora de tentar o próximo) ou o cancelamento.
        let outcome = loop {
            if cancel.load(Ordering::SeqCst) {
                finish(&stop);
                return Err(RaceError::Cancelled);
            }
            let wait = match deadline {
                Some(at) => {
                    let now = Instant::now();
                    if now >= at {
                        break None;
                    }
                    (at - now).min(poll)
                }
                None => poll,
            };
            match receiver.recv_timeout(wait) {
                Ok(result) => break Some(result),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        let Some((index, result)) = outcome else { continue };
        running -= 1;
        match result {
            Ok(connection) => {
                finish(&stop);
                return Ok((connection, candidates[index]));
            }
            // Este falhou: o próximo começa na hora (o laço não espera o intervalo).
            Err(error) => errors[index] = Some(error),
        }
    }
    finish(&stop);
    match errors.into_iter().flatten().next() {
        Some(error) => Err(RaceError::Failed(error)),
        None => Err(RaceError::NoCandidates),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn v4(text: &str) -> Ipv4Addr {
        text.parse().unwrap()
    }

    #[test]
    fn first_that_connects_wins() {
        let list = [v4("26.0.0.1"), v4("100.64.0.1"), v4("192.168.0.2")];
        // O primeiro demora, o segundo conecta.
        let started = Arc::new(Mutex::new(Vec::new()));
        let log = started.clone();
        let result = race(
            &list,
            move |address, stop| {
                log.lock().unwrap().push(address);
                if address == v4("26.0.0.1") {
                    while !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err("cancelado")
                } else if address == v4("100.64.0.1") {
                    Ok(address)
                } else {
                    Err("não devia chegar aqui tão cedo")
                }
            },
            Duration::from_millis(50),
            &AtomicBool::new(false),
        );
        assert_eq!(result.unwrap().1, v4("100.64.0.1"));
        assert_eq!(started.lock().unwrap()[..2], [v4("26.0.0.1"), v4("100.64.0.1")]);
    }

    #[test]
    fn a_failure_starts_the_next_at_once() {
        let list = [v4("10.0.0.1"), v4("10.0.0.2")];
        let begin = Instant::now();
        let result = race(&list, |address, _| if address == v4("10.0.0.1") { Err(1) } else { Ok(()) }, Duration::from_secs(5), &AtomicBool::new(false));
        assert_eq!(result.unwrap().1, v4("10.0.0.2"));
        assert!(begin.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn reports_the_error_of_the_first_address() {
        let list = [v4("10.0.0.1"), v4("10.0.0.2"), v4("10.0.0.3")];
        let result: Result<((), Ipv4Addr), RaceError<u8>> = race(
            &list,
            |address, _| {
                // O primeiro falha por último.
                if address == v4("10.0.0.1") {
                    std::thread::sleep(Duration::from_millis(60));
                }
                Err(address.octets()[3])
            },
            Duration::from_millis(1),
            &AtomicBool::new(false),
        );
        assert!(matches!(result, Err(RaceError::Failed(1))));
        let empty: Result<((), Ipv4Addr), RaceError<u8>> = race(&[], |_, _| Ok(()), DEFAULT_STAGGER, &AtomicBool::new(false));
        assert!(matches!(empty, Err(RaceError::NoCandidates)));
    }

    #[test]
    fn cancelling_stops_the_race() {
        let list = [v4("10.0.0.1"), v4("10.0.0.2")];
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            flag.store(true, Ordering::SeqCst);
        });
        let result: Result<((), Ipv4Addr), RaceError<()>> = race(
            &list,
            |_, stop| {
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(())
            },
            Duration::from_millis(5),
            &cancel,
        );
        assert!(matches!(result, Err(RaceError::Cancelled)));
    }
}
