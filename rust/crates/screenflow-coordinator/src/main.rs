use screenflow_coordinator::server::{CoordinatorOptions, CoordinatorServer};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ScreenFlow Coordinator: {error}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h" || arg == "--ajuda") {
        print_help();
        return Ok(());
    }

    let tcp_bind = option(&args, "--tcp")?
        .unwrap_or_else(|| "[::]:47820".to_string())
        .parse::<SocketAddr>()?;
    let udp_bind = option(&args, "--udp")?
        .unwrap_or_else(|| "[::]:47821".to_string())
        .parse::<SocketAddr>()?;
    let token_env = option(&args, "--token-env")?.unwrap_or_else(|| "SCREENFLOW_COORDINATOR_TOKEN".into());
    let token = std::env::var(&token_env).map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("defina a variável {token_env} com um token forte de pelo menos 20 bytes")))?;
    let mut options = CoordinatorOptions::new(tcp_bind, udp_bind, token);
    options.udp_advertise_ip = option(&args, "--udp-advertise-ip")?
        .map(|value| value.parse::<IpAddr>())
        .transpose()?;

    let server = CoordinatorServer::bind(options)?;
    server.start()?;

    let stopping = Arc::new(AtomicBool::new(false));
    let signal = stopping.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::SeqCst))?;
    while !stopping.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("ScreenFlow Coordinator: encerrando.");
    server.shutdown();
    Ok(())
}

fn option(args: &[String], name: &str) -> io::Result<Option<String>> {
    let mut found = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == name {
            if found.is_some() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("opção repetida: {name}")));
            }
            let value = args.get(index + 1).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("faltou valor depois de {name}")))?;
            found = Some(value.to_string());
            index += 1;
        }
        index += 1;
    }
    Ok(found)
}

fn print_help() {
    println!(
        "ScreenFlow Coordinator - coordenação P2P sem retransmissão de mídia

Uso:
  screenflow-coordinator [--tcp ENDERECO] [--udp ENDERECO] --udp-advertise-ip IP [--token-env NOME]

Padrões:
  TCP: [::]:47820
  UDP: [::]:47821
  IP UDP anunciado: obrigatório com bind curinga (ex.: 189.12.83.71)
  Token: variável SCREENFLOW_COORDINATOR_TOKEN

O token não deve ser passado na linha de comando. Configure-o no ambiente do serviço.
O Coordinator troca presença e candidatos entre pares. Ele não encaminha áudio, vídeo ou arquivos."
    );
}
