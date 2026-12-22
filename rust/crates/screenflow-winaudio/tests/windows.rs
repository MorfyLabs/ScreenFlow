//! O que dá para conferir no Windows sem uma saída de som (o CI não tem): a tabela de processos, a versão do Windows, a
//! leitura das sessões de som e o registro do aviso de troca de saída. As capturas só passam por um teste de fumaça:
//! abrir e fechar sem travar nem derrubar o processo; que o som chega certo ainda não foi testado.

#![cfg(windows)]

use screenflow_session::system_audio::PcmCapture;
use screenflow_winaudio::capture::WasapiCapture;
use screenflow_winaudio::watch::OutputWatcher;
use screenflow_winaudio::{processes, sessions};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn the_process_table_has_this_process_with_its_exe_and_start_time() {
    let table = processes::snapshot().unwrap();
    let own = std::process::id() as i32;
    let entry = table.get(&own).expect("este processo na tabela");
    let exe = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase();
    assert_eq!(entry.exe, exe);
    assert!(entry.started_at > 0, "{}", entry.started_at);
    assert!(table.contains_key(&entry.parent_id), "o pai ({}) na tabela", entry.parent_id);
    let path = processes::image_path(own).expect("caminho do executável");
    assert!(path.to_lowercase().ends_with(&exe), "{path}");
}

#[test]
fn the_windows_version_comes_from_the_kernel_not_the_manifest() {
    // O CI roda no Windows Server 2022 ou mais novo (build 20348+): sem manifesto, o GetVersionEx diria 6.2.
    assert!(processes::process_loopback_supported());
}

#[test]
fn sound_sessions_and_the_output_watcher_work_without_a_sound_card() {
    let found = sessions::scan().expect("sessões de som");
    assert!(found.keys().all(|id| *id >= 0));
    let watcher = OutputWatcher::new(Box::new(|| {}));
    assert!(watcher.registered());
    drop(watcher);
}

/// Abre, liga e fecha numa thread com tempo limite: falhar é aceito (não há saída de som), travar ou cair não.
fn smoke(name: &str, open: fn() -> Result<WasapiCapture, String>) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = open().and_then(|mut capture| {
            capture.start(Box::new(|_| {}), Box::new(|_| {}))?;
            std::thread::sleep(Duration::from_millis(100));
            drop(capture);
            Ok(())
        });
        let _ = sender.send(outcome);
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("{name}: travou"));
    eprintln!("{name}: {outcome:?}");
}

#[test]
fn smoke_test_of_the_captures() {
    smoke("loopback normal", WasapiCapture::default_loopback);
    smoke("tudo menos este processo", || WasapiCapture::excluding_process(std::process::id()));
    smoke("só este processo", || WasapiCapture::only_process(std::process::id()));
}

#[test]
fn device_lists_and_a_smoke_test_of_the_output() {
    use screenflow_session::speaker_output::OutputRole;
    use screenflow_session::stream_audio::PlaybackSource;
    use screenflow_winaudio::{devices, render};
    // Sem placa de som as listas podem vir vazias; o que importa é não falhar nem travar.
    eprintln!("saídas: {:?}", devices::speakers());
    eprintln!("microfones: {:?}", devices::microphones());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let source = PlaybackSource::new(std::sync::Arc::new(|out: &mut [f32]| {
            out.fill(0.0);
            out.len()
        }));
        let outcome = render::start(source, Some("saída que não existe"), &OutputRole::STREAMS).map(|stream| {
            std::thread::sleep(Duration::from_millis(200));
            drop(stream);
        });
        let _ = sender.send(outcome);
    });
    let outcome = receiver.recv_timeout(Duration::from_secs(10)).expect("a saída de som travou");
    eprintln!("saída de som: {outcome:?}");
}

#[test]
fn smoke_test_of_the_microphone_and_its_watcher() {
    // Sem microfone o Windows recusa (o CI não tem): basta não travar; um id que não existe cai no padrão.
    smoke("microfone padrão", || WasapiCapture::microphone(None).map(|(capture, name)| {
        eprintln!("microfone: {name}");
        capture
    }));
    smoke("microfone que não existe", || WasapiCapture::microphone(Some("microfone que não existe")).map(|(capture, _)| capture));
    let watcher = OutputWatcher::input(Box::new(|| {}));
    assert!(watcher.registered(), "o aviso de troca do microfone padrão não registrou");
}
