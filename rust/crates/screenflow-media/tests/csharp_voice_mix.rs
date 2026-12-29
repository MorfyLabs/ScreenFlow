//! A saída da voz da sala conferida com a 1.8.5: os vetores vêm dos mesmos provedores do `VoiceOutput` (mixer do NAudio,
//! ganhos em rampa, limitador e avisos), copiados de `VoiceMedia.cs` e `AudioMixer.cs`, com os buffers no relógio
//! controlado. Pessoas entram e saem do mix, escrevem, tocam avisos, ensurdecem e mudam os volumes; cada leitura tem de
//! dar os mesmos floats (hash FNV-1a) e o mesmo número de vezes que o limitador agiu. Os avisos usam seno: no Windows a
//! libm é outra e os floats podem diferir no último bit, então lá só a contagem é conferida.

use screenflow_media::voice_mix::VoiceMix;
use std::time::Duration;

fn n<T: std::str::FromStr>(s: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    s.parse().unwrap()
}

fn f(s: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(s, 16).unwrap())
}

fn ticks(s: &str) -> Duration {
    Duration::from_nanos(n::<u64>(s) * 100)
}

fn fnv(values: &[f32]) -> String {
    let mut hash: u64 = 14695981039346656037;
    for value in values {
        let bits = value.to_bits();
        for b in 0..4 {
            hash ^= u64::from((bits >> (8 * b)) & 0xff);
            hash = hash.wrapping_mul(1099511628211);
        }
    }
    format!("{hash:016x}")
}

/// Os avisos da 1.8.5 (entrou, saiu, mudo, voltou). Os de hoje são outros; os vetores continuam valendo para o mixer.
fn old_cue(index: usize) -> Vec<f32> {
    let notes: [(f64, i32); 2] = [[(587.33, 85), (880.00, 140)], [(880.00, 85), (587.33, 140)], [(523.25, 70), (392.00, 90)], [(392.00, 70), (523.25, 90)]][index];
    let amplitude = if index >= 2 { 0.12 } else { 0.16 };
    let mut out = Vec::new();
    for (hz, ms) in notes {
        let count = ms * 48;
        for i in 0..count {
            let t = f64::from(i) / 48_000.0;
            let attack = (f64::from(i) / (48_000.0 * 0.006)).min(1.0);
            let release = (f64::from(count - i) / (48_000.0 * 0.03)).min(1.0);
            let tone = (2.0 * std::f64::consts::PI * hz * t).sin() + 0.25 * (4.0 * std::f64::consts::PI * hz * t).sin();
            let value = (tone * amplitude * attack * release) as f32;
            out.extend([value, value]);
        }
    }
    out
}

#[test]
fn voice_output_mix_matches_csharp() {
    let text = include_str!("data/csharp-voicemix-1.8.5.txt");
    let mut mix: Option<VoiceMix> = None;
    let mut streams = Vec::new();
    let mut now = Duration::ZERO;
    let mut reads = 0;
    for (line, row) in text.lines().enumerate() {
        let p: Vec<&str> = row.split('\t').collect();
        let at = format!("linha {}", line + 1);
        match p[0] {
            "mix" => {
                mix = Some(VoiceMix::new(f(p[2]), f(p[3]), f(p[4])));
                streams.clear();
                now = ticks(p[5]);
            }
            "add" => streams.push(mix.as_mut().unwrap().add_stream()),
            "rm" => {
                let stream = streams.remove(n::<usize>(p[1]));
                mix.as_mut().unwrap().remove_stream(&stream);
            }
            "w" => {
                let (length, start, amplitude) = (n::<usize>(p[2]), n::<i64>(p[3]), f(p[4]));
                let samples: Vec<f32> = (0..length)
                    .map(|i| {
                        let phase = start + i as i64;
                        let saw = ((phase * 37) % 2001 - 1000) as f32 / 1000.0;
                        amplitude * saw * if i % 2 == 0 { 1.0 } else { 0.5 }
                    })
                    .collect();
                streams[n::<usize>(p[1])].lock().unwrap().write(&samples, now);
            }
            "cue" => mix.as_mut().unwrap().play_samples(old_cue(n::<usize>(p[1]))),
            "deaf" => mix.as_mut().unwrap().set_deafened(p[1] == "1"),
            "vol" => mix.as_mut().unwrap().set_volume(f(p[1])),
            "bus" => mix.as_mut().unwrap().set_bus_gains(f(p[1]), f(p[2])),
            "pv" => streams[n::<usize>(p[1])].lock().unwrap().volume = f(p[2]),
            "r" => {
                now = ticks(p[1]);
                let count = n::<usize>(p[2]);
                let mut output = vec![0f32; count];
                let mix = mix.as_mut().unwrap();
                assert_eq!(mix.read(&mut output, now), n::<usize>(p[3]), "{at}");
                if cfg!(not(windows)) {
                    assert_eq!(fnv(&output), p[4], "{at}: som");
                }
                assert_eq!(mix.limiter_engaged(), n::<i64>(p[5]), "{at}: limitador");
                reads += 1;
            }
            other => panic!("{at}: {other}"),
        }
    }
    assert_eq!(reads, 9267);
}
