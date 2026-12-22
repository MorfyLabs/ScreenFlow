//! O cancelamento de ruído conferido com a 1.8.5: o `NoiseSuppressor` em C# (com o mesmo `librnnoise.so` do pacote
//! YellowDogMan.RRNoise.NET) limpou quadros de silêncio, tom com ruído, ruído só, amostras fora da faixa e tamanhos que
//! não são múltiplos de 10 ms; a porta em Rust tem de dar os mesmos bits e a mesma chance de voz.

use screenflow_session::noise::NoiseSuppressor;

fn floats(hex: &str) -> Vec<f32> {
    (0..hex.len() / 8).map(|i| f32::from_bits(u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16).unwrap())).collect()
}

fn ready() -> bool {
    if std::env::var_os("SCREENFLOW_RNNOISE_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_RNNOISE_DIR não definido no CI");
        eprintln!("SCREENFLOW_RNNOISE_DIR não definido: teste pulado.");
        return false;
    }
    true
}

#[test]
fn same_bits_as_the_csharp_version() {
    if !ready() {
        return;
    }
    let mut noise = NoiseSuppressor::new();
    assert!(noise.available(), "RNNoise carregado");
    let data = include_str!("data/csharp-rnnoise-1.8.5.txt");
    let mut lines = data.lines();
    let mut frames = 0;
    while let (Some(input), Some(output)) = (lines.next(), lines.next()) {
        let mut frame = floats(input.strip_prefix("in ").unwrap());
        let (voice, expected) = output.strip_prefix("out ").unwrap().split_once(' ').unwrap();
        let got = noise.process(&mut frame);
        assert_eq!(got.to_bits(), u32::from_str_radix(voice, 16).unwrap(), "chance de voz do quadro {frames}");
        let expected = floats(expected);
        assert_eq!(frame.len(), expected.len());
        for (i, (a, b)) in frame.iter().zip(&expected).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "quadro {frames}, amostra {i}");
        }
        frames += 1;
    }
    assert_eq!(frames, 8);
}
