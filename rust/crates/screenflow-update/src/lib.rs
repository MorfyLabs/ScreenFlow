//! Atualização pelo próprio app, como na versão em C# 1.8.5 (`ScreenFlow.Core.Updates`): a leitura da resposta de
//! `/repos/{dono}/{repositório}/releases/latest` do GitHub, a comparação de versões e as regras de segurança do download
//! (só HTTPS de servidores do GitHub, SHA-256 obrigatório e tamanho conferido).

#[cfg(windows)]
pub mod authenticode;
pub mod fetch;
#[cfg(windows)]
pub mod firewall;
pub mod gamepad_driver;
pub mod integrity;
pub mod radmin;
pub mod release;
pub mod repair;
#[cfg(windows)]
mod shell;
pub mod speech_model;
pub mod elevation;
pub mod tailscale;
pub mod updater;
pub mod vendor;

/// O nome do app (pasta de dados, User-Agent, pasta temporária da atualização).
pub const APP_NAME: &str = "ScreenFlow";

/// O repositório oficial. Já se chamou KaykyFerro/ScreenFlow e Morfy3D/ScreenFlow (a versão em C# 1.8.5 ainda pergunta
/// pelo segundo): o GitHub redireciona os nomes antigos, então o atualizador segue o redirecionamento.
pub const GITHUB_OWNER: &str = "MorfyLabs";
pub const GITHUB_REPOSITORY: &str = "ScreenFlow";

/// Onde o app pergunta qual é o último release.
pub const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/MorfyLabs/ScreenFlow/releases/latest";

/// A página dos releases (o botão "Ver no GitHub").
pub const RELEASES_PAGE: &str = "https://github.com/MorfyLabs/ScreenFlow/releases";

/// O guia do servidor ScreenFlow.
pub const SERVER_GUIDE_URL: &str = "https://github.com/MorfyLabs/ScreenFlow/blob/main/docs/SERVIDOR.md";

/// Os argumentos do instalador silencioso: ele fecha este processo e abre a versão nova no fim.
pub const INSTALLER_ARGUMENTS: &str = "/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_follow_the_repository() {
        assert_eq!(LATEST_RELEASE_URL, format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPOSITORY}/releases/latest"));
        assert_eq!(RELEASES_PAGE, format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPOSITORY}/releases"));
        assert_eq!(SERVER_GUIDE_URL, format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPOSITORY}/blob/main/docs/SERVIDOR.md"));
    }
}
