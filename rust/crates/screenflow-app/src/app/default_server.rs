//! O servidor do ScreenFlow, que vem com o instalador oficial (ver `build.rs`). Tudo passa por ele.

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
    // Só pelo servidor: a cópia sempre vai por ele, e a aprovação (que só existe na conexão direta) sai.
    current.transmit_via_server = true;
    current.approve_each_viewer = false;
}

/// Todo servidor criado fala só pelo servidor do ScreenFlow, nunca direto de um PC para o outro.
pub(super) fn spaces_only_through_server(data: &std::path::Path, store: &SettingsStore) {
    if store.current.server_role != ServerRole::Join {
        return;
    }
    let only = screenflow_net::local_networks::RELAY_ONLY;
    let mut list = screenflow_room::space_store::SpaceStore::open(data.join("servers.json"));
    let others: Vec<_> = list.spaces().iter().filter(|space| space.adapter.as_deref() != Some(only) || !space.manual_peers.is_empty()).map(|space| space.id).collect();
    if others.is_empty() {
        return;
    }
    for id in others {
        if let Some(space) = list.find_mut(id) {
            space.adapter = Some(only.to_owned());
            space.manual_peers.clear();
        }
    }
    if !list.save() {
        screenflow_room::log::warn("Os servidores não foram passados para o servidor do ScreenFlow.");
    }
}

/// No instalador oficial, todo mundo fica no servidor que veio com ele: quem estava sem servidor, com o próprio ou em
/// outro endereço passa para ele.
pub(super) fn use_official_server(store: &mut SettingsStore) {
    apply(store, &plain(ADDRESS), &plain(PASSWORD));
}

fn apply(store: &mut SettingsStore, address: &str, password: &str) {
    if address.is_empty() {
        return;
    }
    let password = (!password.is_empty()).then(|| password.to_owned());
    let current = &store.current;
    if current.server_role == ServerRole::Join && current.server_address.as_deref() == Some(address) && current.server_password == password {
        return;
    }
    store.current.server_role = ServerRole::Join;
    store.current.server_address = Some(address.to_owned());
    store.current.server_password = password;
    if let Err(error) = store.save() {
        screenflow_room::log::warn(&format!("O servidor que veio com o instalador não foi guardado: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_goes_to_the_official_server() {
        let folder = std::env::temp_dir().join(format!("sf-servidor-padrao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.json");
        let mut new = SettingsStore::open(&path);
        apply(&mut new, "exemplo.invalido", "senha de teste");
        let mut used = SettingsStore::open(&path);
        assert_eq!((used.current.server_role, used.current.server_address.as_deref()), (ServerRole::Join, Some("exemplo.invalido")));
        apply(&mut used, "outro.invalido", "");
        assert_eq!(used.current.server_address.as_deref(), Some("outro.invalido"));
        assert_eq!(used.current.server_password, None);
        used.current.server_role = ServerRole::None;
        used.save().unwrap();
        let mut again = SettingsStore::open(&path);
        apply(&mut again, "outro.invalido", "");
        assert_eq!(again.current.server_address.as_deref(), Some("outro.invalido"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
