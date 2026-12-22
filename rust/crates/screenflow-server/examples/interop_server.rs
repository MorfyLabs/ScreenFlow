//! Servidor para os testes de compatibilidade com a versão em C# (os testes do servidor do C# rodam contra ele).
//! Uso: `interop_server <pasta> [senha]`. Escreve `PORTAS <tcp> <udp mídia> <udp sala> <id>` e depois responde, a
//! cada linha `estado` na entrada, uma linha JSON com as transmissões, as pessoas da sala e as mensagens guardadas.
//! `sair` (ou o fim da entrada) desliga.

use std::io::{BufRead, Write};
use std::net::Ipv4Addr;
use std::time::Duration;

use screenflow_server::options::ServerOptions;
// O relógio de mídia do servidor (os testes do C# comparam a hora do ping com ele).
use screenflow_server::server::ScreenFlowServer;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = ServerOptions::new("teste");
    options.name = "Servidor de teste".into();
    options.bind_address = Ipv4Addr::LOCALHOST;
    options.control_port = 0;
    options.media_port = 0;
    options.room_port = 0;
    options.password = args.get(1).cloned().or_else(|| Some("segredo".into()));
    options.data_directory = args.first().map(Into::into);
    options.offline_grace = Duration::from_secs(20);
    let server = ScreenFlowServer::new(options);
    server.start().expect("o servidor abre as portas");
    println!("PORTAS {} {} {} {}", server.streams.control_port(), server.streams.media_port(), server.room.port(), server.id());
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match line.trim() {
            "estado" => {
                let streams: Vec<serde_json::Value> = server
                    .streams
                    .streams()
                    .iter()
                    .map(|s| serde_json::json!({ "host": s.host_name, "online": s.online, "viewers": s.viewers }))
                    .collect();
                let members: Vec<String> = server.room.members().into_iter().map(|m| m.name).collect();
                let state = serde_json::json!({ "streams": streams, "members": members, "messages": server.room.message_count(), "now": screenflow_protocol::clock::now_us() });
                println!("{state}");
                std::io::stdout().flush().unwrap();
            }
            "sair" => break,
            _ => {}
        }
    }
    server.stop();
}
