//! O servidor ScreenFlow (1.4.1): um PC (Linux ou Windows) onde todo mundo se conecta, em vez de cada um se ligar com
//! cada outro. A tela de quem transmite vai uma vez para o servidor e ele manda para cada pessoa que assiste; o chat, a
//! voz e os canais passam por ele e ficam guardados nele. Porta de `ScreenFlow.Core/Server` e `ScreenFlow.Server`.

pub mod options;
pub mod channel_store;
pub mod track_cache;
pub mod room_relay;
pub mod stream_relay;
pub mod server;

use std::sync::{Arc, Mutex};

/// Quem quer saber que algo mudou (alguém entrou ou saiu, uma transmissão começou ou acabou, os canais mudaram). Os
/// avisos vêm de threads do servidor, nunca de uma thread de interface.
#[derive(Clone, Default)]
pub struct Listeners(Arc<Mutex<Vec<(u64, Listener)>>>);

type Listener = Arc<dyn Fn() + Send + Sync>;

impl Listeners {
    pub fn subscribe(&self, listener: impl Fn() + Send + Sync + 'static) -> u64 {
        let mut list = self.0.lock().unwrap();
        let id = list.last().map_or(1, |(id, _)| id + 1);
        list.push((id, Arc::new(listener)));
        id
    }

    pub fn unsubscribe(&self, id: u64) {
        self.0.lock().unwrap().retain(|(i, _)| *i != id);
    }

    pub fn notify(&self) {
        let list: Vec<_> = self.0.lock().unwrap().iter().map(|(_, l)| l.clone()).collect();
        for listener in list {
            listener();
        }
    }
}
