//! A conversa de um download de arquivo do chat, por TCP direto entre os dois PCs. Porta de
//! `Files/FileTransferProtocol.cs`, com os mesmos bytes da versão em C#:
//!
//! ```text
//! pede:     "SFF1" | id do arquivo (16) | a partir de (8) | sorteio de quem pede (16) | prova (16)
//! responde: "SFF1" | situação (1) | tamanho (8) | sorteio de quem tem (16)
//! e depois, bloco a bloco: tamanho (4) | bloco cifrado | etiqueta (16)
//! ```
//!
//! A prova é um HMAC com a chave do anexo (que só vai dentro da mensagem): quem não tem a mensagem não consegue nem
//! pedir. Cada download cifra com uma chave só dele (HKDF da chave do anexo com os dois sorteios), e o número do bloco
//! vai no nonce do AES-GCM, então um bloco trocado, mexido ou fora de ordem não passa.

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub use crate::attachments::transfer::{HASH_BYTES, KEY_BYTES, MAX_FILE_BYTES, SHARE_BYTES};

pub const CHUNK_BYTES: usize = 256 * 1024;
pub const RANDOM_BYTES: usize = 16;
pub const TOKEN_BYTES: usize = 16;
pub const TAG_BYTES: usize = 16;
pub const NONCE_BYTES: usize = 12;
pub const REQUEST_BYTES: usize = 4 + SHARE_BYTES + 8 + RANDOM_BYTES + TOKEN_BYTES;
pub const RESPONSE_BYTES: usize = 4 + 1 + 8 + RANDOM_BYTES;
pub const FRAME_HEADER_BYTES: usize = 4;
/// A porta TCP de arquivos (a mesma da versão em C#).
pub const DEFAULT_PORT: u16 = 47803;

const MAGIC: &[u8; 4] = b"SFF1";
const TOKEN_LABEL: &[u8] = b"ScreenFlow arquivo pedido v1";
const SESSION_LABEL: &[u8] = b"ScreenFlow arquivo blocos v1";

/// A resposta de quem tem o arquivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FileTransferStatus {
    Ok = 0,
    /// Não tem (nunca teve, parou de compartilhar, ou o pedido não provou ter a chave).
    NotFound = 1,
    /// O arquivo mudou ou sumiu do PC de quem mandou.
    Changed = 2,
    /// Muita gente baixando ao mesmo tempo: tente daqui a pouco.
    Busy = 3,
    BadRequest = 5,
}

impl FileTransferStatus {
    /// Só os valores que existem (`Enum.IsDefined`: o 4 não existe).
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Ok),
            1 => Some(Self::NotFound),
            2 => Some(Self::Changed),
            3 => Some(Self::Busy),
            5 => Some(Self::BadRequest),
            _ => None,
        }
    }

    /// O que o download mostra quando quem tem o arquivo responde que não dá (`FileTransferRefusedException.Describe`).
    pub fn describe(self) -> &'static str {
        match self {
            Self::NotFound => "Quem mandou não compartilha mais este arquivo (parou de compartilhar, ou passaram 30 dias).",
            Self::Changed => "O arquivo mudou ou foi apagado no PC de quem mandou. Peça para mandar de novo.",
            Self::Busy => "Muita gente baixando deste PC agora. Tentando de novo…",
            _ => "O outro PC não entendeu o pedido (versões diferentes do ScreenFlow?).",
        }
    }
}

/// Quantos blocos tem um arquivo de `size` bytes.
pub fn chunk_count(size: i64) -> i64 {
    if size <= 0 { 0 } else { (size + CHUNK_BYTES as i64 - 1) / CHUNK_BYTES as i64 }
}

/// O tamanho do bloco `index` (as contas estouram como no C#, sem `checked`).
pub fn chunk_length(size: i64, index: i64) -> usize {
    size.wrapping_sub(index.wrapping_mul(CHUNK_BYTES as i64)).clamp(0, CHUNK_BYTES as i64) as usize
}

fn token(key: &[u8], share: &[u8], offset: i64, client_random: &[u8]) -> [u8; TOKEN_BYTES] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("o HMAC aceita qualquer chave");
    mac.update(TOKEN_LABEL);
    mac.update(share);
    mac.update(&offset.to_be_bytes());
    mac.update(client_random);
    mac.finalize().into_bytes()[..TOKEN_BYTES].try_into().unwrap()
}

