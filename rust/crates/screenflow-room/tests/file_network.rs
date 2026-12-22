//! O servidor e o download de arquivos do chat de verdade, pela rede local da máquina (127.0.0.1): download inteiro,
//! recusas, quedas no meio, blocos mexidos, pausa, cancelamento, retomada e os limites de conexões. Os bytes que o
//! servidor manda são conferidos com os da versão em C# 1.8.5.

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use common::{hex, lines, unhex};
use screenflow_room::attachments::ChatFile;
use screenflow_room::file_download::{self, FileDownload, FileDownloadCheckpoint, FileDownloadState};
use screenflow_room::file_server::{FileTransferServer, FileUploadProgress};
use screenflow_room::file_shares::{FileShareRegistry, ticks_of};
use screenflow_room::file_transfer::{self as ft, CHUNK_BYTES, FileTransferStatus, FrameCipher};
use screenflow_room::files::ChatFileKind;
use screenflow_room::net_time::NetTime;
use screenflow_security::b64;
use sha2::{Digest, Sha256};

const VECTORS: &str = include_str!("data/csharp-file-transfer-1.8.5.txt");
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn content(seed: u32, length: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..length)
        .map(|_| {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sf-rede-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Um servidor com um arquivo compartilhado: devolve o servidor, a lista e o anexo da mensagem.
fn serve_file(dir: &Scratch, name: &str, data: &[u8]) -> (FileTransferServer, Arc<FileShareRegistry>, ChatFile) {
    let path = dir.path(name);
    fs::write(&path, data).unwrap();
    let shares = Arc::new(FileShareRegistry::new(None, None));
    let ticks = ticks_of(fs::metadata(&path).unwrap().modified().unwrap());
    let entry = shares.add(path.to_str().unwrap(), &Sha256::digest(data), data.len() as i64, ticks, None, None).unwrap();
    let mut server = FileTransferServer::new(shares.clone());
    server.start(0, Some(LOCAL.into())).unwrap();
    let file = entry.to_chat_file(server.port() as i32, ChatFileKind::File, 0, &[]);
    (server, shares, file)
}

fn download(dir: &Scratch, file: ChatFile, name: &str) -> FileDownload {
    let destination = dir.path(name);
    FileDownload::new(file, destination.to_str().unwrap(), &dir.path("estado"), &[9; 32]).unwrap().with_retry_delay(|_| Duration::ZERO)
}

fn to(port: u16) -> impl Fn() -> Vec<SocketAddr> + Send + Sync + 'static {
    move || vec![SocketAddr::new(LOCAL.into(), port)]
}

fn finish(download: &FileDownload) -> FileDownloadState {
    download.wait();
    download.state()
}

#[test]
fn baixa_inteiro_e_confere() {
    let dir = Scratch::new("inteiro");
    for (i, size) in [1usize, 1000, CHUNK_BYTES, CHUNK_BYTES + 1, 3 * CHUNK_BYTES - 7].into_iter().enumerate() {
        let data = content(i as u32, size);
        let (server, _shares, file) = serve_file(&dir, &format!("origem{i}.bin"), &data);
        let reports = Arc::new(Mutex::new(Vec::<FileUploadProgress>::new()));
        let r = reports.clone();
        server.on_progress(move |p| r.lock().unwrap().push(p.clone()));
        let states = Arc::new(Mutex::new(Vec::new()));
        let d = download(&dir, file.clone(), &format!("baixado{i}.bin"));
        let s = states.clone();
        d.on_changed(move |status| s.lock().unwrap().push(status.state));
        d.start(to(server.port()));
        assert_eq!(finish(&d), FileDownloadState::Completed, "{:?}", d.status().error);
        assert_eq!(fs::read(d.destination()).unwrap(), data);
        assert!(!d.part_path().exists());
        assert!(!file_download::state_path(&dir.path("estado"), &file.share).exists());
        assert_eq!(d.received(), size as i64);
        let states = states.lock().unwrap();
        assert_eq!(states.first(), Some(&FileDownloadState::Connecting));
        assert!(states.contains(&FileDownloadState::Downloading) && states.contains(&FileDownloadState::Verifying));
        assert_eq!(states.last(), Some(&FileDownloadState::Completed));
        // O servidor avisa o fim (com tudo mandado) depois que o último bloco sai.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !reports.lock().unwrap().iter().any(|p| p.finished) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let last = reports.lock().unwrap().last().cloned().unwrap();
        assert_eq!((last.share.as_str(), last.sent, last.total, last.finished, last.failed), (file.share.as_str(), size as i64, size as i64, true, false));
        assert_eq!(last.remote, std::net::IpAddr::from(LOCAL));
    }
}

#[test]
fn recusas_do_servidor() {
    let dir = Scratch::new("recusas");
    let data = content(7, 5000);
    // Chave errada: o servidor responde como se não tivesse o arquivo.
    let (server, shares, file) = serve_file(&dir, "a.bin", &data);
    let mut wrong = file.clone();
    wrong.key = b64::encode([1u8; 32]);
    let d = download(&dir, wrong, "x1.bin");
    d.start(to(server.port()));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::NotFound.describe()));
    // Parou de compartilhar.
    shares.remove(&file.share);
    let d = download(&dir, file.clone(), "x2.bin");
    d.start(to(server.port()));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::NotFound.describe()));
    // O arquivo mudou depois de mandado.
    let (server, _shares, file) = serve_file(&dir, "b.bin", &data);
    fs::write(dir.path("b.bin"), content(8, 5001)).unwrap();
    let d = download(&dir, file, "x3.bin");
    d.start(to(server.port()));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::Changed.describe()));
    assert!(!dir.path("x3.bin").exists());
    // Mesmo tamanho, outra data de gravação: também mudou.
    let (server, _shares, file) = serve_file(&dir, "c.bin", &data);
    let changed = fs::File::options().write(true).open(dir.path("c.bin")).unwrap();
    changed.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
    drop(changed);
    let d = download(&dir, file, "x4.bin");
    d.start(to(server.port()));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::Changed.describe()));
}

