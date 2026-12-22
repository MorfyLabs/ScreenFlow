//! O que o instalador pede ao ScreenFlow (1.4.1) e a linha de "abrir junto com o Windows" (1.7.3). Porta de
//! `StartupOptions.cs` e `WindowsStartup.cs`.

use screenflow_media::fmt;
use screenflow_net::local_networks;
use screenflow_room::{server, text};

use crate::settings::{AppSettings, ServerRole};

pub const HOST_ARGUMENT: &str = "--modo-servidor";
pub const JOIN_ARGUMENT: &str = "--entrar-servidor";
pub const TAILSCALE_ARGUMENT: &str = "--instalar-tailscale";
pub const RADMIN_ARGUMENT: &str = "--instalar-radmin";
/// Marcou "Rede privada" no instalador: o app abre a tela dela. Quem pede a permissão de administrador é o clique da
/// pessoa, nunca este argumento.
pub const PRIVATE_NETWORK_ARGUMENT: &str = "--rede-privada";
/// O arquivo que o instalador deixa na pasta de dados do ScreenFlow (o app lê uma vez e apaga).
pub const FILE_NAME: &str = "instalador.txt";
/// O arquivo do instalador é pequeno: mais que isso não é dele.
pub const MAX_FILE_LENGTH: usize = 4096;

/// Este PC é o servidor (`--modo-servidor`), entrar num servidor (`--entrar-servidor 100.64.1.2`) e instalar o
/// Tailscale ou o Radmin VPN junto. Vem na linha de comando ou no arquivo [`FILE_NAME`]. O que não for entendido fica
/// de fora.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupOptions {
    pub role: Option<ServerRole>,
    pub server_address: Option<String>,
    pub install_tailscale: bool,
    pub install_radmin: bool,
    pub private_network: bool,
}

fn same(a: &str, b: &str) -> bool {
    fmt::ordinal_upper(a) == fmt::ordinal_upper(b)
}

impl StartupOptions {
    /// Pediu alguma coisa.
    pub fn any(&self) -> bool {
        self.role.is_some() || self.install_tailscale || self.install_radmin || self.private_network
    }

    pub fn parse<S: AsRef<str>>(args: &[S]) -> Self {
        let mut options = Self::default();
        let mut i = 0;
        while i < args.len() {
            let arg = text::trim(args[i].as_ref());
            if same(arg, HOST_ARGUMENT) {
                options.role = Some(ServerRole::Host);
                options.server_address = None;
            } else if same(arg, TAILSCALE_ARGUMENT) {
                options.install_tailscale = true;
            } else if same(arg, RADMIN_ARGUMENT) {
                options.install_radmin = true;
            } else if same(arg, PRIVATE_NETWORK_ARGUMENT) {
                options.private_network = true;
            } else if same(arg, JOIN_ARGUMENT) && i + 1 < args.len() && !args[i + 1].as_ref().starts_with("--") {
                i += 1;
                let address = text::trim(args[i].as_ref());
                // Só um endereço que faz sentido (IP, nome do PC e porta opcional); o resto é ignorado.
                if text::utf16_len(address) <= 255 && local_networks::try_split_host_port(Some(address), server::DEFAULT_SERVER_CONTROL_PORT).is_some() {
                    options.role = Some(ServerRole::Join);
                    options.server_address = Some(address.to_string());
                }
            }
            i += 1;
        }
        options
    }

    /// O que está no arquivo do instalador: os mesmos argumentos, separados por espaço ou linha.
    pub fn parse_file(content: Option<&str>) -> Self {
        let Some(content) = content.filter(|c| !text::is_null_or_white_space(Some(c)) && text::utf16_len(c) <= MAX_FILE_LENGTH) else {
            return Self::default();
        };
        let args: Vec<&str> = content.split(text::is_white_space).filter(|a| !a.is_empty()).map(|a| a.trim_matches('"')).take(16).collect();
        Self::parse(&args)
    }

    /// Junta dois pedidos: o papel de `other` vale se ele tiver um; as instalações somam.
    pub fn merge(&self, other: &StartupOptions) -> StartupOptions {
        StartupOptions {
            role: other.role.or(self.role),
            server_address: if other.role.is_some() { other.server_address.clone() } else { self.server_address.clone() },
            install_tailscale: self.install_tailscale || other.install_tailscale,
            install_radmin: self.install_radmin || other.install_radmin,
            private_network: self.private_network || other.private_network,
        }
    }

    /// Guarda nas configurações o papel pedido (servidor ou entrar num servidor). `true` se mudou alguma coisa.
    pub fn apply(&self, settings: &mut AppSettings) -> bool {
        match self.role {
            Some(ServerRole::Host) if settings.server_role != ServerRole::Host => {
                settings.server_role = ServerRole::Host;
                true
            }
            Some(ServerRole::Join) if settings.server_role != ServerRole::Join || settings.server_address != self.server_address => {
                settings.server_role = ServerRole::Join;
                settings.server_address = self.server_address.clone();
                true
            }
            _ => false,
        }
    }
}

