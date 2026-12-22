//! Remontagem de quadros: o mesmo cenário (perdas, pacotes atrasados, NACKs com reenvio, FEC contínuo e espalhado,
//! salto de quadro com ressincronização, prazo vencido) rodado no `FrameReassembler` da versão em C# (1.8.5) e aqui.
//! Cada quadro entregue, cada NACK e cada descarte têm de sair na mesma ordem e com os mesmos bytes.

use screenflow_protocol::media::{flags, packetizer, MediaChunk, MediaPacketType};
use screenflow_protocol::reassembler::{AssembledFrame, FrameReassembler};
use std::collections::HashMap;
use std::fmt::Write;
use std::time::Duration;

const EXPECTED: &str = include_str!("data/csharp-reassembler-1.8.5.txt");

fn fnv(data: &[u8]) -> u32 {
    data.iter().fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619))
}

fn us(value: i64) -> Duration {
    Duration::from_micros(value as u64)
}

fn cs_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

struct Run<'a> {
    name: &'a str,
    seed: u32,
    r: FrameReassembler,
    sent: HashMap<u32, Vec<MediaChunk>>,
    out: String,
}

impl Run<'_> {
    fn next(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        (self.seed >> 16) % 100
    }

    fn emit(&mut self, ready: Vec<AssembledFrame>) {
        for f in ready {
            writeln!(self.out, "{} ready {} {} {} {} {} {:08x}", self.name, f.frame_id, f.data.len(), cs_bool(f.keyframe), f.timestamp_us,
                cs_bool(f.after_gap), fnv(&f.data)).unwrap();
        }
    }

    fn feed(&mut self, chunk: &MediaChunk, now: i64) {
        let ready = self.r.add(&chunk.header, &chunk.payload, us(now));
        self.emit(ready);
    }

    fn tick(&mut self, now: i64, pending: bool) {
        let result = self.r.tick(us(now), pending);
        self.emit(result.ready);
        if result.dropped != 0 {
            writeln!(self.out, "{} dropped {}", self.name, result.dropped).unwrap();
        }
        for nack in result.nacks {
            let list: Vec<String> = nack.missing.iter().map(u16::to_string).collect();
            writeln!(self.out, "{} nack {} [{}]", self.name, nack.frame_id, list.join(",")).unwrap();
            let Some(chunks) = self.sent.get(&nack.frame_id).cloned() else { continue };
            for chunk in chunks {
                if chunk.header.kind != MediaPacketType::Video {
                    continue;
                }
                if !nack.missing.is_empty() && !nack.missing.contains(&chunk.header.index) {
                    continue;
                }
                if self.next() < 30 {
                    continue;
                }
                let mut header = chunk.header;
                header.flags |= flags::RETRANSMIT;
                let ready = self.r.add(&header, &chunk.payload, us(now + 1000));
                self.emit(ready);
            }
        }
    }
}

fn run(name: &str, whole: bool, max_nacks: i32, deadline_ms: i64) -> String {
    let mut r = FrameReassembler::new(Some(us(5000)), Some(us(deadline_ms * 1000)), MediaPacketType::Video);
    r.whole_frame_nack = whole;
    r.max_nacks_per_frame = max_nacks;
    let (seed, loss) = if name == "A" { (12345, 15) } else { (777, 35) };
    let mut run = Run { name, seed, r, sent: HashMap::new(), out: String::new() };
    let mut delayed: Vec<MediaChunk> = Vec::new();

    for i in 0..90i64 {
        let id = if i < 50 { i as u32 } else { (i + 3000) as u32 };
        let size = ((i * 1373) % 6000 + 1) as usize;
        let frame: Vec<u8> = (0..size).map(|k| (k as i64 * 31 + i) as u8).collect();
        let chunks = packetizer::packetize(MediaPacketType::Video, id, &frame, i * 16667, i % 20 == 0, 200, 4, i % 2 == 1).unwrap();
        run.sent.insert(id, chunks.clone());
        let mut now = i * 16000;
        let late = std::mem::take(&mut delayed);
        for chunk in &chunks {
            now += 50;
            let roll = run.next();
            if roll < loss {
                continue;
            }
            if roll < loss + 5 {
                delayed.push(chunk.clone());
                continue;
            }
            run.feed(chunk, now);
        }
        for chunk in &late {
            now += 50;
            run.feed(chunk, now);
        }
        run.tick(i * 16000 + 8000, i % 7 == 3);
        run.tick(i * 16000 + 14000, false);
    }
    let mut t = 90 * 16000;
    while t < 90 * 16000 + 300000 {
        run.tick(t, false);
        t += 10000;
    }
    let r = &run.r;
    writeln!(run.out, "{name} counters {} {} {} {} {} {} {} {} {}", r.frames_completed, r.frames_expired, r.frames_missing, r.frames_superseded,
        r.packets_recovered_by_fec, r.packets_recovered_by_nack, r.nacks_sent, r.resyncs, r.packets_rejected).unwrap();
    run.out
}

#[test]
fn matches_csharp_trace() {
    let actual = run("A", false, 3, 60) + &run("B", true, 2, 40);
    for (n, (a, e)) in actual.lines().zip(EXPECTED.lines()).enumerate() {
        assert_eq!(a, e, "linha {}", n + 1);
    }
    assert_eq!(actual.lines().count(), EXPECTED.lines().count());
}
