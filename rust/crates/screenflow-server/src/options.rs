//! A configuração do servidor ScreenFlow (1.4.1) e as opções do programa, da linha de comando e das variáveis de
//! ambiente `SCREENFLOW_*`. Porta de `Server/ServerOptions.cs` e `Server/ServerCommandLine.cs`: mesmas opções, mesmas
//! mensagens e as mesmas regras de leitura (números como o `int.TryParse`, endereços como o `IPAddress.TryParse`).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use screenflow_room::room_state::MAX_PEERS;
use screenflow_room::text;

/// A versão que o servidor mostra e manda para os apps (a mesma do `screenflow-app`; o scripts/pack-rust.ps1 confere).
pub const DISPLAY_VERSION: &str = "2.1.1";
pub const DEFAULT_CONTROL_PORT: i32 = 47810;
pub const DEFAULT_MEDIA_PORT: i32 = 47811;
pub const DEFAULT_ROOM_PORT: i32 = 47812;
pub const MAX_PASSWORD_LENGTH: usize = 128;
const FALLBACK_NAME: &str = "Servidor ScreenFlow";

/// Configuração do servidor. Portas 0 abrem portas livres (usado nos testes). Sem `data_directory`, o chat e os canais
/// ficam só na memória.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerOptions {
    pub name: String,
    pub bind_address: Ipv4Addr,
    pub control_port: i32,
    pub media_port: i32,
    pub room_port: i32,
    /// Senha do servidor (`None`: sem senha). Vale para transmitir, assistir e entrar na sala.
    pub password: Option<String>,
    pub max_streams: i32,
    pub max_viewers_per_stream: i32,
    pub max_members: i32,
    /// Pasta do chat guardado, dos canais e do id do servidor.
    pub data_directory: Option<PathBuf>,
    /// Quanto tempo quem assiste espera quem transmite voltar quando a conexão dele cai.
    pub offline_grace: Duration,
}

impl ServerOptions {
    /// As opções padrão, com o nome deste PC.
    pub fn new(machine_name: &str) -> Self {
        Self {
            name: machine_name.to_string(),
            bind_address: Ipv4Addr::UNSPECIFIED,
            control_port: DEFAULT_CONTROL_PORT,
            media_port: DEFAULT_MEDIA_PORT,
            room_port: DEFAULT_ROOM_PORT,
            password: None,
            max_streams: 16,
            max_viewers_per_stream: 1000,
            max_members: 128,
            data_directory: None,
            offline_grace: Duration::from_secs(120),
        }
    }

    pub fn has_password(&self) -> bool {
        self.password.as_deref().is_some_and(|p| !p.is_empty())
    }

    /// Nome, senha e portas conferidos (nome vazio vira o nome do PC; portas fora do lugar voltam ao padrão).
    pub fn normalized(&self, machine_name: &str) -> Self {
        let port = |value: i32, fallback: i32| if (0..=65535).contains(&value) { value } else { fallback };
        let name = text::clean_name(Some(&self.name));
        let name = if !name.is_empty() {
            name
        } else {
            let machine = text::clean_name(Some(machine_name));
            if machine.is_empty() { FALLBACK_NAME.to_string() } else { machine }
        };
        Self {
            name,
            password: self.password.clone().filter(|p| !p.is_empty()),
            control_port: port(self.control_port, DEFAULT_CONTROL_PORT),
            media_port: port(self.media_port, DEFAULT_MEDIA_PORT),
            room_port: port(self.room_port, DEFAULT_ROOM_PORT),
            max_streams: self.max_streams.clamp(1, 64),
            max_viewers_per_stream: self.max_viewers_per_stream.clamp(1, 1000),
            max_members: self.max_members.clamp(2, MAX_PEERS as i32),
            ..self.clone()
        }
    }
}

/// O nome deste PC, como o `Environment.MachineName` do .NET (no Linux, o nome do host até o primeiro ponto).
pub fn machine_name() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"))
            .map(|h| h.trim().to_string())
            .ok()
            .filter(|h| !h.is_empty())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_default();
        host.split('.').next().unwrap_or_default().to_string()
    }
}

// ───────────────────────── Linha de comando ─────────────────────────

/// As opções do programa do servidor: da linha de comando e das variáveis de ambiente `SCREENFLOW_*` (o serviço do
/// Linux guarda a senha num arquivo de ambiente, fora da linha de comando, que qualquer um vê no `ps`). O que vem na
/// linha de comando vale mais.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommandLine {
    pub options: ServerOptions,
    pub show_help: bool,
    pub show_version: bool,
    pub verbose: bool,
    pub error: Option<String>,
}

