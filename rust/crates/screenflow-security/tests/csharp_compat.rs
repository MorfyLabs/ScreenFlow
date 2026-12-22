//! Confere com a saída da versão em C# (ScreenFlow 1.8.5), gerada pelo próprio `ScreenFlow.Core` com chaves aleatórias:
//! o segredo ECDH, a transcrição, a prova do PIN, a chave de mídia, o AES-GCM dos pacotes, a chave de assinatura
//! importada, as assinaturas do host e de membro, o acesso do servidor e o histórico cifrado.

use p256::pkcs8::EncodePublicKey;
use screenflow_protocol::control::Challenge;
use screenflow_security::encrypted_log::EncryptedLog;
use screenflow_security::host_auth::{self, HostTrustDecision};
use screenflow_security::signer::{self, SpaceSigner};
use screenflow_security::{b64, cipher::PacketCipher, key_exchange, session, stream_access};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-security-1.8.5.txt");

fn line(tag: &str) -> Vec<&'static str> {
    let found = VECTORS.lines().find(|l| l.split(' ').next() == Some(tag)).unwrap_or_else(|| panic!("sem {tag}"));
    found.split(' ').skip(1).collect()
}

fn lines(tag: &str) -> Vec<Vec<&'static str>> {
    VECTORS.lines().filter(|l| l.split(' ').next() == Some(tag)).map(|l| l.split(' ').skip(1).collect()).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn ecdh_session_and_proofs() {
    let ecdh = line("ecdh");
    let (scalar, a_pub, b_pub, secret) = (unhex(ecdh[0]), ecdh[1], ecdh[2], unhex(ecdh[3]));
    // A chave pública sai no mesmo DER (SubjectPublicKeyInfo) que o .NET exporta.
    let a = p256::SecretKey::from_slice(&scalar).unwrap();
    assert_eq!(b64::encode(a.public_key().to_public_key_der().unwrap().as_bytes()), a_pub);
    assert_eq!(key_exchange::derive_with_scalar(&scalar, b_pub).unwrap(), secret);

    let nonce = "bm9uY2Vub25jZQ==";
    let transcript = session::transcript(a_pub, b_pub, nonce);
    assert_eq!(hex(&transcript), line("transcript")[0]);
    for proof in lines("proof") {
        let pin = match proof[0] {
            "<null>" => None,
            "<empty>" => Some(""),
            pin => Some(pin),
        };
        assert_eq!(session::create_proof(&secret, pin, &transcript), proof[1], "PIN {pin:?}");
        assert!(session::verify_proof(&secret, pin, &transcript, proof[1]));
        assert!(!session::verify_proof(&secret, Some("errado"), &transcript, proof[1]));
    }
    assert!(!session::verify_proof(&secret, None, &transcript, "não é base64"));
    assert_eq!(hex(&session::derive_media_key(&secret, &transcript)[..]), line("mediakey")[0]);

    let pins = [None, Some(""), Some("123"), Some("1234"), Some(&*"9".repeat(32)), Some(&*"9".repeat(33)), Some("12\n34"), Some("🙂🙂"), Some("🙂🙂🙂")]
        .map(|p| if session::is_valid_pin(p) { '1' } else { '0' });
    assert_eq!(pins.iter().collect::<String>(), VECTORS.lines().find(|l| !l.is_empty() && l.bytes().all(|b| b == b'0' || b == b'1')).unwrap());
}

#[test]
fn real_key_exchange_agrees() {
    let host = key_exchange::KeyExchange::new();
    let viewer = key_exchange::KeyExchange::new();
    let a = host.derive_shared_secret(viewer.public_key()).unwrap();
    let b = viewer.derive_shared_secret(host.public_key()).unwrap();
    assert_eq!(&a[..], &b[..]);
    assert!(host.derive_shared_secret("AAAA").is_none());
}