/// Um servidor falso: `script` recebe cada conexão (já com o pedido lido) e o número dela.
fn fake_server(script: impl Fn(usize, TcpStream, ft::FileRequest) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((LOCAL, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    let script = Arc::new(script);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let n = c.fetch_add(1, Ordering::SeqCst);
            let script = script.clone();
            thread::spawn(move || {
                let mut request = [0u8; ft::REQUEST_BYTES];
                if stream.read_exact(&mut request).is_ok()
                    && let Some(request) = ft::read_request(&request)
                {
                    script(n, stream, request);
                }
            });
        }
    });
    (port, count)
}

fn key_of(file: &ChatFile) -> [u8; 32] {
    b64::decode(&file.key).unwrap().try_into().unwrap()
}

fn new_file(data: &[u8]) -> ChatFile {
    ChatFile {
        share: hex(&[0x5a; 16]),
        name: "arquivo.bin".into(),
        size: data.len() as i64,
        hash: hex(&Sha256::digest(data)),
        key: b64::encode([3u8; 32]),
        port: 1,
        kind: 0,
        duration: 0,
        addresses: None,
    }
}

/// Responde OK e manda os blocos de `from` até `until` (exclusivo), com `tamper` mexendo em cada quadro.
fn send_chunks(mut stream: TcpStream, request: &ft::FileRequest, file: &ChatFile, data: &[u8], until: i64, tamper: impl Fn(i64, &mut Vec<u8>)) {
    let server_random = [0x11u8; 16];
    stream.write_all(&ft::response(FileTransferStatus::Ok, data.len() as i64, &server_random)).unwrap();
    let cipher = FrameCipher::new(&ft::session_key(&key_of(file), &request.share, &request.client_random, &server_random));
    for index in request.offset / CHUNK_BYTES as i64..until.min(ft::chunk_count(data.len() as i64)) {
        let start = index as usize * CHUNK_BYTES;
        let mut frame = cipher.seal(index, &data[start..start + ft::chunk_length(data.len() as i64, index)]);
        tamper(index, &mut frame);
        if stream.write_all(&frame).is_err() {
            return;
        }
    }
}

