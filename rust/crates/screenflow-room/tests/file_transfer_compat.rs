//! Compatibilidade com a transferência de arquivos da versão em C# 1.8.5: o protocolo (pedido, prova, resposta, chave da
//! sessão e os blocos cifrados, byte a byte), a lista de arquivos mandados, a de baixados e o ponto guardado de um
//! download. Os vetores vêm de um programa em C# que usa as classes de verdade.

mod common;

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::{b, hex, lines, text_of, unhex};
use screenflow_room::file_download::{self, FileDownloadCheckpoint};
use screenflow_room::file_shares::{FileReceipts, FileShareRegistry};
use screenflow_room::file_transfer::{self as ft, FileTransferStatus, FrameCipher};
use screenflow_room::net_time::NetTime;
use screenflow_security::b64;
use screenflow_security::encrypted_log::EncryptedLog;
use sha2::{Digest, Sha256};

const VECTORS: &str = include_str!("data/csharp-file-transfer-1.8.5.txt");

fn big(data: &[u8]) -> String {
    if data.len() > 6000 { format!("h{}", hex(&Sha256::digest(data))) } else { hex(data) }
}

fn content(seed: u32, length: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..length)
        .map(|_| {
            x = x.wrapping_mul(1103515245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect()
}

fn arr<const N: usize>(field: &str) -> [u8; N] {
    unhex(field).try_into().unwrap()
}

fn status_of(value: i64) -> FileTransferStatus {
    FileTransferStatus::from_byte(value as u8).unwrap_or(FileTransferStatus::BadRequest)
}

#[test]
fn blocos_e_pedidos_iguais_ao_csharp() {
    for v in lines(VECTORS, "count") {
        assert_eq!(ft::chunk_count(v[0].parse().unwrap()).to_string(), v[1], "count {v:?}");
    }
    for v in lines(VECTORS, "length") {
        assert_eq!(ft::chunk_length(v[0].parse().unwrap(), v[1].parse().unwrap()).to_string(), v[2], "length {v:?}");
    }
    for v in lines(VECTORS, "request") {
        let (share, offset, random, key) = (arr::<16>(v[0]), v[1].parse::<i64>().unwrap(), arr::<16>(v[2]), arr::<32>(v[3]));
        let request = ft::request(&share, offset, &random, &key);
        assert_eq!(hex(&request), v[4], "pedido {v:?}");
        let read = ft::read_request(&request);
        assert_eq!(b(read.is_some()), v[5]);
        // As provas como o C# confere: certa, mexida, outro arquivo, outro começo, outro sorteio, outra chave, curtas.
        let token = &request[ft::REQUEST_BYTES - 16..];
        let checks: Vec<&str> = v[6].split(',').collect();
        assert_eq!(b(ft::check_token(&key, &share, offset, &random, token)), checks[0]);
        assert_eq!(checks[1..6], ["0"; 5]);
        let mut bad = token.to_vec();
        bad[3] ^= 0x10;
        assert!(!ft::check_token(&key, &share, offset, &random, &bad));
        let mut other = share;
        other[0] ^= 1;
        assert!(!ft::check_token(&key, &other, offset, &random, token));
        assert!(!ft::check_token(&key, &share, offset ^ 1, &random, token));
        let mut other = random;
        other[5] ^= 0x80;
        assert!(!ft::check_token(&key, &share, offset, &other, token));
        let mut other = key;
        other[9] ^= 4;
        assert!(!ft::check_token(&other, &share, offset, &random, token));
        assert_eq!(b(ft::check_token(&key[..31], &share, offset, &random, token)), checks[6]);
        assert_eq!(b(ft::check_token(&key, &share, offset, &random, &token[..15])), checks[7]);
    }
    for v in lines(VECTORS, "readrequest") {
        let read = ft::read_request(&unhex(v[0]));
        assert_eq!(b(read.is_some()), v[1], "pedido lido {v:?}");
        if let Some(r) = read {
            assert_eq!((hex(&r.share), r.offset.to_string(), hex(&r.client_random), hex(&r.token)), (v[2].into(), v[3].into(), v[4].into(), v[5].into()));
        }
    }
    for v in lines(VECTORS, "response") {
        let status = v[0].parse::<i64>().unwrap();
        // O C# aceita qualquer byte na situação; o Rust só manda as que existem (as outras nunca são mandadas).
        if FileTransferStatus::from_byte(status as u8).is_none() {
            continue;
        }
        assert_eq!(hex(&ft::response(status_of(status), v[1].parse().unwrap(), &unhex(v[2]))), v[3], "resposta {v:?}");
    }
    for v in lines(VECTORS, "readresponse") {
        let read = ft::read_response(&unhex(v[0]));
        assert_eq!(b(read.is_some()), v[1], "resposta lida {v:?}");
        if let Some(r) = read {
            assert_eq!(((r.status as u8).to_string(), r.size.to_string(), hex(&r.server_random)), (v[2].into(), v[3].into(), v[4].into()));
        }
    }
    for v in lines(VECTORS, "session") {
        assert_eq!(hex(&ft::session_key(&unhex(v[0]), &unhex(v[1]), &unhex(v[2]), &unhex(v[3]))[..]), v[4], "sessão {v:?}");
    }
    for v in lines(VECTORS, "nonce") {
        assert_eq!(hex(&ft::nonce(v[0].parse().unwrap())), v[1]);
    }
    for v in lines(VECTORS, "stream") {
        let (seed, size) = (v[0].parse::<u32>().unwrap(), v[1].parse::<usize>().unwrap());
        let (key, share, cr, sr) = (arr::<32>(v[2]), arr::<16>(v[3]), arr::<16>(v[4]), arr::<16>(v[5]));
        let offset = v[6].parse::<i64>().unwrap();
        let data = content(seed, size);
        let mut stream = ft::request(&share, offset, &cr, &key).to_vec();
        stream.extend_from_slice(&ft::response(FileTransferStatus::Ok, size as i64, &sr));
        let cipher = FrameCipher::new(&ft::session_key(&key, &share, &cr, &sr));
        let mut first = "-".to_string();
        for index in offset / ft::CHUNK_BYTES as i64..ft::chunk_count(size as i64) {
            let start = index as usize * ft::CHUNK_BYTES;
            let length = ft::chunk_length(size as i64, index);
            let frame = cipher.seal(index, &data[start..start + length]);
            if first == "-" {
                first = hex(&frame[..frame.len().min(600)]);
            }
            // E volta: o bloco abre, e mexido ou fora de ordem não abre.
            let mut body = frame[4..].to_vec();
            assert_eq!(cipher.open_in_place(index, &mut body), Some(length));
            assert_eq!(&body[..length], &data[start..start + length]);
            let mut body = frame[4..].to_vec();
            body[length / 2] ^= 1;
            assert_eq!(cipher.open_in_place(index, &mut body), None);
            let mut body = frame[4..].to_vec();
            assert_eq!(cipher.open_in_place(index + 1, &mut body), None);
            stream.extend_from_slice(&frame);
        }
        assert_eq!(hex(&Sha256::digest(&stream)), v[7], "transmissão {}", v[0]);
        assert_eq!(first, v[8]);
    }
}

fn plain(path: &PathBuf, key: &[u8]) -> String {
    if !path.exists() {
        return "-".into();
    }
    let records = EncryptedLog::new(path, key).unwrap().read_all(1).unwrap();
    records.first().map_or("-".into(), |r| big(r))
}

fn write_body(path: &PathBuf, key: &[u8], body: &str) {
    EncryptedLog::new(path, key).unwrap().rewrite([body.as_bytes()]).unwrap();
}

fn at(ms: i64, offset: i16) -> NetTime {
    NetTime { offset_minutes: offset, ..NetTime::from_unix_ms(ms) }
}

/// Os caminhos dos vetores são do Linux (no Windows o `GetFullPath` põe a letra do disco).
#[test]
#[cfg_attr(windows, ignore)]
fn arquivos_mandados_iguais_ao_csharp() {
    let root = std::env::temp_dir().join(format!("sf-ftransfer-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let clock = Arc::new(Mutex::new((0i64, 0i16)));
    let draws: Arc<Mutex<VecDeque<Vec<u8>>>> = Arc::new(Mutex::new(VecDeque::new()));
    let open = |path: Option<&PathBuf>, key: &[u8]| {
        let (c, d) = (clock.clone(), draws.clone());
        FileShareRegistry::with_clock(path.map(|p| p.as_path()), Some(key), move || {
            let (ms, offset) = *c.lock().unwrap();
            at(ms, offset)
        })
        .with_random(move |n| {
            let next = d.lock().unwrap().pop_front().expect("sorteio");
            assert_eq!(next.len(), n);
            next
        })
    };
    let mut scenario = 0;
    let mut registry = None;
    let (mut path, mut key, mut memory) = (PathBuf::new(), Vec::new(), false);
    let mut steps = 0;
    for line in VECTORS.lines() {
        let v: Vec<&str> = line.split('\t').collect();
        match v[0] {
            "sscenario" => {
                path = root.join(format!("shares-{scenario}.bin"));
                scenario += 1;
                key = unhex(v[1]);
                memory = v[2] == "1";
                *clock.lock().unwrap() = (v[3].parse().unwrap(), v[4].parse().unwrap());
                registry = Some(open((!memory).then_some(&path), &key));
            }
            "add" | "addfail" => {
                let r = registry.as_ref().unwrap();
                let peer = (v[5] != "-").then(|| uuid::Uuid::parse_str(v[5]).unwrap());
                let name = text_of(v[6]);
                if v[0] == "add" {
                    draws.lock().unwrap().extend([unhex(v[7]), b64::decode(v[8]).unwrap()]);
                }
                let entry = r.add(&text_of(v[1]).unwrap(), &unhex(v[2]), v[3].parse().unwrap(), v[4].parse().unwrap(), peer, name.as_deref());
                if v[0] == "add" {
                    let entry = entry.expect("add");
                    assert_eq!((entry.share.as_str(), entry.key.as_str()), (v[7], v[8]));
                    assert_eq!(r.len().to_string(), v[9]);
                    assert_eq!(plain(&path, &key), if memory { "-" } else { v[10] }, "add {scenario}");
                } else {
                    assert!(entry.is_none());
                    assert_eq!(r.len().to_string(), v[7]);
                }
            }
            "find" => {
                let r = registry.as_ref().unwrap();
                assert_eq!(b(r.find(v[1]).is_some()), v[2], "find {scenario} {}", v[1]);
                assert_eq!(r.len().to_string(), v[3]);
                assert_eq!(plain(&path, &key), if memory { "-" } else { v[4] });
            }
            "remove" => {
                let r = registry.as_ref().unwrap();
                assert_eq!(b(r.remove(v[1])), v[2]);
                assert_eq!(r.len().to_string(), v[3]);
                assert_eq!(plain(&path, &key), if memory { "-" } else { v[4] });
            }
            "advance" => clock.lock().unwrap().0 += v[1].parse::<i64>().unwrap(),
            "sreopen" => {
                clock.lock().unwrap().1 = v[1].parse().unwrap();
                let r = open((!memory).then_some(&path), &key);
                assert_eq!(r.len().to_string(), v[2]);
                assert_eq!(big(r.to_json().as_bytes()), v[3], "reabrir {scenario}");
                registry = Some(r);
            }
            "sstate" => {
                assert_eq!(*clock.lock().unwrap(), (v[1].parse().unwrap(), v[2].parse().unwrap()));
                assert_eq!(big(registry.as_ref().unwrap().to_json().as_bytes()), v[3], "fim {scenario}");
                steps += 1;
            }
            "bigadds" => {
                *clock.lock().unwrap() = (1_793_000_000_000, 0);
                let r = open(None, &[0; 32]);
                let adds: Vec<&str> = v[1].split(',').collect();
                for (i, pair) in adds.iter().enumerate() {
                    if i % 3 == 0 {
                        clock.lock().unwrap().0 += 1000;
                    }
                    let (share, k) = pair.split_once(':').unwrap();
                    draws.lock().unwrap().extend([unhex(share), b64::decode(k).unwrap()]);
                    r.add(&format!("/srv/x{i}.bin"), &[i as u8; 32], 10 + i as i64, 639_028_224_000_000_000, None, None).unwrap();
                    if i == 1500 {
                        r.remove(adds[3].split(':').next().unwrap());
                        r.remove(adds[10].split(':').next().unwrap());
                    }
                }
                assert_eq!(r.len().to_string(), v[2]);
                assert_eq!(big(r.to_json().as_bytes()), v[3], "mais de 2000");
            }
            "sload" | "sloadcrash" => {
                let key = unhex(v[1]);
                let body = text_of(v[2]).unwrap();
                let path = root.join(format!("load-{steps}.bin"));
                steps += 1;
                write_body(&path, &key, &body);
                *clock.lock().unwrap() = (1_793_000_000_000, 0);
                let r = open(Some(&path), &key);
                if v[0] == "sload" {
                    assert_eq!(big(r.to_json().as_bytes()), v[3], "lista guardada {body}");
                } else {
                    // No C# um item nulo derruba o ScreenFlow; aqui ele é pulado.
                    assert_eq!(body, "[null]");
                    assert_eq!(r.len(), 0);
                }
            }
            _ => {}
        }
    }
    assert!(scenario >= 50 && steps >= 170, "{scenario} {steps}");
    // Lista nula é vazia sem aviso; JSON que não é uma lista dá aviso (no C#, o `JsonException` do log).
    let key = [7u8; 32];
    for (body, warns) in [("null", false), ("[]", false), ("lixo", true), ("{}", true), ("[1]", true)] {
        let path = root.join("aviso.bin");
        write_body(&path, &key, body);
        assert_eq!(FileShareRegistry::new(Some(&path), Some(&key)).take_warning().is_some(), warns, "{body}");
    }
    // Um item nulo é pulado e os outros ficam (o C# cai ao abrir; só com o arquivo mexido à mão).
    let path = root.join("nulo.bin");
    let valid = format!(
        "{{\"Share\":\"{}\",\"Path\":\"/a\",\"Size\":3,\"Hash\":\"{}\",\"Key\":\"{}\",\"Created\":\"2026-10-26T00:00:00+00:00\"}}",
        "ab".repeat(16),
        "cd".repeat(32),
        b64::encode([1; 32])
    );
    write_body(&path, &key, &format!("[null,{valid}]"));
    let registry = FileShareRegistry::with_clock(Some(&path), Some(&key), || at(1_793_000_000_000, 0));
    assert_eq!(registry.len(), 1);
    assert!(registry.take_warning().is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[cfg_attr(windows, ignore)]
fn arquivos_baixados_e_ponto_do_download_iguais_ao_csharp() {
    let root = std::env::temp_dir().join(format!("sf-freceipts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let (mut path, mut key) = (PathBuf::new(), Vec::new());
    let mut receipts = None;
    let mut count = 0;
    for line in VECTORS.lines() {
        let v: Vec<&str> = line.split('\t').collect();
        count += 1;
        match v[0] {
            "rscenario" => {
                path = root.join(format!("receipts-{count}.bin"));
                key = unhex(v[1]);
                receipts = Some(FileReceipts::new(Some(&path), Some(&key)));
            }
            "radd" => {
                let r = receipts.as_ref().unwrap();
                r.add(v[1], &text_of(v[2]).unwrap(), at(v[3].parse().unwrap(), v[4].parse().unwrap()));
                assert_eq!(plain(&path, &key), v[5], "baixado {count}");
            }
            "rremove" => {
                receipts.as_ref().unwrap().remove(v[1]);
                assert_eq!(plain(&path, &key), v[2]);
            }
            "rfind" => {
                let found = receipts.as_ref().unwrap().find(v[1]);
                assert_eq!(common::s(found.as_ref().map(|f| f.path.as_str())), v[2]);
            }
            "rreopen" => {
                let r = FileReceipts::new(Some(&path), Some(&key));
                assert_eq!(big(r.to_json().as_bytes()), v[1], "reabrir {count}");
                receipts = Some(r);
            }
            "bigreceipts" => {
                let r = FileReceipts::new(None, None);
                let mut ms = 1_793_000_000_000i64;
                for (i, share) in v[1].split(',').enumerate() {
                    if i % 4 == 0 {
                        ms += 1000;
                    }
                    r.add(share, &format!("/d/{i}"), at(ms, 0));
                }
                assert_eq!(big(r.to_json().as_bytes()), v[2], "mais de 2000 baixados");
            }
            "rload" => {
                let (key, body) = (unhex(v[1]), text_of(v[2]).unwrap());
                let path = root.join(format!("rload-{count}.bin"));
                write_body(&path, &key, &body);
                assert_eq!(big(FileReceipts::new(Some(&path), Some(&key)).to_json().as_bytes()), v[3], "lista {body}");
            }
            "checkpoint" => {
                let (key, share, dest) = (unhex(v[1]), v[2], text_of(v[3]).unwrap());
                let json = String::from_utf8(unhex(v[5])).unwrap();
                let checkpoint = FileDownloadCheckpoint::parse(json.as_bytes()).expect("ponto");
                assert_eq!(checkpoint.to_json(), json);
                assert_eq!((checkpoint.file.share.as_str(), checkpoint.destination.as_str(), checkpoint.confirmed.to_string()), (share, dest.as_str(), v[4].into()));
                let state = file_download::state_path(&root.join(format!("state-{count}")), share);
                checkpoint.save(&state, &key).unwrap();
                assert_eq!(FileDownloadCheckpoint::read(&state, &key).as_ref(), Some(&checkpoint));
                let back = file_download::restore(&state, &key);
                assert_eq!(back.map_or("-".into(), |r| r.received.to_string()), v[6]);
            }
            "restore" | "restorecrash" => {
                let (key, name, body) = (unhex(v[1]), v[2], text_of(v[3]).unwrap());
                let state = root.join(format!("cstate-{count}")).join(format!("{name}.state"));
                write_body(&state, &key, &body);
                let back = file_download::restore(&state, &key);
                if v[0] == "restore" {
                    assert_eq!(back.as_ref().map_or("-".into(), |r| r.received.to_string()), v[4], "restaurar {body}");
                    assert_eq!(common::s(back.as_ref().map(|r| r.destination.as_str())), v[5]);
                } else {
                    // No C# o ponto sem o arquivo quebra (e o download não volta); aqui só não volta.
                    assert!(back.is_none());
                }
            }
            _ => {}
        }
    }
    let _ = fs::remove_dir_all(&root);
}