/// O pedido de `share` a partir de `offset` (sempre no começo de um bloco), com a prova de que tem a chave.
pub fn request(
    share: &[u8; SHARE_BYTES],
    offset: i64,
    client_random: &[u8; RANDOM_BYTES],
    key: &[u8; KEY_BYTES],
) -> [u8; REQUEST_BYTES] {
    let mut buffer = [0u8; REQUEST_BYTES];
    buffer[..4].copy_from_slice(MAGIC);
    buffer[4..4 + SHARE_BYTES].copy_from_slice(share);
    buffer[4 + SHARE_BYTES..12 + SHARE_BYTES].copy_from_slice(&offset.to_be_bytes());
    buffer[12 + SHARE_BYTES..12 + SHARE_BYTES + RANDOM_BYTES].copy_from_slice(client_random);
    buffer[12 + SHARE_BYTES + RANDOM_BYTES..].copy_from_slice(&token(key, share, offset, client_random));
    buffer
}

/// Um pedido lido.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRequest {
    pub share: [u8; SHARE_BYTES],
    pub offset: i64,
    pub client_random: [u8; RANDOM_BYTES],
    pub token: [u8; TOKEN_BYTES],
}

/// Lê um pedido (do tamanho certo, com a marca e começando de um ponto que não é negativo).
pub fn read_request(data: &[u8]) -> Option<FileRequest> {
    if data.len() != REQUEST_BYTES || &data[..4] != MAGIC {
        return None;
    }
    let request = FileRequest {
        share: data[4..4 + SHARE_BYTES].try_into().unwrap(),
        offset: i64::from_be_bytes(data[4 + SHARE_BYTES..12 + SHARE_BYTES].try_into().unwrap()),
        client_random: data[12 + SHARE_BYTES..12 + SHARE_BYTES + RANDOM_BYTES].try_into().unwrap(),
        token: data[12 + SHARE_BYTES + RANDOM_BYTES..].try_into().unwrap(),
    };
    (request.offset >= 0).then_some(request)
}

/// O pedido veio de quem tem a chave do anexo (comparação em tempo constante).
pub fn check_token(key: &[u8], share: &[u8], offset: i64, client_random: &[u8], proof: &[u8]) -> bool {
    key.len() == KEY_BYTES && proof.len() == TOKEN_BYTES && bool::from(token(key, share, offset, client_random).ct_eq(proof))
}

/// A resposta. Sem um sorteio de 16 bytes (quando recusa), o lugar dele vai com zeros.
pub fn response(status: FileTransferStatus, size: i64, server_random: &[u8]) -> [u8; RESPONSE_BYTES] {
    let mut buffer = [0u8; RESPONSE_BYTES];
    buffer[..4].copy_from_slice(MAGIC);
    buffer[4] = status as u8;
    buffer[5..13].copy_from_slice(&size.to_be_bytes());
    if server_random.len() == RANDOM_BYTES {
        buffer[13..].copy_from_slice(server_random);
    }
    buffer
}

/// Uma resposta lida.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResponse {
    pub status: FileTransferStatus,
    pub size: i64,
    pub server_random: [u8; RANDOM_BYTES],
}

/// Lê uma resposta (situação conhecida e tamanho que não é negativo).
pub fn read_response(data: &[u8]) -> Option<FileResponse> {
    if data.len() != RESPONSE_BYTES || &data[..4] != MAGIC {
        return None;
    }
    let size = i64::from_be_bytes(data[5..13].try_into().unwrap());
    let status = FileTransferStatus::from_byte(data[4])?;
    (size >= 0).then(|| FileResponse { status, size, server_random: data[13..].try_into().unwrap() })
}