#[test]
fn conexao_que_cai_no_meio_continua_de_onde_parou() {
    let dir = Scratch::new("queda");
    // Oito conexões que caem: como cada uma avança, as tentativas recomeçam e não chega a desistir.
    let data = content(11, 7 * CHUNK_BYTES + 99);
    let file = new_file(&data);
    let (f, d2) = (file.clone(), data.clone());
    let offsets = Arc::new(Mutex::new(Vec::new()));
    let o = offsets.clone();
    // Cada conexão manda só um bloco e cai: o download tem que pedir do bloco seguinte e o arquivo sair certo.
    let (port, count) = fake_server(move |_, stream, request| {
        o.lock().unwrap().push(request.offset);
        let next = request.offset / CHUNK_BYTES as i64 + 1;
        send_chunks(stream, &request, &f, &d2, next, |_, _| {});
    });
    let d = download(&dir, file, "certo.bin");
    d.start(to(port));
    assert_eq!(finish(&d), FileDownloadState::Completed, "{:?}", d.status().error);
    assert_eq!(fs::read(d.destination()).unwrap(), data);
    assert_eq!(*offsets.lock().unwrap(), (0..8).map(|i| i * CHUNK_BYTES as i64).collect::<Vec<_>>());
    assert_eq!(count.load(Ordering::SeqCst), 8);
}

#[test]
fn bloco_mexido_ou_de_tamanho_errado_nao_passa() {
    let dir = Scratch::new("mexido");
    let data = content(12, 2 * CHUNK_BYTES);
    for (i, kind) in ["byte", "tamanho", "ordem"].into_iter().enumerate() {
        let file = new_file(&data);
        let (f, d2) = (file.clone(), data.clone());
        let (port, count) = fake_server(move |_, stream, request| {
            send_chunks(stream, &request, &f, &d2, i64::MAX, |index, frame| match kind {
                "byte" => frame[10] ^= 1,
                "tamanho" => frame[3] ^= 1,
                _ if index == 0 => {
                    // O bloco 1 no lugar do 0 (mesmo tamanho, nonce errado).
                    let other = FrameCipher::new(&[0u8; 32]).seal(1, &[0u8; CHUNK_BYTES]);
                    *frame = other;
                }
                _ => {}
            });
        });
        let d = download(&dir, file, &format!("m{i}.bin"));
        d.start(to(port));
        assert_eq!(finish(&d), FileDownloadState::Paused, "{kind}");
        assert_eq!(d.status().error.as_deref(), Some("A conexão com o PC de quem mandou caiu."));
        assert_eq!(d.received(), 0);
        // Seis tentativas sem avançar e para.
        assert_eq!(count.load(Ordering::SeqCst), 6, "{kind}");
        assert!(!dir.path(&format!("m{i}.bin")).exists());
    }
}

#[test]
fn ocupado_sem_endereco_e_sem_resposta() {
    let dir = Scratch::new("ocupado");
    let data = content(13, 100);
    let file = new_file(&data);
    let (port, count) = fake_server(|_, mut stream, _| {
        let _ = stream.write_all(&ft::response(FileTransferStatus::Busy, 0, &[]));
    });
    let d = download(&dir, file.clone(), "o.bin");
    d.start(to(port));
    assert_eq!(finish(&d), FileDownloadState::Paused);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::Busy.describe()));
    assert_eq!(count.load(Ordering::SeqCst), 6);
    // Responde que tem, mas com outro tamanho: o arquivo mudou.
    let (port, _) = fake_server(|_, mut stream, _| {
        let _ = stream.write_all(&ft::response(FileTransferStatus::Ok, 101, &[0; 16]));
    });
    let d = download(&dir, file.clone(), "o1.bin");
    d.start(to(port));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some(FileTransferStatus::Changed.describe()));
    let d = download(&dir, file.clone(), "o2.bin");
    d.start(Vec::new);
    assert_eq!(finish(&d), FileDownloadState::Paused);
    assert_eq!(d.status().error.as_deref(), Some("Quem mandou não está em nenhuma sala ou servidor agora."));
    // Uma porta onde ninguém escuta.
    let closed = TcpListener::bind((LOCAL, 0)).unwrap().local_addr().unwrap().port();
    let d = download(&dir, file.clone(), "o3.bin");
    d.start(to(closed));
    assert_eq!(finish(&d), FileDownloadState::Paused);
    assert!(d.status().error.unwrap().starts_with("Não deu para falar com o PC de quem mandou"));
    // A pasta do destino não existe mais.
    let d = FileDownload::new(file, dir.path("sumiu/x.bin").to_str().unwrap(), &dir.path("estado"), &[9; 32]).unwrap();
    d.start(to(closed));
    assert_eq!(finish(&d), FileDownloadState::Failed);
    assert_eq!(d.status().error.as_deref(), Some("A pasta escolhida não existe mais. Baixe de novo e escolha outra."));
}

