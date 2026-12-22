//! Sem a biblioteca do RNNoise, o filtro fica indisponível e o quadro passa como está (o microfone segue sem o filtro).

use screenflow_session::noise::NoiseSuppressor;

#[test]
fn without_the_library_the_frame_is_left_alone() {
    // SAFETY: este programa de teste só tem este teste; nada mais lê o ambiente ao mesmo tempo.
    unsafe { std::env::set_var("SCREENFLOW_RNNOISE_DIR", std::env::temp_dir().join("screenflow-sem-rnnoise")) };
    let mut noise = NoiseSuppressor::new();
    assert!(!noise.available());
    let mut frame: Vec<f32> = (0..960).map(|i| (i as f32 * 0.01).sin() * 2.0).collect();
    let before = frame.clone();
    assert_eq!(noise.process(&mut frame), 0.0);
    assert_eq!(frame, before);
}
