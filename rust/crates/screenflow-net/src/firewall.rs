//! As regras de entrada do ScreenFlow no Firewall do Windows (`FirewallRules.cs`), com os mesmos nomes no app e no
//! instalador. Cada regra libera uma porta só, e só para o executável do ScreenFlow. As três portas do servidor
//! embutido só entram quando este PC é o servidor. A tabela está em docs/SEGURANCA.md.

use screenflow_room::text;

pub const PREFIX: &str = "ScreenFlow";

/// A regra geral das versões até a 1.7.8 (entrada em qualquer porta para o exe). Só é apagada, nunca criada.
pub const LEGACY_APPLICATION_RULE: &str = "ScreenFlow (aplicativo)";

pub const DEFAULT_MEDIA_PORT: i32 = 47800;
pub const DEFAULT_CONTROL_PORT: i32 = 47801;
pub const DEFAULT_DISCOVERY_PORT: i32 = 47802;
pub const DEFAULT_FILE_PORT: i32 = 47803;
pub const DEFAULT_SERVER_CONTROL_PORT: i32 = 47810;
pub const DEFAULT_SERVER_MEDIA_PORT: i32 = 47811;
pub const DEFAULT_SERVER_ROOM_PORT: i32 = 47812;

/// Uma regra de entrada: só a porta e o protocolo, e só para o ScreenFlow.exe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallRule {
    pub name: String,
    pub protocol: String,
    pub port: i32,
}

fn rule(name: String, protocol: &str, port: i32) -> FirewallRule {
    FirewallRule { name, protocol: protocol.into(), port }
}

/// As portas que todo PC com o ScreenFlow precisa receber (transmitir, sala, voz, conversas e arquivos).
pub fn app(media: i32, control: i32, discovery: i32, file: i32) -> Vec<FirewallRule> {
    vec![
        rule(format!("{PREFIX} mídia (UDP {media})"), "UDP", media),
        rule(format!("{PREFIX} controle (TCP {control})"), "TCP", control),
        // O nome é o de sempre, mas a porta também leva a sala, a voz e as conversas privadas.
        rule(format!("{PREFIX} descoberta (UDP {discovery})"), "UDP", discovery),
        rule(format!("{PREFIX} arquivos (TCP {file})"), "TCP", file),
    ]
}

/// As portas do servidor ScreenFlow embutido: só no PC que é o servidor.
pub fn server(control: i32, media: i32, room: i32) -> Vec<FirewallRule> {
    vec![
        rule(format!("{PREFIX} servidor (TCP {control})"), "TCP", control),
        rule(format!("{PREFIX} servidor mídia (UDP {media})"), "UDP", media),
        rule(format!("{PREFIX} servidor sala (UDP {room})"), "UDP", room),
    ]
}

pub fn default_app() -> Vec<FirewallRule> {
    app(DEFAULT_MEDIA_PORT, DEFAULT_CONTROL_PORT, DEFAULT_DISCOVERY_PORT, DEFAULT_FILE_PORT)
}

pub fn default_server() -> Vec<FirewallRule> {
    server(DEFAULT_SERVER_CONTROL_PORT, DEFAULT_SERVER_MEDIA_PORT, DEFAULT_SERVER_ROOM_PORT)
}

/// Uma regra ou o caminho do programa não servem (o C# lança `ArgumentException`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidRule(pub String);

/// O script do cmd (rodado uma vez, com elevação) que deixa o firewall como deve: apaga a regra geral antiga, apaga e
/// cria de novo cada regra pelo nome (não duplica) e, sem `server`, apaga as do servidor. As regras com as portas de
/// sempre também saem quando as portas mudaram (não fica porta velha aberta). Só mexe em regras do ScreenFlow.
pub fn script(app: &[FirewallRule], server: Option<&[FirewallRule]>, program: &str) -> Result<String, InvalidRule> {
    if program.chars().all(text::is_white_space) {
        return Err(InvalidRule("O caminho do programa está vazio.".into()));
    }
    if program.contains('"') {
        return Err(InvalidRule("Caminho do programa inválido.".into()));
    }
    let all: Vec<&FirewallRule> = app.iter().chain(server.unwrap_or_default()).collect();
    for rule in &all {
        if !(1..=65535).contains(&rule.port) || !matches!(rule.protocol.as_str(), "TCP" | "UDP") || !rule.name.starts_with(&format!("{PREFIX} ")) {
            return Err(InvalidRule(format!("Regra inválida: {rule:?}.")));
        }
    }
    let mut script = String::new();
    let delete = |script: &mut String, name: &str| script.push_str(&format!("netsh advfirewall firewall delete rule name=\"{name}\" >nul 2>&1 & "));
    delete(&mut script, LEGACY_APPLICATION_RULE);
    // Porta personalizada trocada de novo (47800 → X → Y): a regra de X tem um nome que não está mais em lugar nenhum.
    // Saem todas as regras "ScreenFlow …" deste mesmo programa e as atuais são recriadas logo abaixo.
    let quoted = program.replace('\'', "''");
    script.push_str(&format!(
        "powershell -NoProfile -NonInteractive -Command \"Get-NetFirewallRule -Direction Inbound -DisplayName '{PREFIX} *' -ErrorAction SilentlyContinue | Where-Object {{ ($_ | Get-NetFirewallApplicationFilter).Program -eq '{quoted}' }} | Remove-NetFirewallRule\" >nul 2>&1 & "
    ));
    let current: Vec<&str> = all.iter().map(|r| r.name.as_str()).collect();
    for stale in default_app().iter().chain(default_server().iter()).map(|r| r.name.as_str()).filter(|n| !current.contains(n)) {
        delete(&mut script, stale);
    }
    for rule in &all {
        delete(&mut script, &rule.name);
        script.push_str(&format!(
            "netsh advfirewall firewall add rule name=\"{}\" dir=in action=allow protocol={} localport={} program=\"{program}\" profile=any enable=yes & ",
            rule.name, rule.protocol, rule.port
        ));
    }
    script.push_str("exit /b 0");
    Ok(script)
}