#[test]
fn pausa_guarda_e_continua_depois_e_cancelar_apaga() {
    let dir = Scratch::new("pausa");
    let data = content(14, 3 * CHUNK_BYTES + 5);
    let file = new_file(&data);
    // Manda um bloco e fica parado (como uma rede lenta), até o teste deixar.
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let (f, d2) = (file.clone(), data.clone());
    let (slow, _) = fake_server(move |_, stream, request| {
        let keep = stream.try_clone().unwrap();
        send_chunks(stream, &request, &f, &d2, request.offset / CHUNK_BYTES as i64 + 1, |_, _| {});
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(20));
        drop(keep);
    });
    let d = download(&dir, file.clone(), "p.bin");
    d.start(to(slow));
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.received() < CHUNK_BYTES as i64 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    // Pausar derruba a conexão na hora (não espera a rede lenta).
    let asked = Instant::now();
    d.pause();
    assert_eq!(finish(&d), FileDownloadState::Paused);
    assert!(asked.elapsed() < Duration::from_secs(3), "{:?}", asked.elapsed());
    assert_eq!(d.status().error, None);
    assert!(d.part_path().exists());
    let state = file_download::state_path(&dir.path("estado"), &file.share);
    let checkpoint = FileDownloadCheckpoint::read(&state, &[9; 32]).unwrap();
    assert_eq!(checkpoint.confirmed, CHUNK_BYTES as i64);
    // O ScreenFlow fechou: volta pausado do ponto guardado e termina com outro servidor.
    let back = FileDownload::restore(&state, &[9; 32]).unwrap().with_retry_delay(|_| Duration::ZERO);
    assert_eq!((back.state(), back.received()), (FileDownloadState::Paused, CHUNK_BYTES as i64));
    let (f, d2) = (file.clone(), data.clone());
    let offsets = Arc::new(Mutex::new(Vec::new()));
    let o = offsets.clone();
    let (good, _) = fake_server(move |_, stream, request| {
        o.lock().unwrap().push(request.offset);
        send_chunks(stream, &request, &f, &d2, i64::MAX, |_, _| {});
    });
    back.start(to(good));
    assert_eq!(finish(&back), FileDownloadState::Completed, "{:?}", back.status().error);
    assert_eq!(fs::read(back.destination()).unwrap(), data);
    assert_eq!(*offsets.lock().unwrap(), [CHUNK_BYTES as i64]);
    assert!(!state.exists());
    // Cancelar no meio apaga o pedaço e o ponto.
    let d = download(&dir, file.clone(), "c.bin");
    d.start(to(slow));
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.received() < CHUNK_BYTES as i64 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let asked = Instant::now();
    d.cancel();
    assert_eq!(finish(&d), FileDownloadState::Canceled);
    assert!(asked.elapsed() < Duration::from_secs(3), "{:?}", asked.elapsed());
    assert!(!d.part_path().exists() && !state.exists());
    // Continuar um cancelado não faz nada; um na fila sai pausado.
    d.start(to(good));
    assert_eq!(d.state(), FileDownloadState::Canceled);
    let q = download(&dir, file, "q.bin");
    q.queue();
    assert_eq!(q.state(), FileDownloadState::Waiting);
    q.pause();
    assert_eq!(q.state(), FileDownloadState::Paused);
    drop(release_tx);
}