pub fn help_text() -> String {
    format!(
        "Servidor ScreenFlow {DISPLAY_VERSION}: um PC onde todo mundo se conecta. A tela de quem transmite vai uma vez
para o servidor e ele manda para cada pessoa que assiste; o chat, a voz e os canais passam por ele.

Uso: screenflow-servidor [opções]

  --nome NOME            Nome do servidor que aparece no app (padrão: o nome do PC)
  --senha SENHA          Senha para transmitir, assistir e entrar na sala (padrão: sem senha)
  --sem-senha            Sem senha, mesmo com SCREENFLOW_SENHA definida
  --endereco IP          Só neste endereço (padrão: todos; ex.: o IP 100.x do Tailscale)
  --porta N              Portas N (TCP), N+1 e N+2 (UDP) (padrão: {DEFAULT_CONTROL_PORT})
  --pasta PASTA          Onde guardar o chat, os canais e o log
  --max-transmissoes N   Transmissões ao mesmo tempo (padrão: 16)
  --max-assistindo N     Pessoas assistindo cada transmissão (padrão: 1000)
  --max-pessoas N        Pessoas na sala (padrão: 128, no máximo {MAX_PEERS})
  --detalhes             Log com mais detalhes
  --versao               Mostra a versão e sai
  --ajuda                Mostra esta ajuda e sai

As mesmas opções também podem vir das variáveis SCREENFLOW_NOME, SCREENFLOW_SENHA, SCREENFLOW_ENDERECO,
SCREENFLOW_PORTA e SCREENFLOW_PASTA (use SCREENFLOW_SENHA no serviço, para a senha não aparecer no ps).

Portas para liberar no firewall: {DEFAULT_CONTROL_PORT}/tcp, {DEFAULT_MEDIA_PORT}/udp e {DEFAULT_ROOM_PORT}/udp (com --porta N: N/tcp, N+1/udp e N+2/udp)."
    )
}

impl ServerCommandLine {
    /// Lê os argumentos e o ambiente. `machine_name` é o nome deste PC (o padrão do nome do servidor).
    pub fn parse(args: &[String], environment: impl Fn(&str) -> Option<String>, default_data_directory: &str, machine_name: &str) -> Self {
        Self::parse_with(args, environment, default_data_directory, machine_name, full_path)
    }

    /// O mesmo que `parse`, com outro jeito de completar a pasta (os testes usam a pasta de trabalho da versão em C#).
    pub fn parse_with(
        args: &[String],
        environment: impl Fn(&str) -> Option<String>,
        default_data_directory: &str,
        machine_name: &str,
        full_path: impl Fn(&str) -> Option<PathBuf>,
    ) -> Self {
        let env = |name: &str| environment(name).filter(|v| !v.is_empty()).map(|v| text::trim(&v).to_string());
        let mut name = env("SCREENFLOW_NOME");
        let mut password = environment("SCREENFLOW_SENHA").filter(|v| !v.is_empty());
        let mut address = env("SCREENFLOW_ENDERECO");
        let mut port = env("SCREENFLOW_PORTA");
        // STATE_DIRECTORY: a pasta que o systemd cria para o serviço.
        let mut folder = env("SCREENFLOW_PASTA").or_else(|| env("STATE_DIRECTORY"));
        let (mut max_streams, mut max_viewers, mut max_members) = (None, None, None);
        let (mut help, mut version, mut verbose) = (false, false, false);
        let fail = |error: String, help: bool, version: bool, verbose: bool| Self {
            options: ServerOptions::new(machine_name),
            show_help: help,
            show_version: version,
            verbose,
            error: Some(error),
        };

        let mut i = 0;
        while i < args.len() {
            let mut arg = args[i].as_str();
            let mut inline = None;
            if arg.starts_with("--")
                && let Some(equals) = arg.find('=')
                && equals > 2
            {
                inline = Some(arg[equals + 1..].to_string());
                arg = &arg[..equals];
            }
            let arg = arg.to_string();
            let mut value = || {
                if inline.is_some() {
                    return inline.clone();
                }
                if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                    i += 1;
                    return Some(args[i].clone());
                }
                None
            };
            macro_rules! need {
                ($slot:expr, $what:expr) => {{
                    $slot = value();
                    if $slot.is_none() {
                        return fail(format!("Faltou {} depois de {arg}.", $what), help, version, verbose);
                    }
                }};
            }
            match text::lower_invariant(&arg).as_str() {
                "--ajuda" | "--help" | "-h" | "/?" | "-?" => help = true,
                "--versao" | "--versão" | "--version" | "-v" => version = true,
                "--detalhes" | "--verbose" => verbose = true,
                "--sem-senha" => password = None,
                "--nome" | "--name" => need!(name, "o nome"),
                "--senha" | "--password" => need!(password, "a senha"),
                "--endereco" | "--endereço" | "--bind" => need!(address, "o endereço"),
                "--porta" | "--port" => need!(port, "o número da porta"),
                "--pasta" | "--data" => need!(folder, "a pasta"),
                "--max-transmissoes" | "--max-transmissões" => need!(max_streams, "o número"),
                "--max-assistindo" => need!(max_viewers, "o número"),
                "--max-pessoas" => need!(max_members, "o número"),
                _ => {
                    return fail(format!("Opção desconhecida: {}. Use --ajuda para ver as opções.", args[i]), help, version, verbose);
                }
            }
            i += 1;
        }

