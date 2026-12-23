//! Um segundo PC para os testes: a sala inteira, com a pasta de dados dela, só dentro desta máquina (127.0.0.1). Não
//! prova que o Radmin ou o Tailscale funcionam: prova que os dois lados se entendem.

use super::server::Server;
use super::service::{Network, News, RoomService, RoomSetup};
use screenflow_media::sticker_library::StickerLibrary;
use screenflow_settings::settings::{AppSettings, SettingsStore};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Um PC com a pasta de dados dele e a sala aberta só dentro desta máquina.
pub struct Pc {
    pub service: RoomService,
    pub store: SettingsStore,
    pub folder: PathBuf,
    pub wakes: Arc<AtomicU32>,
    pub news: Vec<News>,
    /// O chat está na frente de quem usa este PC.
    pub front: bool,
}

impl Pc {
    pub fn open(name: &str, prepare: impl FnOnce(&mut AppSettings)) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!("screenflow-sala-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&folder);
        let mut store = SettingsStore::open(&folder.join("settings.json"));
        store.current.device_name = name.into();
        prepare(&mut store.current);
        Self::start(folder, store)
    }

    /// Um PC que sabe conversar em particular (com chave de identidade), como um de verdade.
    pub fn with_identity(name: &str) -> Self {
        let mut pc = Self::open(name, |_| {});
        let key = crate::room::direct::DirectService::open(super::service::self_id(&pc.store.current), &pc.folder, &mut pc.store).public_key();
        assert!(key.is_some());
        pc.service.stop(&pc.store.current);
        let (folder, store) = (pc.folder.clone(), SettingsStore::open(&pc.folder.join("settings.json")));
        // A pasta continua: quem limpa é o PC novo.
        std::mem::forget(pc);
        Self::start_as(folder, store, key)
    }

    pub fn start(folder: PathBuf, store: SettingsStore) -> Self {
        Self::start_as(folder, store, None)
    }

    fn start_as(folder: PathBuf, mut store: SettingsStore, identity_key: Option<String>) -> Self {
        let wakes = Arc::new(AtomicU32::new(0));
        let count = wakes.clone();
        let setup = RoomSetup {
            network: Network::Loopback,
            version: "2.0.0".into(),
            data: folder.clone(),
            stickers: Arc::new(StickerLibrary::new(folder.join("figurinhas"))),
            identity_key,
            routes: Default::default(),
            speaker: None,
            microphone: None,
            wake: Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        };
        let service = RoomService::new(setup, &mut store);
        assert!(service.active().is_available(), "{:?}", service.active().error());
        Pc { service, store, folder, wakes, news: Vec::new(), front: true }
    }

    /// Chama o outro PC, como "adicionar pelo IP".
    pub fn call(&self, other: &RoomService) {
        self.service.active().room().unwrap().add_manual_peer(Ipv4Addr::LOCALHOST.into(), other.port());
    }

    pub fn poll(&mut self) {
        let news = self.service.poll(&mut self.store, self.front);
        self.news.extend(news);
    }

    pub fn server(&mut self) -> &mut Server {
        self.service.active_mut()
    }

    pub fn names(&self) -> Vec<&str> {
        self.service.active().people().iter().map(|p| p.name.as_str()).collect()
    }

    pub fn channels(&self) -> Vec<&str> {
        self.service.active().text_channels().map(|row| row.channel.name.as_str()).collect()
    }

    pub fn texts(&self) -> Vec<&str> {
        self.service.active().current().talk.messages().iter().map(|m| m.text.as_str()).collect()
    }

    pub fn saved(&self) -> AppSettings {
        SettingsStore::open(&self.folder.join("settings.json")).current
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.service.stop(&self.store.current);
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Roda os dois PCs até acontecer (as salas respondem de outras threads).
pub fn until(what: &str, a: &mut Pc, b: &mut Pc, done: impl Fn(&Pc, &Pc) -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    loop {
        a.poll();
        b.poll();
        if done(a, b) {
            return;
        }
        assert!(Instant::now() < limit, "não aconteceu: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn meet(a: &mut Pc, b: &mut Pc) {
    a.call(&b.service);
    until("os dois se verem", a, b, |a, b| !a.names().is_empty() && !b.names().is_empty());
}
