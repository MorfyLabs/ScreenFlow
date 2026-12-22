//! As regras do Firewall do Windows (`FirewallManager.cs`): vê se existem e, quando a pessoa pede, cria com uma elevação
//! só. O instalador já cria as mesmas regras; aqui é para quem recusou na instalação, mudou as portas ou ligou o servidor.

use crate::shell::{RunError, run_hidden_as_admin};
use screenflow_net::firewall::{self, FirewallRule, LEGACY_APPLICATION_RULE};
use screenflow_room::log;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

fn system(program: &str) -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32").join(program)
}

fn exists(name: &str) -> bool {
    // CREATE_NO_WINDOW: sem a janela preta piscando.
    let result = Command::new(system("netsh.exe"))
        .raw_arg(format!("advfirewall firewall show rule name=\"{name}\""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
    match result {
        Ok(status) => status.success(),
        Err(error) => {
            log::warn(&format!("Não foi possível consultar o firewall: {error}"));
            false
        }
    }
}

/// Todas as regras existem. Demora um pouco: chame fora da thread da tela.
pub fn rules_exist(rules: &[FirewallRule]) -> bool {
    rules.iter().all(|rule| exists(&rule.name))
}

/// A regra geral das versões antigas (qualquer porta) ainda está lá.
pub fn legacy_rule_exists() -> bool {
    exists(LEGACY_APPLICATION_RULE)
}

/// Cria (ou recria) as regras e apaga a geral antiga; com `server`, também as do servidor deste PC (sem, apaga as dele).
/// Falso se a pessoa recusou a permissão ou algo não deu certo.
pub fn create_rules(app: &[FirewallRule], server: Option<&[FirewallRule]>) -> bool {
    let script = std::env::current_exe().map_err(|error| error.to_string()).and_then(|program| {
        firewall::script(app, server, &program.to_string_lossy()).map_err(|error| error.0)
    });
    let script = match script {
        Ok(script) => script,
        Err(error) => {
            log::error(&format!("Falha ao criar regras do firewall: {error}"));
            return false;
        }
    };
    match run_hidden_as_admin(&system("cmd.exe"), &format!("/c {script}"), &AtomicBool::new(false)) {
        Ok(_) => {
            let ok = rules_exist(app) && server.is_none_or(rules_exist) && !legacy_rule_exists();
            log::info(if ok { "Regras do firewall criadas." } else { "Regras do firewall não foram confirmadas." });
            ok
        }
        Err(RunError::Refused | RunError::Cancelled) => {
            log::warn("A pessoa recusou a permissão para criar as regras do firewall.");
            false
        }
        Err(RunError::Windows(code)) => {
            log::error(&format!("Falha ao criar regras do firewall: erro {code} do Windows."));
            false
        }
    }
}