#[test]
fn packet_cipher_matches_csharp() {
    let key: Vec<u8> = (0..32).map(|i| (i * 7 + 1) as u8).collect();
    let cipher = PacketCipher::new(&key, &[9, 8, 7, 6]).unwrap();
    for gcm in lines("gcm") {
        let n: u64 = gcm[0].parse().unwrap();
        let (header, plain, expected) = (unhex(gcm[1]), unhex(gcm[2]), unhex(gcm[3]));
        let sealed = cipher.encrypt_to_vec(n, &header, &plain);
        assert_eq!(sealed, expected, "pacote {n}");
        let mut opened = vec![0u8; plain.len()];
        assert!(cipher.try_decrypt(n, &header, &sealed, &mut opened));
        assert_eq!(opened, plain);
        // Outro número de pacote, cabeçalho mexido ou um bit trocado: não abre.
        assert!(!cipher.try_decrypt(n + 1, &header, &sealed, &mut opened));
        let mut bad_header = header.clone();
        bad_header[0] ^= 1;
        assert!(!cipher.try_decrypt(n, &bad_header, &sealed, &mut opened));
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 0x80;
        assert!(!cipher.try_decrypt(n, &header, &bad, &mut opened));
    }
    assert!(PacketCipher::new(&key[..31], &[0; 4]).is_err());
    assert!(PacketCipher::new(&key, &[0; 3]).is_err());
}

#[test]
fn signer_matches_csharp() {
    let s = line("signer");
    let imported = SpaceSigner::import(&unhex(s[0])).expect("chave do C# abre");
    assert_eq!(imported.public_key_text(), s[1]);
    // A chave exportada é a mesma estrutura (SEC1 com a curva e a chave pública) que o .NET grava.
    assert_eq!(hex(&imported.export()), s[0]);
    let public_key = b64::decode(s[1]).unwrap();
    let data = "dados para assinar".as_bytes();
    assert!(signer::verify(&public_key, data, &b64::decode(s[2]).unwrap()));
    assert!(!signer::verify(&public_key, b"outra coisa", &b64::decode(s[2]).unwrap()));
    assert!(signer::verify(&public_key, data, &imported.sign(data)));
    assert_eq!(signer::fingerprint(&public_key), s[3]);
    assert_eq!(hex(&signer::short_hash(&public_key)), s[4]);
    let fresh = SpaceSigner::create();
    let reopened = SpaceSigner::import(&fresh.export()).unwrap();
    assert_eq!(reopened.public_key(), fresh.public_key());
    assert!(SpaceSigner::import(b"lixo").is_none());
    assert!(SpaceSigner::import(&[]).is_none());
    assert!(signer::decode_public_key(Some("AAAA")).is_none());
}

#[test]
fn host_auth_matches_csharp() {
    let ecdh = line("ecdh");
    let transcript = session::transcript(ecdh[1], ecdh[2], "bm9uY2Vub25jZQ==");
    assert_eq!(hex(&host_auth::statement(&transcript, true, false, "PC da Ana 🙂")), line("statement")[0]);
    let sig = line("hostsig");
    let key = host_auth::verify(Some(sig[0]), Some(sig[1]), &transcript, true, true, "Host").expect("assinatura do C# confere");
    assert_eq!(b64::encode(&key), sig[0]);
    // Trocar "pede PIN", "só membros", o nome ou a conexão invalida.
    assert!(host_auth::verify(Some(sig[0]), Some(sig[1]), &transcript, false, true, "Host").is_none());
    assert!(host_auth::verify(Some(sig[0]), Some(sig[1]), &transcript, true, false, "Host").is_none());
    assert!(host_auth::verify(Some(sig[0]), Some(sig[1]), &transcript, true, true, "Outro").is_none());
    assert!(host_auth::verify(Some(sig[0]), Some(sig[1]), b"outra", true, true, "Host").is_none());

    let challenge = Challenge {
        host_name: "Host".into(), public_key: ecdh[2].into(), nonce: "bm9uY2Vub25jZQ==".into(), pin_required: true, members_only: true,
        host_key: Some(sig[0].into()), host_signature: Some(sig[1].into()),
    };
    let (check, presented) = host_auth::check_host(&challenge, ecdh[1], "26.0.0.1", None, None).unwrap();
    assert_eq!(check.decision, HostTrustDecision::New);
    assert_eq!(presented.as_deref(), Some(&key[..]));
    let other = SpaceSigner::create();
    let (check, _) = host_auth::check_host(&challenge, ecdh[1], "26.0.0.1", None, Some(other.public_key())).unwrap();
    assert_eq!(check.decision, HostTrustDecision::Changed);
    assert_eq!(check.previous_fingerprint, Some(signer::fingerprint(other.public_key())));
    let tampered = Challenge { host_name: "Outro".into(), ..challenge.clone() };
    assert!(host_auth::check_host(&tampered, ecdh[1], "26.0.0.1", None, None).is_err());
    let unsigned = Challenge { host_key: None, host_signature: None, ..challenge };
    assert_eq!(host_auth::check_host(&unsigned, ecdh[1], "x", None, Some(&key)).unwrap().0.decision, HostTrustDecision::Downgrade);
    assert_eq!(host_auth::check_host(&unsigned, ecdh[1], "x", None, None).unwrap().0.decision, HostTrustDecision::Legacy);
}

