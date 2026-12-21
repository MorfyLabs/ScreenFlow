//! O que só o sistema faz (som, registro, abrir uma página, rodar o instalador), atrás de um contrato: o app inteiro roda
//! nos testes com um Windows de mentira, e no PC com o de verdade (`platform_win.rs`).

use crate::pages::settings::Device;
use screenflow_net::local_networks::LocalNetworkAddress;
use screenflow_update::updater::UpdateError;
use std::path::Path;

pub trait Platform {
    /// "Abrir o ScreenFlow junto com o Windows" está ligado para esta cópia.
    fn starts_with_windows(&self) -> bool;
    /// Liga ou desliga; devolve o problema em uma frase.
    fn set_starts_with_windows(&self, on: bool) -> Option<String>;
    fn microphones(&self) -> Vec<Device>;
    fn speakers(&self) -> Vec<Device>;
    /// As redes ligadas deste PC.
    fn networks(&self) -> Vec<LocalNetworkAddress>;
    /// Abre uma página no navegador ou uma pasta no Explorador de Arquivos.
    fn open(&self, target: &str) -> Result<(), String>;
    /// Roda o instalador da versão nova (ele fecha este programa e abre a versão nova no fim).
    fn launch_installer(&self, path: &Path) -> Result<(), UpdateError>;
}