#[test]
fn pedaco_guardado_e_conferido_antes_de_continuar() {
    let dir = Scratch::new("pedaco");
    let data = content(15, 2 * CHUNK_BYTES + 10);
    let file = new_file(&data);
    let (f, d2) = (file.clone(), data.clone());
    let offsets = Arc::new(Mutex::new(Vec::new()));
    let o = offsets.clone();
    let (port, _) = fake_server(move |_, stream, request| {
        o.lock().unwrap().push(request.offset);
        send_chunks(stream, &request, &f, &d2, i64::MAX, |_, _| {});
    });
    for (name, first, ok) in [("bom.bin", data[..CHUNK_BYTES].to_vec(), true), ("ruim.bin", vec![0u8; CHUNK_BYTES], false)] {
        offsets.lock().unwrap().clear();
        let d = download(&dir, file.clone(), name);
        // O pedaço tem o primeiro bloco e mais um pouco; o ponto guardado diz um bloco e meio (arredonda para baixo).
        let mut part = first.clone();
        part.extend_from_slice(&[7u8; 100]);
        fs::write(d.part_path(), &part).unwrap();
        FileDownloadCheckpoint { file: file.clone(), destination: d.destination().to_uppercase(), confirmed: CHUNK_BYTES as i64 + 50, updated: NetTime::now() }
            .save(&file_download::state_path(&dir.path("estado"), &file.share), &[9; 32])
            .unwrap();
        d.start(to(port));
        let state = finish(&d);
        assert_eq!(*offsets.lock().unwrap(), [CHUNK_BYTES as i64], "{name}");
        if ok {
            assert_eq!(state, FileDownloadState::Completed);
            assert_eq!(fs::read(d.destination()).unwrap(), data);
        } else {
            assert_eq!(state, FileDownloadState::Failed);
            assert!(d.status().error.unwrap().contains("a conferência SHA-256 não bateu"));
            assert!(!d.part_path().exists() && !Path::new(d.destination()).exists());
            assert_eq!(d.received(), 0);
        }
    }
}