/// A chave deste download (cada conexão tem a sua, então nunca se repete um nonce).
pub fn session_key(key: &[u8], share: &[u8], client_random: &[u8], server_random: &[u8]) -> Zeroizing<[u8; KEY_BYTES]> {
    let mut salt = Vec::with_capacity(client_random.len() + server_random.len());
    salt.extend_from_slice(client_random);
    salt.extend_from_slice(server_random);
    let mut info = Vec::with_capacity(SESSION_LABEL.len() + share.len());
    info.extend_from_slice(SESSION_LABEL);
    info.extend_from_slice(share);
    let mut out = Zeroizing::new([0u8; KEY_BYTES]);
    Hkdf::<Sha256>::new(Some(&salt), key).expand(&info, &mut out[..]).expect("32 bytes cabem no HKDF");
    out
}

/// O nonce do bloco `index`: 4 zeros e o número do bloco.
pub fn nonce(index: i64) -> [u8; NONCE_BYTES] {
    let mut nonce = [0u8; NONCE_BYTES];
    nonce[4..].copy_from_slice(&index.to_be_bytes());
    nonce
}

/// A cifra dos blocos de um download.
pub struct FrameCipher {
    aes: Aes256Gcm,
}

impl FrameCipher {
    pub fn new(session_key: &[u8; KEY_BYTES]) -> Self {
        Self { aes: Aes256Gcm::new(&Key::<Aes256Gcm>::from(*session_key)) }
    }

    /// O bloco `index` pronto para mandar: tamanho (4) | cifrado | etiqueta (16).
    pub fn seal(&self, index: i64, plain: &[u8]) -> Vec<u8> {
        let mut frame = Vec::with_capacity(FRAME_HEADER_BYTES + plain.len() + TAG_BYTES);
        frame.extend_from_slice(&(plain.len() as i32).to_be_bytes());
        frame.extend_from_slice(plain);
        let tag = self
            .aes
            .encrypt_in_place_detached(&Nonce::from(nonce(index)), &[], &mut frame[FRAME_HEADER_BYTES..])
            .expect("o bloco cabe no AES-GCM");
        frame.extend_from_slice(&tag);
        frame
    }

    /// Abre no lugar o bloco `index` (`data` = cifrado | etiqueta). Devolve o tamanho do bloco aberto, ou `None` se ele
    /// chegou mexido (aí `data` fica como estava).
    pub fn open_in_place(&self, index: i64, data: &mut [u8]) -> Option<usize> {
        let length = data.len().checked_sub(TAG_BYTES)?;
        let (cipher, tag) = data.split_at_mut(length);
        let tag = Tag::from(<[u8; TAG_BYTES]>::try_from(&tag[..]).ok()?);
        self.aes.decrypt_in_place_detached(&Nonce::from(nonce(index)), &[], cipher, &tag).ok()?;
        Some(length)
    }
}

/// Lê `buffer` inteiro até `deadline` (o prazo vale para a leitura toda, não para cada pedaço que chega: quem manda um
/// byte de cada vez não segura a conexão).
pub(crate) fn read_until(stream: &mut std::net::TcpStream, buffer: &mut [u8], deadline: std::time::Instant) -> std::io::Result<()> {
    read_until_or_stop(stream, buffer, deadline, None)
}

/// Como [`read_until`], mas confere `stop` a cada 250 ms: no Windows, fechar o socket por outra thread (`shutdown`) não
/// solta uma leitura parada, então pausar um download esperaria a rede lenta até o prazo.
pub(crate) fn read_until_or_stop(
    stream: &mut std::net::TcpStream,
    buffer: &mut [u8],
    deadline: std::time::Instant,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> std::io::Result<()> {
    use std::io::{ErrorKind, Read};
    const SLICE: std::time::Duration = std::time::Duration::from_millis(250);
    let mut done = 0;
    while done < buffer.len() {
        if stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(if stop.is_some() { left.min(SLICE) } else { left }))?;
        match stream.read(&mut buffer[done..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => done += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            // Com `stop`, o prazo curto é só para conferir a parada: segue até o prazo de verdade.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) && stop.is_some() => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Err(ErrorKind::TimedOut.into()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Manda `data` inteiro até `deadline` (o prazo vale para a escrita toda).
pub(crate) fn write_until(stream: &mut std::net::TcpStream, data: &[u8], deadline: std::time::Instant) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    let mut done = 0;
    while done < data.len() {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_write_timeout(Some(left))?;
        match stream.write(&data[done..]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => done += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Err(ErrorKind::TimedOut.into()),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