        let mut options = ServerOptions::new(machine_name);
        if let Some(name) = name {
            options.name = name;
        }
        if let Some(password) = password {
            if text::utf16_len(&password) > MAX_PASSWORD_LENGTH {
                return fail(format!("A senha passa de {MAX_PASSWORD_LENGTH} caracteres."), help, version, verbose);
            }
            options.password = Some(password);
        }
        if let Some(address) = address {
            match parse_ipv4(&address) {
                Some(bind) => options.bind_address = bind,
                None => return fail(format!("Endereço inválido: {address} (use um IPv4, como 100.101.102.103)."), help, version, verbose),
            }
        }
        if let Some(port) = port {
            match text::parse_int(&port).filter(|p| (1024..=65533).contains(p)) {
                Some(base) => {
                    options.control_port = base;
                    options.media_port = base + 1;
                    options.room_port = base + 2;
                }
                None => {
                    let error = format!("Porta inválida: {port} (use um número de 1024 a 65533; o servidor usa ela e as duas seguintes).");
                    return fail(error, help, version, verbose);
                }
            }
        }
        let limits = [
            (max_streams, 1, 64, "--max-transmissoes"),
            (max_viewers, 1, 1000, "--max-assistindo"),
            (max_members, 2, MAX_PEERS as i32, "--max-pessoas"),
        ];
        let mut values = [None; 3];
        for (slot, (text_value, min, max, option)) in values.iter_mut().zip(limits) {
            if let Some(text_value) = text_value {
                match text::parse_int(&text_value).filter(|v| (min..=max).contains(v)) {
                    Some(v) => *slot = Some(v),
                    None => return fail(format!("{option}: use um número de {min} a {max}."), help, version, verbose),
                }
            }
        }
        if let Some(v) = values[0] {
            options.max_streams = v;
        }
        if let Some(v) = values[1] {
            options.max_viewers_per_stream = v;
        }
        if let Some(v) = values[2] {
            options.max_members = v;
        }
        let folder = folder.unwrap_or_else(|| default_data_directory.to_string());
        // Diferença de propósito: o C# cai com um erro não tratado numa pasta vazia ou com `\0`; aqui vira uma mensagem.
        let Some(full) = full_path(&folder) else {
            return fail(format!("Pasta inválida: \"{folder}\"."), help, version, verbose);
        };
        options.data_directory = Some(full);
        Self { options: options.normalized(machine_name), show_help: help, show_version: version, verbose, error: None }
    }
}

