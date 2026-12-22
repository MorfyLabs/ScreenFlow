//! Confere byte a byte com a saída da versão em C# (ScreenFlow 1.8.5), gerada pelo próprio `ScreenFlow.Core`.

use screenflow_protocol::discovery::DiscoveryAnnouncement;
use screenflow_protocol::media::{audio_pair, packetizer, MediaHeader, MediaPacketType};

const VECTORS: &str = include_str!("data/csharp-1.8.5.txt");

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn frame() -> Vec<u8> {
    (0..2500u32).map(|i| (i.wrapping_mul(7).wrapping_add(3)) as u8).collect()
}

#[test]
fn packetizer_matches_csharp() {
    for (spread, key) in [(false, true), (true, false)] {
        let tag = if spread { "1" } else { "0" };
        let expected: Vec<(Vec<u8>, Vec<u8>)> = VECTORS
            .lines()
            .filter_map(|l| l.strip_prefix("chunk "))
            .filter(|l| l.starts_with(tag))
            .map(|l| {
                let parts: Vec<&str> = l.split(' ').collect();
                (unhex(parts[1]), unhex(parts.get(2).copied().unwrap_or("")))
            })
            .collect();
        let chunks = packetizer::packetize(MediaPacketType::Video, 0xABCD1234, &frame(), -123456789, key, 200, 4, spread).unwrap();
        assert_eq!(chunks.len(), expected.len());
        for (n, (chunk, (header, payload))) in chunks.iter().zip(&expected).enumerate() {
            let mut h = chunk.header;
            h.packet_number = n as u64 + 1;
            assert_eq!(&h.to_bytes()[..], &header[..], "cabeçalho {n}");
            assert_eq!(&chunk.payload, payload, "payload {n}");
            assert_eq!(MediaHeader::read(header), Some(h));
        }
    }
}

#[test]
fn audio_pair_matches_csharp() {
    let line = VECTORS.lines().find_map(|l| l.strip_prefix("pair ")).unwrap();
    let packed = audio_pair::pack(&[1, 2, 3], &[9, 8]);
    assert_eq!(packed, unhex(line));
    assert_eq!(audio_pair::unpack(&packed), Some((&[1u8, 2, 3][..], &[9u8, 8][..])));
}

#[test]
fn discovery_matches_csharp() {
    let json = VECTORS.lines().find_map(|l| l.strip_prefix("disc ")).unwrap();
    let parsed = DiscoveryAnnouncement::parse(json.as_bytes()).unwrap();
    assert_eq!(String::from_utf8(parsed.to_bytes()).unwrap(), json);
    assert_eq!(parsed.watch_addresses().len(), 2);
    assert_eq!(parsed.key(), "26.1.2.3");
}

#[test]
fn rejects_bad_input() {
    assert!(MediaHeader::read(&[0u8; 31]).is_none());
    assert!(DiscoveryAnnouncement::parse(br#"{"app":"Outro","address":"1.2.3.4"}"#).is_none());
    assert!(audio_pair::unpack(&[0, 5, 1]).is_none());
}