#[test]
fn stream_access_matches_csharp() {
    let server: Vec<u8> = (0..32).map(|i| 255 - i as u8).collect();
    let host = Uuid::parse_str("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
    assert_eq!(stream_access::server_access(&server, host).unwrap(), line("access")[0]);
    assert!(stream_access::server_access(&server[..31], host).is_none());
    let ecdh = line("ecdh");
    let transcript = session::transcript(ecdh[1], ecdh[2], "bm9uY2Vub25jZQ==");
    assert_eq!(hex(&stream_access::member_statement(&transcript, host)), line("memberstmt")[0]);
    let m = line("member");
    let (id, key) = stream_access::verify_member_proof(Some(m[0]), Some(m[1]), Some(m[2]), &transcript).expect("prova do C# confere");
    assert_eq!(id, host);
    assert_eq!(b64::encode(key), m[1]);
    assert!(stream_access::verify_member_proof(Some("0f8fad5b-d9cb-469f-a165-70867728950e"), Some(m[1]), Some(m[2]), &transcript).is_none());
    assert!(stream_access::verify_member_proof(Some(m[0]), Some(m[1]), Some(m[2]), b"outra").is_none());

    let expected = VECTORS.lines().find_map(|l| l.strip_prefix("proofsecret ")).unwrap();
    let actual = [
        stream_access::proof_secret(Some("1234"), Some("acc")), stream_access::proof_secret(None, Some("acc")),
        stream_access::proof_secret(Some("1234"), None), stream_access::proof_secret(Some(""), Some("")),
    ]
    .map(|v| v.unwrap_or("<null>".into()))
    .join("|");
    assert_eq!(actual, expected);
}

#[test]
fn encrypted_log_reads_csharp_file() {
    let key = unhex(line("logkey")[0]);
    let dir = std::env::temp_dir().join(format!("sf-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("log.bin");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/csharp-log-1.8.5.bin"), &path).unwrap();
    let log = EncryptedLog::new(&path, &key).unwrap();
    let texts = |log: &EncryptedLog, max| -> Vec<String> { log.read_all(max).unwrap().into_iter().map(|r| String::from_utf8(r).unwrap()).collect() };
    assert_eq!(texts(&log, usize::MAX), ["{\"a\":1}", "segunda mensagem", "terceira 🙂"]);
    assert_eq!(texts(&log, 2), ["segunda mensagem", "terceira 🙂"]);

    // Acrescentar no arquivo do C#, cortar o fim (o PC desligou no meio) e reescrever.
    log.append("quarta".as_bytes()).unwrap();
    let full = std::fs::read(&path).unwrap();
    std::fs::write(&path, &full[..full.len() - 3]).unwrap();
    assert_eq!(texts(&log, usize::MAX).len(), 3);
    log.rewrite(["x".as_bytes(), "y".as_bytes()]).unwrap();
    assert_eq!(texts(&log, usize::MAX), ["x", "y"]);
    assert!(EncryptedLog::new(&path, &[0u8; 32]).unwrap().read_all(10).unwrap().is_empty());
    std::fs::write(&path, b"nao e nosso").unwrap();
    assert!(log.append(b"z").is_err());
    log.delete().unwrap();
    assert!(log.read_all(10).unwrap().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn input_sealer_matches_csharp() {
    use screenflow_security::input_sealer::InputSealer;
    let key: Vec<u8> = (0..32).map(|i| (i * 7 + 1) as u8).collect();
    let v = line("input");
    let sealer = InputSealer::new(&key);
    assert_eq!(sealer.seal(&[1, 2, 3]), (1, unhex(v[1])));
    assert_eq!(sealer.seal(&[4]), (2, unhex(v[3])));
    let host = InputSealer::new(&key);
    assert_eq!(host.try_open(1, &unhex(v[1])), Some(vec![1, 2, 3]));
    assert_eq!(host.try_open(1, &unhex(v[1])), None, "repetido");
    assert_eq!(host.try_open(2, &unhex(v[3])), Some(vec![4]));
    assert_eq!(host.try_open(3, &unhex(v[3])), None, "número errado");
    assert_eq!(InputSealer::new(&[0; 32]).try_open(1, &unhex(v[1])), None, "outra chave");
}
