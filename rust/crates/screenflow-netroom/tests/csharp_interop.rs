//! A sala da rede da 1.8.5 (o `NetworkRoom` de verdade, pelo projeto `tests/ScreenFlow.Interop`) contra a sala em Rust no
//! mesmo PC: se veem, conversam com confirmação, avisam que estão digitando, reagem e excluem; com o convite, tudo vai
//! lacrado com a chave da sala privada. Só roda
//! onde `SCREENFLOW_CSHARP_INTEROP` aponta para o executável (o CI "Rust (Windows)" compila e aponta; lá é obrigatório).

use screenflow_netroom::{NetworkRoom, RoomEvent, RoomLocalState, RoomOptions};
use screenflow_room::private_room::RoomInvite;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn interop_exe() -> Option<String> {
    match std::env::var("SCREENFLOW_CSHARP_INTEROP") {
        Ok(path) if !path.is_empty() => Some(path),
        _ => {
            assert!(!(cfg!(windows) && std::env::var_os("CI").is_some()), "SCREENFLOW_CSHARP_INTEROP não definido no CI do Windows");
            eprintln!("SCREENFLOW_CSHARP_INTEROP não definido: teste pulado.");
            None
        }
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn talk_with_csharp(private: bool) {
    let Some(exe) = interop_exe() else { return };
    let events = Arc::new(Mutex::new(Vec::<RoomEvent>::new()));
    let mut options = RoomOptions::new(Uuid::new_v4(), 0);
    options.broadcast_targets = Arc::new(Vec::new);
    let signer = Arc::new(screenflow_security::signer::SpaceSigner::create());
    options.signing_key = Some(signer.public_key_text());
    {
        let events = events.clone();
        options.events = Some(Arc::new(move |event| events.lock().unwrap().push(event)));
    }
    let room = NetworkRoom::new(options, RoomLocalState::new("Sala Rust"));
    room.set_control_signer(Some(signer));
    let invite = RoomInvite::create(room.self_id());
    if private {
        room.use_private_room(Some(&invite), false, None);
    }
    room.start();
    let mut args = vec!["room".to_string(), room.port().to_string(), room.self_id().simple().to_string()];
    if private {
        args.push(invite.to_code());
    }
    let mut child = Command::new(&exe).args(&args).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("sala em C# aberta");
    let (lines, receive) = mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    let all = Arc::new(Mutex::new(Vec::<String>::new()));
    let next = |prefix: &str| -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = receive.recv_timeout(left).unwrap_or_else(|_| panic!("esperando \"{prefix}\" da sala em C#: {:?}", all.lock().unwrap()));
            all.lock().unwrap().push(line.clone());
            if line.starts_with(&format!("{prefix} ")) || line == prefix {
                return line.splitn(3, ' ').map(str::to_string).collect();
            }
            assert!(!line.starts_with("timeout") && !line.starts_with("erro") && !line.starts_with("convite"), "{line}");
        }
    };
    let csharp: Uuid = next("self")[1].parse().unwrap();

    // Cada um vê o outro, com o nome e a versão da presença.
    let peer = next("peer");
    assert_eq!(peer[1], room.self_id().simple().to_string());
    assert_eq!(peer[2], format!("Sala Rust|{}", screenflow_session::DISPLAY_VERSION));
    wait_until("a sala em C#", Duration::from_secs(10), || room.peers().iter().any(|p| p.id == csharp));
    let seen = room.peers().into_iter().find(|p| p.id == csharp).unwrap();
    assert_eq!(seen.presence.name, "Sala C#");
    assert_eq!(seen.presence.version, "1.8.5");
    assert!(seen.presence.supports_channels());
    assert_eq!(seen.presence.exchange_key.is_some(), private, "a chave de troca só na sala privada");

    // A mensagem da 1.8.5 chega aqui (no canal "jogos") e a nossa chega lá; as duas confirmadas.
    wait_until("a mensagem da sala em C#", Duration::from_secs(10), || room.messages().iter().any(|m| m.author_id == csharp));
    let message = room.messages().into_iter().find(|m| m.author_id == csharp).unwrap();
    assert_eq!((message.author_name.as_str(), message.text.as_str(), message.channel.as_deref()), ("Sala C#", "olá do C#", Some("jogos")));
    // O "digitando" da 1.8.5 chegou (e a mensagem tirou).
    let typing_changes = events.lock().unwrap().iter().filter(|e| matches!(e, RoomEvent::TypingChanged)).count();
    assert!(typing_changes >= 2, "{typing_changes}");
    assert!(room.typing(Some("jogos")).is_empty());
    let ours = room.send_chat("olá do Rust", None, None, None, None, None, None).unwrap();
    let chat = next("chat");
    assert_eq!(chat[1], room.self_id().simple().to_string());
    assert_eq!(chat[2], "Sala Rust|olá do Rust");
    wait_until("a confirmação da sala em C#", Duration::from_secs(5), || room.awaiting_ack() == 0);

    // A 1.8.5 reage à nossa (assinada com a chave dela) e a nossa reação chega lá.
    next("reacted");
    wait_until("a reação da sala em C#", Duration::from_secs(5), || room.reactions_for(ours.author_id, ours.message_id) == vec![(5, 1, false)]);
    assert!(room.toggle_reaction(csharp, message.message_id, 2).is_none());
    assert_eq!(next("reaction")[1..], ["2".to_string(), "1".to_string()]);

    // A 1.8.5 exclui a própria mensagem: some daqui.
    next("deleted");
    wait_until("a exclusão da sala em C#", Duration::from_secs(5), || !room.messages().iter().any(|m| m.author_id == csharp));
    assert!(events.lock().unwrap().iter().any(|e| matches!(e, RoomEvent::MessageDeleted(a, id) if *a == csharp && *id == message.message_id)));
    next("ok");

    // A sala em C# fecha avisando e some daqui. Na 1.8.5 a presença da vez pode sair logo depois do aviso (a thread do
    // tempo ainda roda enquanto fecha) e trazer a sala de volta até o tempo sem sinal (7 s): por isso a espera longa.
    let status = child.wait().expect("sala em C#");
    reader.join().unwrap();
    assert!(status.success(), "{:?}", all.lock().unwrap());
    wait_until("a saída da sala em C#", Duration::from_secs(10), || !room.peers().iter().any(|p| p.id == csharp));
    assert!(events.lock().unwrap().iter().any(|e| matches!(e, RoomEvent::PeerLeft(p) if p.id == csharp)));
}

#[test]
fn csharp_room_talks_with_rust_room() {
    talk_with_csharp(false);
}

#[test]
fn csharp_room_talks_with_rust_room_sealed_by_the_private_room_key() {
    talk_with_csharp(true);
}
