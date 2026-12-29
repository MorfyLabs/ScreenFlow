//! O servidor com que uma instalação nova já vem conectada (só no instalador oficial; ver `build.rs`).

use screenflow_settings::settings::{ServerRole, SettingsStore};

include!(concat!(env!("OUT_DIR"), "/default_server.rs"));

fn plain(scrambled: &[u8]) -> String {
    let bytes: Vec<u8> = scrambled.iter().enumerate().map(|(i, b)| b ^ KEY[i % KEY.len()]).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

/// Está no servidor que veio com o instalador.
pub(super) fn is_official(store: &SettingsStore) -> bool {
    let address = plain(ADDRESS);
    !address.is_empty() && store.current.server_role == ServerRole::Join && store.current.server_address.as_deref() == Some(address.as_str())
}

/// As opções que saíram da tela voltam ao padrão: quem tinha mexido não teria mais como desfazer.
pub(super) fn reset_hidden_options(store: &mut SettingsStore) {
    let defaults = screenflow_settings::settings::AppSettings::default();
    let current = &mut store.current;
    current.preferred_encoder = defaults.preferred_encoder;
    current.gpu_video_renderer = defaults.gpu_video_renderer;
    current.adaptive_quality = defaults.adaptive_quality;
    current.run_as_admin = defaults.run_as_admin;
    current.preferred_network = defaults.preferred_network;
}

/// Uma vez: no servidor oficial, os servidores que estavam no automático passam a falar só por ele.
pub(super) fn prefer_official_server(data: &std::path::Path, store: &SettingsStore) {
    let done = data.join("rede-so-servidor.txt");
    if done.exists() || !is_official(store) {
        return;
    }
    let mut list = screenflow_room::space_store::SpaceStore::open(data.join("servers.json"));
    let automatic: Vec<_> = list.spaces().iter().filter(|space| space.adapter.is_none()).map(|space| space.id).collect();
    for id in automatic {
        if let Some(space) = list.find_mut(id) {
            space.adapter = Some(screenflow_net::local_networks::RELAY_ONLY.to_owned());
        }
    }
    if list.spaces().is_empty() || list.save() {
        let _ = std::fs::write(done, "1");
    }
}

/// Num PC novo e em quem está "sem servidor": quem usa um servidor próprio fica como está.
pub(super) fn connect_new_install(store: &mut SettingsStore) {
    apply(store, &plain(ADDRESS), &plain(PASSWORD));
}

fn apply(store: &mut SettingsStore, address: &str, password: &str) {
    let free = store.is_first_run || store.current.server_role == ServerRole::None;
    if !free || address.is_empty() {
        return;
    }
    store.current.server_role = ServerRole::Join;
    store.current.server_address = Some(address.to_owned());
    store.current.server_password = (!password.is_empty()).then(|| password.to_owned());
    if let Err(error) = store.save() {
        screenflow_room::log::warn(&format!("O servidor que veio com o instalador não foi guardado: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_has_no_server_is_connected() {
        let folder = std::env::temp_dir().join(format!("sf-servidor-padrao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.json");
        let mut new = SettingsStore::open(&path);
        apply(&mut new, "exemplo.invalido", "senha de teste");
        let mut used = SettingsStore::open(&path);
        assert_eq!((used.current.server_role, used.current.server_address.as_deref()), (ServerRole::Join, Some("exemplo.invalido")));
        apply(&mut used, "outro.invalido", "");
        assert_eq!(used.current.server_address.as_deref(), Some("exemplo.invalido"));
        used.current.server_role = ServerRole::None;
        used.save().unwrap();
        let mut again = SettingsStore::open(&path);
        apply(&mut again, "outro.invalido", "");
        assert_eq!(again.current.server_address.as_deref(), Some("outro.invalido"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
