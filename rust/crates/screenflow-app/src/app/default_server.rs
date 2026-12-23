//! O servidor com que uma instalação nova já vem conectada (só no instalador oficial; ver `build.rs`).

use screenflow_settings::settings::{ServerRole, SettingsStore};

include!(concat!(env!("OUT_DIR"), "/default_server.rs"));

fn plain(scrambled: &[u8]) -> String {
    let bytes: Vec<u8> = scrambled.iter().enumerate().map(|(i, b)| b ^ KEY[i % KEY.len()]).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

/// Só num PC novo (sem configurações ainda): quem já usa o ScreenFlow fica como está.
pub(super) fn connect_new_install(store: &mut SettingsStore) {
    apply(store, &plain(ADDRESS), &plain(PASSWORD));
}

fn apply(store: &mut SettingsStore, address: &str, password: &str) {
    if !store.is_first_run || address.is_empty() {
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
    fn only_a_new_install_is_connected() {
        let folder = std::env::temp_dir().join(format!("sf-servidor-padrao-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.json");
        let mut new = SettingsStore::open(&path);
        apply(&mut new, "exemplo.invalido", "senha de teste");
        let mut used = SettingsStore::open(&path);
        assert_eq!((used.current.server_role, used.current.server_address.as_deref()), (ServerRole::Join, Some("exemplo.invalido")));
        used.current.server_role = ServerRole::None;
        used.save().unwrap();
        let mut again = SettingsStore::open(&path);
        apply(&mut again, "outro.invalido", "");
        assert_eq!(again.current.server_role, ServerRole::None);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
