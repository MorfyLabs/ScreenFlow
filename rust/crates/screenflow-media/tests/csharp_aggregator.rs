//! O agregador de estatísticas dos espectadores conferido com vetores gerados pela versão em C# 1.8.5.

use screenflow_media::aggregator::LinkAggregator;
use screenflow_protocol::control::Stats;
use std::time::Duration;
use uuid::Uuid;

fn bits(text: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(text, 16).unwrap())
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn id(index: &str) -> Uuid {
    // new Guid(i + 1, 0, 0, bytes zerados): os 4 primeiros bytes em little-endian no .NET, impressos em big-endian.
    Uuid::from_u128(u128::from(index.parse::<u32>().unwrap() + 1) << 96)
}

fn ticks(text: &str) -> Duration {
    Duration::from_nanos(text.parse::<u64>().unwrap() * 100)
}

#[test]
fn matches_csharp() {
    let data = include_str!("data/csharp-aggregator-1.8.5.txt");
    let mut aggregator = LinkAggregator::new();
    let (mut worst_some, mut worst_none) = (0, 0);
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let fail = |got: String| panic!("linha {}: {line}\n  rust: {got}", number + 1);
        match f[0] {
            "new" => aggregator = LinkAggregator::new(),
            "rep" => {
                let stats = Stats {
                    loss_rate: bits(f[3]),
                    round_trip_ms: bits(f[4]),
                    received_kbps: bits(f[5]),
                    decode_fps: bits(f[6]),
                    latency_ms: bits(f[7]),
                    jitter_ms: bits(f[8]),
                };
                aggregator.report(id(f[1]), stats, ticks(f[2]));
                let baseline = aggregator.baseline_rtt(id(f[1]));
                if !same(baseline, bits(f[9])) || aggregator.count().to_string() != f[10] {
                    fail(format!("{baseline} {}", aggregator.count()));
                }
            }
            "rm" => {
                aggregator.remove(id(f[1]));
                if aggregator.count().to_string() != f[2] {
                    fail(aggregator.count().to_string());
                }
            }
            "worst" => {
                let active: Vec<Uuid> = if f[2].is_empty() { vec![] } else { f[2].split(',').map(id).collect() };
                let got = aggregator.worst(ticks(f[1]), active, bits(f[3]), bits(f[4]));
                match (got, f[5]) {
                    (None, "-") => worst_none += 1,
                    (Some(s), _) if f.len() == 13 => {
                        let want: Vec<f64> = f[5..].iter().map(|v| bits(v)).collect();
                        let have = [s.loss_rate, s.round_trip_ms, s.received_kbps, s.decode_fps, s.sent_fps, s.sent_kbps, s.jitter_ms, s.rtt_excess_ms];
                        if !have.iter().zip(&want).all(|(a, b)| same(*a, *b)) {
                            fail(format!("{have:?}"));
                        }
                        worst_some += 1;
                    }
                    (got, _) => fail(format!("{got:?}")),
                }
            }
            other => panic!("tipo desconhecido: {other}"),
        }
    }
    assert!(worst_some >= 600 && worst_none >= 600, "{worst_some} {worst_none}");
}
