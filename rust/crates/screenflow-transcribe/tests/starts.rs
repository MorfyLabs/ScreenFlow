//! O programa abre (no Windows isso confere a ligação com o sherpa-onnx) e explica como se usa.

#[test]
fn the_program_starts_and_refuses_bad_arguments() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ScreenFlow-Transcrever")).output().expect("o programa abre");
    assert!(!out.status.success());
    assert!(!out.stderr.is_empty());
}