/// "Abrir o ScreenFlow junto com o Windows": a linha que fica em `HKCU\...\Run` (só da conta da pessoa, sem pedir
/// permissão de administrador). O app abre direto na bandeja com [`windows_startup::TRAY_ARGUMENT`].
pub mod windows_startup {
    use super::same;

    /// O nome do valor no registro.
    pub const VALUE_NAME: &str = "ScreenFlow";
    /// A chave do registro (dentro de HKEY_CURRENT_USER).
    pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Abre escondido, só com o ícone perto do relógio.
    pub const TRAY_ARGUMENT: &str = "--bandeja";

    /// O comando guardado: o caminho entre aspas (pode ter espaços) e o argumento da bandeja.
    pub fn command(exe_path: &str) -> Result<String, &'static str> {
        if screenflow_room::text::is_null_or_white_space(Some(exe_path)) || exe_path.contains('"') {
            return Err("Caminho do ScreenFlow inválido.");
        }
        Ok(format!("\"{exe_path}\" {TRAY_ARGUMENT}"))
    }

    /// O comando que está no registro aponta para este executável (o mesmo caminho, sem diferença de maiúsculas).
    pub fn points_to(command: Option<&str>, exe_path: &str) -> bool {
        let Some(command) = command.filter(|c| !screenflow_room::text::is_null_or_white_space(Some(c))) else { return false };
        let text = screenflow_room::text::trim(command);
        let path = if let Some(rest) = text.strip_prefix('"') {
            match rest.find('"') {
                Some(end) if end > 0 => &rest[..end],
                _ => return false,
            }
        } else {
            text.split(' ').next().unwrap_or(text)
        };
        same(path, exe_path)
    }

    /// O app foi aberto pelo Windows (ou pedido) para ficar só na bandeja.
    pub fn starts_in_tray<S: AsRef<str>>(args: &[S]) -> bool {
        args.iter().any(|a| same(a.as_ref(), TRAY_ARGUMENT) || same(a.as_ref(), "--minimized"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_arguments() {
        let o = StartupOptions::parse(&["--MODO-SERVIDOR", "--instalar-tailscale"]);
        assert_eq!(o.role, Some(ServerRole::Host));
        assert!(o.install_tailscale && !o.install_radmin && o.any());
        let o = StartupOptions::parse(&["--entrar-servidor", " 100.64.1.2:47900 "]);
        assert_eq!((o.role, o.server_address.as_deref()), (Some(ServerRole::Join), Some("100.64.1.2:47900")));
        let o = StartupOptions::parse(&["--entrar-servidor", "--instalar-radmin"]);
        assert_eq!(o.role, None);
        assert!(o.install_radmin);
        let o = StartupOptions::parse(&["--entrar-servidor", "http://x"]);
        assert_eq!(o.role, None);
        assert!(!StartupOptions::parse(&["x"]).any());
        let f = StartupOptions::parse_file(Some("\"--entrar-servidor\"\n  pc-casa\r\n--rede-privada"));
        assert_eq!((f.role, f.server_address.as_deref(), f.private_network), (Some(ServerRole::Join), Some("pc-casa"), true));
        assert_eq!(StartupOptions::parse_file(Some(&"a ".repeat(3000))), StartupOptions::default());
        let merged = f.merge(&StartupOptions::parse(&["--modo-servidor", "--instalar-radmin"]));
        assert_eq!((merged.role, merged.server_address, merged.install_radmin, merged.private_network), (Some(ServerRole::Host), None, true, true));
    }

    #[test]
    fn applies_the_role() {
        let mut settings = AppSettings::with_machine_name("PC");
        let join = StartupOptions::parse(&["--entrar-servidor", "pc-casa"]);
        assert!(join.apply(&mut settings));
        assert!(!join.apply(&mut settings));
        assert_eq!(settings.server_address.as_deref(), Some("pc-casa"));
        assert!(StartupOptions::parse(&["--modo-servidor"]).apply(&mut settings));
        assert_eq!(settings.server_role, ServerRole::Host);
        assert!(!StartupOptions::default().apply(&mut settings));
    }

    #[test]
    fn windows_run_line() {
        use windows_startup::*;
        assert_eq!(command(r"C:\Program Files\ScreenFlow\ScreenFlow.exe").unwrap(), r#""C:\Program Files\ScreenFlow\ScreenFlow.exe" --bandeja"#);
        assert!(command("a\"b").is_err() && command(" ").is_err());
        assert!(points_to(Some(r#""C:\APP\screenflow.exe" --bandeja"#), r"C:\App\ScreenFlow.exe"));
        assert!(points_to(Some(r"C:\App\ScreenFlow.exe --bandeja"), r"C:\App\ScreenFlow.exe"));
        assert!(!points_to(Some("\"\"x"), r"C:\App\ScreenFlow.exe"));
        assert!(!points_to(Some(r#""C:\Outro\ScreenFlow.exe""#), r"C:\App\ScreenFlow.exe"));
        assert!(!points_to(None, "x"));
        assert!(starts_in_tray(&["--Minimized"]) && starts_in_tray(&["--BANDEJA"]) && !starts_in_tray(&["--x"]));
    }
}
