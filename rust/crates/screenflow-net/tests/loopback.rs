//! Envio e recepção de mídia cifrada por sockets UDP de verdade (na própria máquina), em IPv4 e, onde o sistema deixa,
//! em IPv6 dual com um viewer IPv4.

use screenflow_net::{media_socket, sender};
use screenflow_protocol::media::{flags, packetizer, MediaHeader, MediaPacketType};
use screenflow_security::cipher::PacketCipher;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

fn round_trip(host_ipv6: bool) {
    let localhost = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let host = Arc::new(media_socket::create_udp_with(localhost, 0, host_ipv6).unwrap());
    let viewer = media_socket::create_udp_with(localhost, 0, false).unwrap();
    viewer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let target = SocketAddr::new(localhost, viewer.local_addr().unwrap().port());

    let key = [7u8; 32];
    let host_cipher = PacketCipher::new(&key, &[1, 2, 3, 4]).unwrap();
    let viewer_cipher = PacketCipher::new(&key, &[1, 2, 3, 4]).unwrap();
    let frame: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
    let chunks = packetizer::packetize(MediaPacketType::Video, 9, &frame, 1234, true, 1150, 4, false).unwrap();
    let send = sender::MediaSender::new(host.clone());
    let counter = AtomicU64::new(0);
    for (n, chunk) in chunks.iter().enumerate() {
        send.send(&host_cipher, &counter, &chunk.header, &chunk.payload, target, n == 0);
    }

    let mut datagram = [0u8; 16 * 1024];
    let mut plain = [0u8; 16 * 1024];
    for (n, chunk) in chunks.iter().enumerate() {
        let (length, from) = viewer.recv_from(&mut datagram).unwrap();
        assert_eq!(from.port(), host.local_addr().unwrap().port());
        let (header, size) = sender::open(&viewer_cipher, &datagram[..length], &mut plain).expect("abre");
        assert_eq!(header.packet_number, n as u64 + 1);
        assert_eq!(header.frame_id, 9);
        assert_eq!(header.index, chunk.header.index);
        assert_eq!(header.flags & flags::RETRANSMIT != 0, n == 0);
        assert_eq!(&plain[..size], &chunk.payload[..]);
        // Um bit trocado no cabeçalho ou no conteúdo: não abre.
        let mut bad = datagram[..length].to_vec();
        bad[20] ^= 1;
        assert!(sender::open(&viewer_cipher, &bad, &mut plain).is_none());
        let mut bad = datagram[..length].to_vec();
        bad[MediaHeader::SIZE] ^= 1;
        assert!(sender::open(&viewer_cipher, &bad, &mut plain).is_none());
    }
    assert!(send.bytes_sent.load(std::sync::atomic::Ordering::Relaxed) > frame.len() as i64);
}

#[test]
fn ipv4_round_trip() {
    round_trip(false);
}

#[test]
fn dual_stack_host_reaches_ipv4_viewer() {
    if !media_socket::use_ipv6() {
        eprintln!("IPv6 dual indisponível nesta máquina: teste pulado");
        return;
    }
    round_trip(true);
}

#[test]
fn wrong_key_or_short_packet_is_dropped() {
    let cipher = PacketCipher::new(&[1u8; 32], &[0; 4]).unwrap();
    let other = PacketCipher::new(&[2u8; 32], &[0; 4]).unwrap();
    let header = MediaHeader {
        kind: MediaPacketType::Audio, packet_number: 5, frame_id: 1, index: 0, count: 1, fec_group_size: 0, flags: 0, timestamp_us: 0,
        payload_length: 3,
    };
    let mut buffer = [0u8; 128];
    let length = sender::seal(&cipher, &header, &[1, 2, 3], &mut buffer);
    let mut plain = [0u8; 64];
    assert!(sender::open(&cipher, &buffer[..length], &mut plain).is_some());
    assert!(sender::open(&other, &buffer[..length], &mut plain).is_none());
    assert!(sender::open(&cipher, &buffer[..length - 1], &mut plain).is_none());
    assert!(sender::open(&cipher, &buffer[..10], &mut plain).is_none());
}
