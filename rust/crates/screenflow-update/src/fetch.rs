//! Baixar um arquivo pequeno da internet (as buscas e os GIFs do KLIPY), só dos servidores que `trusted` aceita.

use crate::updater::{GetError, TrustPolicy, agent_with, get_trusted};
use std::io::Read;
use std::time::Duration;

/// Por que não baixou.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// O endereço (ou para onde ele mandou) não é dos aceitos.
    Untrusted,
    /// Sem conexão, ou ela caiu no meio.
    Network,
    TooLarge,
}

/// Baixa `url`, até `max` bytes. Devolve também o código da resposta.
pub fn get(user_agent: &str, url: &str, max: u64, trusted: TrustPolicy) -> Result<(u16, Vec<u8>), FetchError> {
    let mut response = get_trusted(&agent_with(user_agent, Duration::from_secs(20)), url, trusted).map_err(|error| match error {
        GetError::Untrusted => FetchError::Untrusted,
        GetError::Network(_) => FetchError::Network,
    })?;
    let mut data = Vec::new();
    response.body_mut().as_reader().take(max + 1).read_to_end(&mut data).map_err(|_| FetchError::Network)?;
    if data.len() as u64 > max { Err(FetchError::TooLarge) } else { Ok((response.status().as_u16(), data)) }
}
