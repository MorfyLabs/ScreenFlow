//! O programa do servidor ScreenFlow, para deixar ligado num PC (Linux ou Windows) que todo mundo alcança pelo
//! Tailscale, pelo Radmin VPN ou pela rede local. Sem janela: escreve no console (no Linux, o journal do systemd guarda)
//! e no log da pasta de dados. Ctrl+C ou SIGTERM desligam com calma (avisa quem está conectado). Porta de
//! `ScreenFlow.Server/Program.cs`.

use std::io::{IsTerminal, Write};
use std::net::Ipv4Addr;
use std::process::ExitCode;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use screenflow_net::local_networks::{self, NetworkKind};
use screenflow_room::log::{self, LogLevel};
use screenflow_server::options::{default_data_directory, machine_name, ServerCommandLine, DISPLAY_VERSION};
use screenflow_server::server::ScreenFlowServer;

static CONSOLE: Mutex<()> = Mutex::new(());

fn main() -> ExitCode {
    let interactive = std::io::stdout().is_terminal();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let environment = |name: &str| std::env::var(name).ok();
    let command = ServerCommandLine::parse(&args, environment, &default_data_directory(environment), &machine_name());
    if command.show_help {
        println!("{}", screenflow_server::options::help_text());
        return ExitCode::SUCCESS;
    }
    if command.show_version {
        println!("Servidor ScreenFlow {DISPLAY_VERSION}");
        return ExitCode::SUCCESS;
    }
    if let Some(error) = &command.error {
        eprintln!("{error}");
        return ExitCode::from(1);
    }

    let mut options = command.options.clone();
    // (2.1.2) Sem a opção na linha de comando, cabem até 1000 pessoas em cada transmissão (o que manda é a internet do
    // servidor). O padrão das opções continua o da 1.8.5, conferido nos testes de compatibilidade.
    if !args.iter().any(|a| a.starts_with("--max-assistindo")) {
        options.max_viewers_per_stream = 1000;
    }
    if let Some(folder) = &options.data_directory {
        log::configure(folder.join("logs"));
    }
    log::set_minimum_level(if command.verbose { LogLevel::Debug } else { LogLevel::Info });
    log::subscribe(move |level, message| write_line(level, message, interactive));

    // Ctrl+C, SIGTERM (o systemctl stop) e SIGHUP: desliga com calma, sem matar o processo no meio.
    let (stop, stopped) = mpsc::channel::<()>();
    if let Err(error) = ctrlc::set_handler(move || {
        let _ = stop.send(());
    }) {
        log::warn(&format!("Ctrl+C não vai desligar com calma: {error}"));
    }

    let server = Arc::new(ScreenFlowServer::new(options.clone()));
    if let Err(error) = server.start() {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            eprintln!(
                "As portas {} (TCP), {} e {} (UDP) já estão em uso. Outro servidor ScreenFlow já está aberto neste PC? Feche ele ou use --porta com outro número.",
                options.control_port, options.media_port, options.room_port
            );
        } else {
            eprintln!("O servidor não abriu as portas: {error}");
        }
        server.stop();
        log::flush();
        return ExitCode::from(2);
    }

    print_welcome(&server);
    let summary = start_summary(server.clone(), interactive);
    let _ = stopped.recv();

    println!();
    println!("Desligando o servidor…");
    summary.stop();
    server.stop();
    log::flush();
    ExitCode::SUCCESS
}

fn write_line(level: LogLevel, message: &str, interactive: bool) {
    if level == LogLevel::Debug && !interactive {
        return;
    }
    let _console = CONSOLE.lock().unwrap();
    // No journal do systemd a hora já vem junto; no terminal, a hora ajuda a acompanhar.
    let line = if interactive { format!("{} {message}", log::clock_text()) } else { message.to_string() };
    if level >= LogLevel::Warning {
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
}

fn print_welcome(server: &ScreenFlowServer) {
    let options = server.options();
    let mut lines = vec![
        String::new(),
        format!("Servidor ScreenFlow {DISPLAY_VERSION} \"{}\"", options.name),
        format!(
            "Portas: {}/tcp, {}/udp e {}/udp (libere no firewall se ele estiver ligado).",
            server.streams.control_port(),
            server.streams.media_port(),
            server.room.port()
        ),
    ];
    if options.bind_address == Ipv4Addr::UNSPECIFIED {
        let addresses: Vec<_> = local_networks::list().into_iter().filter(|a| a.is_up).collect();
        if addresses.is_empty() {
            lines.push("Nenhuma rede encontrada neste PC.".into());
        } else {
            lines.push("No app, em Configurações › Servidor, use um destes endereços:".into());
            for address in &addresses {
                lines.push(format!("  {:<16} {} ({})", address.address.to_string(), address.label(), address.adapter));
            }
        }
        if !addresses.iter().any(|a| a.kind == NetworkKind::Tailscale) {
            lines.push("Tailscale não encontrado neste PC. Para usar pela internet: instale o Tailscale e rode \"sudo tailscale up\".".into());
        }
    } else {
        lines.push(format!("No app, em Configurações › Servidor, use o endereço {}.", options.bind_address));
    }
    lines.push(if options.has_password() {
        "Senha: ligada (a mesma senha vai no app de cada pessoa).".into()
    } else {
        "Sem senha: qualquer PC que alcance este servidor entra. Use --senha (ou SCREENFLOW_SENHA) para pedir senha.".into()
    });
    if let Some(folder) = &options.data_directory {
        lines.push(format!("Chat, canais e log ficam em {}.", folder.display()));
    }
    lines.push(if std::io::stdin().is_terminal() { "Ctrl+C desliga.".into() } else { String::new() });
    let _console = CONSOLE.lock().unwrap();
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", lines.join("\n").trim_end());
}

/// Escreve o resumo (quem está na sala e o que está no ar) quando algo muda, no máximo uma vez a cada tanto.
struct Summary {
    listener: u64,
    server: Arc<ScreenFlowServer>,
    wake: mpsc::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Summary {
    fn stop(mut self) {
        self.server.changed.unsubscribe(self.listener);
        let _ = self.wake.send(false);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn start_summary(server: Arc<ScreenFlowServer>, interactive: bool) -> Summary {
    let interval = if interactive { Duration::from_secs(1) } else { Duration::from_secs(5) };
    let (wake, woken) = mpsc::channel::<bool>();
    let notify = Mutex::new(wake.clone());
    let listener = server.changed.subscribe(move || {
        let _ = notify.lock().unwrap().send(true);
    });
    let printer = server.clone();
    let thread = std::thread::Builder::new()
        .name("ScreenFlow servidor: resumo".into())
        .spawn(move || {
            let mut last = String::new();
            while let Ok(true) = woken.recv() {
                // Junta os avisos do intervalo num resumo só.
                let deadline = std::time::Instant::now() + interval;
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    match woken.recv_timeout(left) {
                        Ok(true) => continue,
                        Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                    }
                }
                let text = printer.describe();
                if text != last {
                    let _console = CONSOLE.lock().unwrap();
                    println!("{text}");
                    last = text;
                }
            }
        })
        .ok();
    Summary { listener, server, wake, thread }
}