fn raw_exchange(port: u16, request: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect((LOCAL, port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.write_all(request).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    answer
}

#[test]
fn respostas_do_servidor_byte_a_byte() {
    let dir = Scratch::new("bytes");
    let data = content(16, CHUNK_BYTES + 3);
    let (server, _shares, file) = serve_file(&dir, "s.bin", &data);
    let share: [u8; 16] = unhex(&file.share).try_into().unwrap();
    let key = key_of(&file);
    let refusal = |status| ft::response(status, 0, &[]).to_vec();
    let mut garbage = ft::request(&share, 0, &[1; 16], &key);
    garbage[0] = b'X';
    assert_eq!(raw_exchange(server.port(), &garbage), refusal(FileTransferStatus::BadRequest));
    assert_eq!(raw_exchange(server.port(), &ft::request(&[0; 16], 0, &[1; 16], &key)), refusal(FileTransferStatus::NotFound));
    assert_eq!(raw_exchange(server.port(), &ft::request(&share, 0, &[1; 16], &[2; 32])), refusal(FileTransferStatus::NotFound));
    // A prova certa, mas começando fora de um bloco ou depois do fim.
    assert_eq!(raw_exchange(server.port(), &ft::request(&share, 5, &[1; 16], &key)), refusal(FileTransferStatus::BadRequest));
    assert_eq!(raw_exchange(server.port(), &ft::request(&share, 2 * CHUNK_BYTES as i64, &[1; 16], &key)), refusal(FileTransferStatus::BadRequest));
    // A prova errada com o começo errado ainda é "não tenho" (ninguém descobre nada sem a chave).
    assert_eq!(raw_exchange(server.port(), &ft::request(&share, 5, &[1; 16], &[2; 32])), refusal(FileTransferStatus::NotFound));
    // Do último bloco em diante: só o pedaço que falta.
    let answer = raw_exchange(server.port(), &ft::request(&share, CHUNK_BYTES as i64, &[1; 16], &key));
    let response = ft::read_response(&answer[..ft::RESPONSE_BYTES]).unwrap();
    assert_eq!((response.status, response.size), (FileTransferStatus::Ok, data.len() as i64));
    assert_eq!(answer.len(), ft::RESPONSE_BYTES + 4 + 3 + 16);
    let cipher = FrameCipher::new(&ft::session_key(&key, &share, &[1; 16], &response.server_random));
    let mut body = answer[ft::RESPONSE_BYTES + 4..].to_vec();
    assert_eq!(cipher.open_in_place(1, &mut body), Some(3));
    assert_eq!(&body[..3], &data[CHUNK_BYTES..]);
}

#[test]
fn servidor_manda_os_mesmos_bytes_do_csharp() {
    let dir = Scratch::new("csharp");
    let mut checked = 0;
    for v in lines(VECTORS, "stream") {
        let (seed, size) = (v[0].parse::<u32>().unwrap(), v[1].parse::<usize>().unwrap());
        let (key, share, client, server_random) = (unhex(v[2]), unhex(v[3]), unhex(v[4]), unhex(v[5]));
        let offset = v[6].parse::<i64>().unwrap();
        // Depois do fim o servidor de verdade recusa (os vetores montam a transmissão sem perguntar).
        if size > 700_000 || offset > size as i64 {
            continue;
        }
        let data = content(seed, size);
        let path = dir.path(&format!("{seed}.bin"));
        fs::write(&path, &data).unwrap();
        let draws = Arc::new(Mutex::new(vec![share.clone(), key.clone()]));
        let shares = Arc::new(FileShareRegistry::new(None, None).with_random(move |_| draws.lock().unwrap().remove(0)));
        let ticks = ticks_of(fs::metadata(&path).unwrap().modified().unwrap());
        shares.add(path.to_str().unwrap(), &Sha256::digest(&data), size as i64, ticks, None, None).unwrap();
        let sr = server_random.clone();
        let mut server = FileTransferServer::new(shares).with_random(move |_| sr.clone());
        server.start(0, Some(LOCAL.into())).unwrap();
        let request = ft::request(&share.clone().try_into().unwrap(), offset, &client.try_into().unwrap(), &key.try_into().unwrap());
        let mut stream = request.to_vec();
        stream.extend(raw_exchange(server.port(), &request));
        assert_eq!(hex(&Sha256::digest(&stream)), v[7], "transmissão {seed}");
        checked += 1;
    }
    assert!(checked >= 15, "{checked}");
}

#[test]
fn limites_de_conexoes_e_desligar() {
    let dir = Scratch::new("limites");
    let (mut server, _shares, _file) = serve_file(&dir, "l.bin", &content(17, 10));
    let port = server.port();
    // Aceita = o servidor espera o pedido (a leitura aqui estoura o tempo); recusada = fecha na hora.
    let accepted = |stream: &mut TcpStream| {
        stream.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        let mut byte = [0u8; 1];
        stream.read(&mut byte).is_err()
    };
    let mut held: Vec<TcpStream> = (0..3).map(|_| TcpStream::connect((LOCAL, port)).unwrap()).collect();
    for stream in &mut held {
        assert!(accepted(stream));
    }
    assert_eq!(server.active(), 3);
    let mut fourth = TcpStream::connect((LOCAL, port)).unwrap();
    assert!(!accepted(&mut fourth), "a quarta do mesmo IP é fechada (sem resposta de ocupado)");
    drop(held.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.active() > 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let mut again = TcpStream::connect((LOCAL, port)).unwrap();
    assert!(accepted(&mut again));
    server.stop();
    assert_eq!(server.port(), 0);
    assert!(!server.is_running());
    // Desligado: as conexões abertas caem e ninguém mais entra.
    let mut byte = [0u8; 1];
    held[0].set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    match held[0].read(&mut byte) {
        Ok(n) => assert_eq!(n, 0),
        Err(e) => assert!(!matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut), "{e}"),
    }
    assert!(TcpStream::connect_timeout(&SocketAddr::new(LOCAL.into(), port), Duration::from_secs(1)).is_err());
}

#[test]
fn prazo_vale_para_o_pedido_inteiro_e_para_cada_bloco() {
    let dir = Scratch::new("prazos");
    // Um arquivo grande o bastante para encher os buffers de quem não lê.
    let data = content(18, 48 * 1024 * 1024);
    let path = dir.path("grande.bin");
    fs::write(&path, &data).unwrap();
    let shares = Arc::new(FileShareRegistry::new(None, None));
    let ticks = ticks_of(fs::metadata(&path).unwrap().modified().unwrap());
    let entry = shares.add(path.to_str().unwrap(), &Sha256::digest(&data), data.len() as i64, ticks, None, None).unwrap();
    let mut server = FileTransferServer::new(shares).with_timeouts(Duration::from_secs(1), Duration::from_secs(1));
    server.start(0, Some(LOCAL.into())).unwrap();
    let port = server.port();
    let closed_by_server = |stream: &mut TcpStream| {
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut sink = [0u8; 65536];
        loop {
            match stream.read(&mut sink) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e) => return !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
            }
        }
    };
    // Um byte a cada 300 ms: cada leitura chega antes do prazo, mas o pedido inteiro não; o servidor fecha em ~1 s.
    let mut slow = TcpStream::connect((LOCAL, port)).unwrap();
    let started = Instant::now();
    let mut writer = slow.try_clone().unwrap();
    let trickle = thread::spawn(move || {
        for _ in 0..30 {
            if writer.write_all(b"S").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
    assert!(closed_by_server(&mut slow));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    drop(slow);
    trickle.join().unwrap();
    // Pede direito e não lê nada: o servidor desiste quando um bloco não sai em 1 s.
    let share: [u8; 16] = unhex(&entry.share).try_into().unwrap();
    let key: [u8; 32] = b64::decode(&entry.key).unwrap().try_into().unwrap();
    let mut idle = TcpStream::connect((LOCAL, port)).unwrap();
    idle.write_all(&ft::request(&share, 0, &[4; 16], &key)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    thread::sleep(Duration::from_millis(500));
    while server.active() > 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(server.active(), 0, "quem não lê perde a vaga");
    drop(idle);
    // E o download: o outro lado manda o bloco aos pouquinhos e a conexão cai no prazo de cada bloco.
    let small = content(19, 1000);
    let file = new_file(&small);
    let f = file.clone();
    let (port, count) = fake_server(move |_, mut stream, request| {
        let server_random = [0x22u8; 16];
        let _ = stream.write_all(&ft::response(FileTransferStatus::Ok, 1000, &server_random));
        let cipher = FrameCipher::new(&ft::session_key(&key_of(&f), &request.share, &request.client_random, &server_random));
        for byte in cipher.seal(0, &content(19, 1000)) {
            if stream.write_all(&[byte]).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    // O prazo é de cada bloco, não do download todo: blocos que chegam a cada 300 ms passam com prazo de 500 ms.
    let paced = content(20, 5 * CHUNK_BYTES);
    let paced_file = new_file(&paced);
    let (f, d2) = (paced_file.clone(), paced.clone());
    let (paced_port, _) = fake_server(move |_, mut stream, request| {
        let server_random = [0x33u8; 16];
        let _ = stream.write_all(&ft::response(FileTransferStatus::Ok, d2.len() as i64, &server_random));
        let cipher = FrameCipher::new(&ft::session_key(&key_of(&f), &request.share, &request.client_random, &server_random));
        for index in 0..5 {
            thread::sleep(Duration::from_millis(300));
            let start = index * CHUNK_BYTES;
            if stream.write_all(&cipher.seal(index as i64, &d2[start..start + CHUNK_BYTES])).is_err() {
                return;
            }
        }
    });
    let d = download(&dir, paced_file, "ritmo.bin").with_stall_timeout(Duration::from_millis(500));
    d.start(to(paced_port));
    assert_eq!(finish(&d), FileDownloadState::Completed, "{:?}", d.status().error);
    let d = download(&dir, file, "lento.bin").with_stall_timeout(Duration::from_millis(500));
    let started = Instant::now();
    d.start(to(port));
    assert_eq!(finish(&d), FileDownloadState::Paused);
    assert_eq!(d.status().error.as_deref(), Some("A conexão com o PC de quem mandou caiu."));
    assert_eq!(count.load(Ordering::SeqCst), 6);
    assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());
}
