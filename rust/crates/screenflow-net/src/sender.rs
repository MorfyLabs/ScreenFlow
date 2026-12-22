//! Monta, cifra e envia datagramas de mídia, e abre os que chegam. Porta de `MediaSender.cs` e do laço de recepção da
//! `ViewerSession`: `[cabeçalho (32)][conteúdo cifrado][etiqueta (16)]`, com o cabeçalho como dado autenticado e o
//! número do pacote no nonce.

use screenflow_protocol::endpoints;
use screenflow_protocol::media::{flags, MediaHeader};
use screenflow_security::cipher::{PacketCipher, TAG_SIZE};
use std::cell::RefCell;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

const BUFFER_BYTES: usize = MediaHeader::SIZE + 8192 + TAG_SIZE;

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0u8; BUFFER_BYTES]);
}

pub struct MediaSender {
    socket: Arc<UdpSocket>,
    ipv6: bool,
    pub bytes_sent: AtomicI64,
}

impl MediaSender {
    pub fn new(socket: Arc<UdpSocket>) -> Self {
        let ipv6 = socket.local_addr().map(|a| a.is_ipv6()).unwrap_or(false);
        Self { socket, ipv6, bytes_sent: AtomicI64::new(0) }
    }

    /// Manda um pacote. O número vem de `packet_counter` (um por viewer e direção). Erros de envio (buffer cheio,
    /// viewer saiu) são ignorados: o FEC e o NACK cuidam.
    pub fn send(&self, cipher: &PacketCipher, packet_counter: &AtomicU64, header: &MediaHeader, payload: &[u8], target: SocketAddr, retransmit: bool) {
        if payload.len() > 8192 {
            return;
        }
        let mut header = *header;
        header.packet_number = packet_counter.fetch_add(1, Ordering::Relaxed) + 1;
        if retransmit {
            header.flags |= flags::RETRANSMIT;
        }
        header.payload_length = payload.len() as u16;
        let target = endpoints::for_socket(target, self.ipv6);
        BUFFER.with_borrow_mut(|buffer| {
            let length = seal(cipher, &header, payload, buffer);
            if self.socket.send_to(&buffer[..length], target).is_ok() {
                self.bytes_sent.fetch_add(length as i64, Ordering::Relaxed);
            }
        });
    }
}

/// Escreve o datagrama em `buffer` e devolve o tamanho.
pub fn seal(cipher: &PacketCipher, header: &MediaHeader, payload: &[u8], buffer: &mut [u8]) -> usize {
    let length = MediaHeader::SIZE + payload.len() + TAG_SIZE;
    let (head, body) = buffer[..length].split_at_mut(MediaHeader::SIZE);
    header.write(head);
    cipher.encrypt(header.packet_number, head, payload, body);
    length
}

/// Abre um datagrama recebido: cabeçalho válido, tamanho que bate e etiqueta que confere. Devolve o cabeçalho e o
/// tamanho do conteúdo decifrado em `plain`.
pub fn open(cipher: &PacketCipher, datagram: &[u8], plain: &mut [u8]) -> Option<(MediaHeader, usize)> {
    let header = MediaHeader::read(datagram)?;
    let body = datagram.len() - MediaHeader::SIZE;
    if body < TAG_SIZE || body - TAG_SIZE != header.payload_length as usize {
        return None;
    }
    cipher
        .try_decrypt(header.packet_number, &datagram[..MediaHeader::SIZE], &datagram[MediaHeader::SIZE..], plain)
        .then_some((header, header.payload_length as usize))
}
