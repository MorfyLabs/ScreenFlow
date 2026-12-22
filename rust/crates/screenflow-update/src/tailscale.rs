//! Instala e liga o Tailscale pelo ScreenFlow (`TailscaleInstaller` e `TailscaleCli.UpAsync` da 1.8.5): o MSI mais novo da
//! página oficial, com o SHA-256 publicado e a assinatura digital conferidos. Nunca usa chave de autenticação: quando falta
//! entrar na conta, o próprio Tailscale dá o link do login, que abre no navegador da pessoa.

use crate::APP_NAME;
use crate::release::Version;
use crate::updater::agent;
use crate::vendor::{self, Step, Vendor, VendorError};
use screenflow_net::{tailscale, tailscale_cli};
use screenflow_room::log;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use ureq::Agent;

const TAILSCALE: Vendor =
    Vendor { product: "Tailscale", publisher: tailscale::PUBLISHER, min: tailscale::MIN_BYTES as u64, max: tailscale::MAX_BYTES as u64 };
/// Quanto a pessoa tem para entrar na conta pelo navegador.
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);
const MAX_OUTPUT: usize = 16_384;

fn find(agent: &Agent) -> (String, String) {
    let arch = tailscale::architecture();
    match vendor::page(agent, tailscale::PACKAGES_PAGE).and_then(|html| tailscale::find_installer(&html, tailscale::PACKAGES_PAGE, arch)) {
        Some(link) => (link.absolute.clone(), tailscale::version_of(&link)),
        None => {
            log::warn("A página de pacotes do Tailscale não abriu ou não tem o link do MSI: usando a última versão conhecida.");
            (tailscale::known_installer(arch), tailscale::KNOWN_VERSION.into())
        }
    }
}

fn msiexec() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    windows.join("System32").join("msiexec.exe")
}

/// Baixa, confere e instala. `unattended` no PC servidor: fica ligado mesmo sem ninguém logado no Windows. Demora: chame
/// fora da thread da tela.
pub fn install(current: Version, unattended: bool, cancel: &AtomicBool, step: &mut dyn FnMut(Step)) -> Result<(), VendorError> {
    step(Step::text("Procurando a versão mais nova do Tailscale…"));
    let agent = agent(&format!("{APP_NAME}/{current}"));
    let (url, version) = find(&agent);
    let path = TAILSCALE.temporary("tailscale", &format!("tailscale-setup-{version}-{}.msi", tailscale::architecture()))?;
    let result = TAILSCALE.download(&agent, &url, &path, &version, cancel, step).and_then(|hash| {
        // O SHA-256 que a página publica ao lado do MSI (a assinatura digital é conferida depois, de qualquer jeito).
        match vendor::page(&agent, &format!("{url}.sha256")).and_then(|text| tailscale::parse_sha256(&text)) {
            Some(expected) if expected != hash => {
                return Err(VendorError::Failed("O MSI do Tailscale baixado não bate com o SHA-256 publicado. Ele foi apagado por segurança.".into()));
            }
            Some(_) => {}
            None => log::warn("SHA-256 do Tailscale não baixou: fica só a assinatura digital."),
        }
        let arguments = tailscale::silent_arguments(&path.to_string_lossy(), unattended);
        let code = TAILSCALE.run(&path, Some(&msiexec()), &arguments, cancel, step)?;
        tailscale::explain_exit_code(code).map_or(Ok(()), |problem| Err(VendorError::Failed(problem)))
    });
    vendor::try_delete(&path);
    result
}

/// O programa com o ícone perto do relógio, onde se entra e sai da conta.
pub fn app() -> Option<PathBuf> {
    let app = tailscale_cli::find()?.with_file_name("tailscale-ipn.exe");
    app.is_file().then_some(app)
}

/// Liga o Tailscale (`tailscale up`). Se faltar entrar na conta, `login` recebe o link e a espera continua até a pessoa
/// entrar.
pub fn up(unattended: bool, cancel: &AtomicBool, login: &mut dyn FnMut(String)) -> Result<(), VendorError> {
    const NOT_OPEN: &str = "O Tailscale não abriu. Ligue pelo ícone do Tailscale, perto do relógio.";
    let failed = |text: &str| Err(VendorError::Failed(text.into()));
    let Some(cli) = tailscale_cli::find() else { return failed("O Tailscale não está instalado neste PC.") };
    let mut command = Command::new(cli);
    command.arg("up").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if unattended && cfg!(windows) {
        command.arg("--unattended");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: sem a janela preta piscando.
        command.creation_flags(0x0800_0000);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            log::warn(&format!("tailscale up não abriu: {error}"));
            return failed(NOT_OPEN);
        }
    };
    let (sender, lines) = channel::<String>();
    let pipes: [Option<Box<dyn Read + Send>>; 2] =
        [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)];
    for pipe in pipes.into_iter().flatten() {
        let sender = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                if sender.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                    return;
                }
            }
        });
    }
    drop(sender);
    let limit = Instant::now() + LOGIN_WAIT;
    let (mut output, mut opened) = (String::new(), false);
    let mut read = |line: String, opened: &mut bool| {
        if !*opened && let Some(url) = tailscale::find_login_url(&line).filter(|url| tailscale::is_login_url(Some(url))) {
            *opened = true;
            login(url);
        }
        if output.len() < MAX_OUTPUT {
            output.push_str(&line);
            output.push('\n');
        }
    };
    let status = loop {
        match lines.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => read(line, &mut opened),
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout) => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => return failed(NOT_OPEN),
        }
        let cancelled = cancel.load(Ordering::SeqCst);
        if cancelled || Instant::now() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return match (cancelled, opened) {
                (true, _) => Err(VendorError::Cancelled),
                (_, true) => failed("O login do Tailscale não terminou a tempo. Entre na sua conta pelo navegador e clique em Tentar de novo."),
                _ => failed("O Tailscale não respondeu. Ligue pelo ícone do Tailscale, perto do relógio."),
            };
        }
    };
    if status.success() {
        return Ok(());
    }
    while let Ok(line) = lines.recv_timeout(Duration::from_millis(200)) {
        read(line, &mut opened);
    }
    log::info(&format!("tailscale up terminou com o código {:?}.", status.code()));
    failed(if output.to_ascii_lowercase().contains("non-default flags") {
        // A pessoa já configurou o Tailscale do jeito dela: o ScreenFlow não mexe nisso.
        "O Tailscale deste PC tem configurações próprias, então o ScreenFlow não liga por você. Ligue pelo ícone do Tailscale, perto do relógio."
    } else {
        "O Tailscale não ligou. Ligue pelo ícone do Tailscale, perto do relógio."
    })
}
