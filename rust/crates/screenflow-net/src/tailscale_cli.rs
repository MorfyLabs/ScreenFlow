//! O programa `tailscale` deste PC (`TailscaleCli`, desde a 1.4.1): onde ele está e o estado dele agora
//! (`tailscale status --json`). Nunca usa chave de autenticação.

use crate::tailscale::TailscaleStatus;
use std::io::Read;
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const STATUS_TIME: Duration = Duration::from_secs(6);
/// No máximo tantos PCs do Tailscale recebem a presença direto.
const MAX_DIRECT_PEERS: usize = 64;

/// O tailscale.exe (Windows) ou tailscale (Linux); nada se o Tailscale não está instalado.
pub fn find() -> Option<PathBuf> {
    let name = if cfg!(windows) { "tailscale.exe" } else { "tailscale" };
    let programs = ["ProgramFiles", "ProgramFiles(x86)"].into_iter().filter(|_| cfg!(windows)).filter_map(std::env::var_os);
    let installed = programs.map(|root| PathBuf::from(root).join("Tailscale").join(name));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path: Vec<PathBuf> = std::env::split_paths(&path).filter(|folder| folder.is_absolute()).map(|folder| folder.join(name)).collect();
    installed.chain(on_path).find(|file| file.is_file())
}

/// O estado do Tailscale agora (nada se não está instalado ou não respondeu). Demora: chamar fora da thread da tela.
pub fn status() -> Option<TailscaleStatus> {
    let mut command = Command::new(find()?);
    command.args(["status", "--json"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: sem a janela preta piscando.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().ok()?;
    let mut output = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        output.read_to_end(&mut text).ok().map(|_| text)
    });
    let limit = Instant::now() + STATUS_TIME;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = reader.join().ok()??;
    TailscaleStatus::parse(&String::from_utf8_lossy(&text))
}

/// Os PCs com Windows ligados agora na rede do Tailscale: ele não repassa broadcast, então a sala chama cada um direto.
pub fn online_peers() -> Vec<IpAddr> {
    let Some(status) = status().filter(TailscaleStatus::running) else { return Vec::new() };
    let mut result: Vec<IpAddr> = Vec::new();
    for peer in status.peers.iter().filter(|p| p.online && (p.os.is_empty() || p.os.eq_ignore_ascii_case("windows"))) {
        let address = IpAddr::V4(peer.address);
        if !result.contains(&address) {
            result.push(address);
        }
    }
    result.truncate(MAX_DIRECT_PEERS);
    result
}
