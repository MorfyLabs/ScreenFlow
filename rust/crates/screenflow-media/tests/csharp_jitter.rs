//! O buffer de reprodução contra a 1.8.5: os casos saem do `JitterBuffer` do C# (copiado do `AudioPipeline.cs` com o
//! relógio trocado por um controlado). Cada leitura confere o hash de tudo o que foi escrito no vetor de saída (inclusive
//! as sobras fora do trecho pedido), o quanto ficou guardado, o alvo, as falhas e os pulos.

use screenflow_media::playback::JitterBuffer;
use std::time::Duration;

fn fnv(values: &[f32]) -> String {
    let mut hash: u64 = 14695981039346656037;
    for v in values {
        for b in v.to_bits().to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(1099511628211);
        }
    }
    format!("{hash:016x}")
}

fn n<T: std::str::FromStr>(s: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    s.parse().unwrap()
}

fn ticks(s: &str) -> Duration {
    Duration::from_nanos(n::<u64>(s) * 100)
}

#[test]
fn jitter_buffer_matches_csharp() {
    let data = include_str!("data/csharp-jitter-1.8.5.txt");
    let mut buffer: Option<JitterBuffer> = None;
    let (mut reads, mut writes, mut scenarios) = (0, 0, 0);
    for (index, line) in data.lines().enumerate() {
        let at = format!("linha {}: {line}", index + 1);
        let p: Vec<&str> = line.split('\t').collect();
        let state = |b: &JitterBuffer, from: usize| {
            assert_eq!(b.buffered_ticks(), n::<i64>(p[from]), "{at}: guardado");
            assert_eq!(b.target_ms(), n::<i32>(p[from + 1]), "{at}: alvo");
            if p.len() > from + 2 {
                assert_eq!(b.underruns(), n::<i64>(p[from + 2]), "{at}: falhas");
                assert_eq!(b.skips(), n::<i64>(p[from + 3]), "{at}: pulos");
            }
        };
        match p[0] {
            "jb" => {
                buffer = Some(JitterBuffer::new(n(p[2]), n(p[3]), p[4] == "1").expect(&at));
                scenarios += 1;
            }
            "w" => {
                let b = buffer.as_mut().unwrap();
                let length: usize = n(p[2]);
                let mut phase: i32 = n(p[3]);
                let amplitude = f32::from_bits(u32::from_str_radix(p[4], 16).unwrap());
                let samples: Vec<f32> = (0..length)
                    .map(|i| {
                        let saw = ((phase * 37) % 2001 - 1000) as f32 / 1000.0;
                        phase += 1;
                        amplitude * saw * if i % 2 == 0 { 1.0 } else { 0.5 }
                    })
                    .collect();
                b.write(&samples, ticks(p[1]));
                state(b, 5);
                writes += 1;
            }
            "r" => {
                let b = buffer.as_mut().unwrap();
                let count: usize = n(p[2]);
                let offset: usize = n(p[3]);
                let mut output = vec![7f32; count + 8];
                let returned = b.read(&mut output, offset, count, ticks(p[1]));
                assert_eq!(returned, n::<usize>(p[4]), "{at}");
                assert_eq!(fnv(&output), p[5], "{at}: som lido");
                state(b, 6);
                reads += 1;
            }
            "t" => {}
            "v" => buffer.as_mut().unwrap().volume = f32::from_bits(u32::from_str_radix(p[1], 16).unwrap()),
            "c" => {
                let b = buffer.as_mut().unwrap();
                b.clear();
                state(b, 1);
            }
            other => panic!("{at}: tipo desconhecido {other}"),
        }
    }
    assert_eq!(scenarios, 120);
    assert!(reads > 10_000 && writes > 10_000, "{reads} leituras, {writes} escritas");
}
