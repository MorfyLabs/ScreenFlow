//! O servidor ScreenFlow inteiro: as transmissões ([`StreamRelay`]) e a sala ([`RoomRelay`]). Porta de
//! `Server/ScreenFlowServer.cs`.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use screenflow_protocol::modes;
use screenflow_room::log;
use uuid::Uuid;

use crate::options::{machine_name, ServerOptions, DISPLAY_VERSION};
use crate::room_relay::RoomRelay;
use crate::stream_relay::StreamRelay;
use crate::Listeners;

pub struct ScreenFlowServer {
    options: ServerOptions,
    id: Uuid,
    pub streams: StreamRelay,
    pub room: RoomRelay,
    /// Alguém entrou ou saiu, uma transmissão começou ou acabou, ou os canais mudaram.
    pub changed: Listeners,
    running: AtomicBool,
}

impl ScreenFlowServer {
    pub fn new(options: ServerOptions) -> Self {
        let options = options.normalized(&machine_name());
        let id = load_or_create_id(options.data_directory.as_deref());
        let changed = Listeners::default();
        let streams = StreamRelay::new(options.clone(), changed.clone());
        let room = RoomRelay::new(options.clone(), id, streams.announcements_fn(), streams.control_port_fn(), changed.clone());
        Self { options, id, streams, room, changed, running: AtomicBool::new(false) }
    }

    pub fn options(&self) -> &ServerOptions {
        &self.options
    }

    /// O id do servidor na sala (fica guardado na pasta de dados, então é o mesmo depois de reiniciar).
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn start(&self) -> io::Result<()> {
        if self.is_running() {
            return Ok(());
        }
        self.streams.start()?;
        if let Err(error) = self.room.start() {
            self.streams.stop();
            return Err(error);
        }
        self.running.store(true, Ordering::SeqCst);
        log::info(&format!(
            "Servidor ScreenFlow {DISPLAY_VERSION} \"{}\" no ar{}",
            self.options.name,
            if self.options.has_password() { " (com senha)." } else { " (sem senha: qualquer PC que alcance este servidor entra)." }
        ));
        Ok(())
    }

    /// Um resumo de poucas linhas: quem está na sala e o que está no ar (para o console e a tela do servidor).
    pub fn describe(&self) -> String {
        let members = self.room.members();
        let streams = self.streams.streams();
        let mut lines = vec![format!(
            "Servidor \"{}\" · portas TCP {}, UDP {} e {}{}",
            self.options.name,
            self.streams.control_port(),
            self.streams.media_port(),
            self.room.port(),
            if self.options.has_password() { " · com senha" } else { "" }
        )];
        lines.push(if members.is_empty() {
            "Ninguém na sala.".to_string()
        } else {
            format!("Na sala ({}): {}", members.len(), members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "))
        });
        if streams.is_empty() {
            lines.push("Nenhuma transmissão no ar.".into());
        }
        for stream in &streams {
            let state = if stream.online {
                format!("{} · entrando {} Mbps, saindo {} Mbps", stream.video, one_decimal(stream.in_mbps), one_decimal(stream.out_mbps))
            } else {
                "esperando voltar".into()
            };
            let names = if stream.viewers > 0 { format!(" ({})", stream.viewer_names.join(", ")) } else { String::new() };
            lines.push(format!("  {} ({}): {state} · {} assistindo{names}", stream.host_name, modes::label(stream.mode, false), stream.viewers));
        }
        lines.join("\n").trim_end().to_string()
    }

    /// Desliga a sala e as transmissões (avisa quem está conectado).
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.room.stop();
        self.streams.stop();
        log::info("Servidor ScreenFlow desligado.");
    }
}

/// `0.0` como o C# em pt-BR ("12,3").
fn one_decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

fn load_or_create_id(folder: Option<&Path>) -> Uuid {
    let Some(folder) = folder else { return Uuid::new_v4() };
    let file = folder.join("servidor.id");
    if let Ok(text) = std::fs::read_to_string(&file)
        && let Ok(saved) = Uuid::try_parse(text.trim())
        && !saved.is_nil()
    {
        return saved;
    }
    let id = Uuid::new_v4();
    match std::fs::create_dir_all(folder).and_then(|_| std::fs::write(&file, id.hyphenated().to_string())) {
        Ok(()) => id,
        Err(error) => {
            log::warn(&format!("Servidor: o id não foi guardado ({error})."));
            Uuid::new_v4()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_is_kept_in_the_data_folder() {
        let folder = std::env::temp_dir().join(format!("sf-id-{}", Uuid::new_v4().simple()));
        let first = load_or_create_id(Some(&folder));
        assert_eq!(load_or_create_id(Some(&folder)), first);
        std::fs::write(folder.join("servidor.id"), format!("  {}\n", first.simple())).unwrap();
        assert_eq!(load_or_create_id(Some(&folder)), first);
        std::fs::write(folder.join("servidor.id"), "00000000-0000-0000-0000-000000000000").unwrap();
        assert_ne!(load_or_create_id(Some(&folder)), Uuid::nil());
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(one_decimal(12.34), "12,3");
    }
}