/// A pasta padrão do servidor: `%LOCALAPPDATA%\ScreenFlow\servidor` no Windows, `~/.local/share/screenflow-servidor`
/// no Linux (ou `$XDG_DATA_HOME/screenflow-servidor`).
pub fn default_data_directory(environment: impl Fn(&str) -> Option<String>) -> String {
    if cfg!(windows) {
        let root = environment("LOCALAPPDATA").filter(|r| !r.is_empty()).unwrap_or_else(|| std::env::temp_dir().display().to_string());
        let folder = combine(&combine(&root, "ScreenFlow"), "servidor");
        let _ = std::fs::create_dir_all(Path::new(&folder).parent().unwrap_or(Path::new(&folder)));
        return folder;
    }
    if let Some(xdg) = environment("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        return combine(&xdg, "screenflow-servidor");
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if !home.is_empty() {
        combine(&combine(&combine(&home, ".local"), "share"), "screenflow-servidor")
    } else {
        combine(&std::env::temp_dir().display().to_string(), "screenflow-servidor")
    }
}

fn is_separator(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// O `Path.Combine` de dois pedaços.
fn combine(a: &str, b: &str) -> String {
    if a.is_empty() || Path::new(b).is_absolute() || b.starts_with('/') {
        return if a.is_empty() { b.to_string() } else if b.is_empty() { a.to_string() } else { b.to_string() };
    }
    if b.is_empty() || a.ends_with(is_separator) {
        return format!("{a}{b}");
    }
    format!("{a}{}{b}", std::path::MAIN_SEPARATOR)
}

/// O `Path.GetFullPath`: o caminho completo, sem `.`, `..` nem barras repetidas. `None` onde o .NET dá erro (vazio ou
/// com `\0`).
pub fn full_path(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    #[cfg(windows)]
    {
        std::path::absolute(path).ok()
    }
    #[cfg(not(windows))]
    {
        let cwd = std::env::current_dir().ok()?;
        Some(PathBuf::from(full_path_from(path, &cwd.to_string_lossy())))
    }
}

/// O `Path.GetFullPath` do .NET no Linux, a partir de `cwd` (o `RemoveRelativeSegments`).
pub fn full_path_from(path: &str, cwd: &str) -> String {
    // Sempre com "/": é a regra do Linux, também quando os testes rodam no Windows.
    let path = if path.starts_with('/') || cwd.is_empty() {
        path.to_string()
    } else if cwd.ends_with('/') {
        format!("{cwd}{path}")
    } else {
        format!("{cwd}/{path}")
    };
    let p: Vec<char> = path.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(p.len());
    let sep = |c: char| c == '/';
    let mut i = 0;
    while i < p.len() {
        let c = p[i];
        if sep(c) && i + 1 < p.len() {
            if sep(p[i + 1]) {
                i += 1;
                continue;
            }
            if (i + 2 == p.len() || sep(p[i + 2])) && p[i + 1] == '.' {
                i += 2;
                continue;
            }
            if i + 2 < p.len() && (i + 3 == p.len() || sep(p[i + 3])) && p[i + 1] == '.' && p[i + 2] == '.' {
                match out.iter().rposition(|c| sep(*c)) {
                    Some(s) => out.truncate(if i + 3 >= p.len() && s == 0 { s + 1 } else { s }),
                    None => out.clear(),
                }
                i += 3;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    if out.is_empty() { "/".to_string() } else { out.into_iter().collect() }
}

/// Um IPv4 como o `IPAddress.TryParse` do .NET lê: também as formas antigas (`1.2` = 1.0.0.2, octal com 0 na frente,
/// hexadecimal com 0x). Um endereço com `:` é IPv6 e não serve.
pub fn parse_ipv4(text: &str) -> Option<Ipv4Addr> {
    if text.contains(':') {
        return None;
    }
    let b: Vec<char> = text.chars().collect();
    let mut parts = [0u64; 4];
    let mut dots = 0usize;
    let mut at = 0usize;
    let mut value: u64;
    let mut any = false;
    loop {
        if at >= b.len() {
            value = 0;
            break;
        }
        value = 0;
        let mut base = 10;
        if b[at] == '0' {
            base = 8;
            at += 1;
            any = true;
            if at < b.len() && (b[at] == 'x' || b[at] == 'X') {
                base = 16;
                at += 1;
                any = false;
            }
        }
        while at < b.len() {
            let digit = match (base, b[at]) {
                (10 | 16, c @ '0'..='9') => c as u64 - '0' as u64,
                (8, c @ '0'..='7') => c as u64 - '0' as u64,
                (16, c @ 'a'..='f') => c as u64 - 'a' as u64 + 10,
                (16, c @ 'A'..='F') => c as u64 - 'A' as u64 + 10,
                _ => break,
            };
            value = value * base + digit;
            if value > 0xFFFF_FFFF {
                return None;
            }
            any = true;
            at += 1;
        }
        if at < b.len() && b[at] == '.' {
            if dots >= 3 || !any || value > 0xFF {
                return None;
            }
            parts[dots] = value;
            dots += 1;
            any = false;
            at += 1;
            if at >= b.len() {
                // "1." : o .NET para aqui sem nenhum dígito na última parte.
                return None;
            }
            continue;
        }
        break;
    }
    if !any || at < b.len() {
        return None;
    }
    parts[dots] = value;
    let address = match dots {
        0 => parts[0],
        1 if parts[1] <= 0xFF_FFFF => (parts[0] << 24) | parts[1],
        2 if parts[2] <= 0xFFFF => (parts[0] << 24) | (parts[1] << 16) | parts[2],
        3 if parts[3] <= 0xFF => (parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3],
        _ => return None,
    };
    Some(Ipv4Addr::from(address as u32))
}
