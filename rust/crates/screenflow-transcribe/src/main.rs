//! `ScreenFlow-Transcrever`: o app abre, entrega o som e lê o texto. Nada é gravado nem registrado: o som chega pela
//! entrada padrão e o texto sai pela saída padrão.
//!
//! `extrair <pacote.tar.bz2> <pasta>` abre o modelo baixado. `transcrever <pasta>` lê `f32` mono de 16 kHz até o fim da
//! entrada e escreve o texto em UTF-8.

use screenflow_transcribe::{SAMPLE_RATE, chunks, extract, is_complete};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;

/// Uma hora de áudio: muito além da mensagem de voz mais longa (5 minutos).
const MAX_INPUT: u64 = 3600 * SAMPLE_RATE as u64 * 4;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match (args.first().and_then(|a| a.to_str()), &args[args.len().min(1)..]) {
        (Some("extrair"), [archive, folder]) => extract(Path::new(archive), Path::new(folder)).map_err(|e| e.to_string()),
        (Some("transcrever"), [folder]) => transcribe(Path::new(folder)),
        _ => Err("uso: extrair <pacote> <pasta> | transcrever <pasta>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn transcribe(folder: &Path) -> Result<(), String> {
    if !is_complete(folder) {
        return Err("o modelo não está nesta pasta".into());
    }
    let mut bytes = Vec::new();
    std::io::stdin().take(MAX_INPUT).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let audio: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    drop(bytes);
    // De dentro da pasta, só com os nomes: o motor não precisa lidar com acentos no caminho do usuário.
    std::env::set_current_dir(folder).map_err(|e| e.to_string())?;
    let mut config = OfflineRecognizerConfig::default();
    let model = &mut config.model_config;
    model.transducer.encoder = Some("encoder.int8.onnx".into());
    model.transducer.decoder = Some("decoder.int8.onnx".into());
    model.transducer.joiner = Some("joiner.int8.onnx".into());
    model.tokens = Some("tokens.txt".into());
    model.model_type = Some("nemo_transducer".into());
    model.num_threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4) as i32);
    let recognizer = OfflineRecognizer::create(&config).ok_or("o modelo não abriu")?;
    let mut text = Vec::new();
    for chunk in chunks(&audio) {
        let stream = recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, chunk);
        recognizer.decode(&stream);
        let said = stream.get_result().ok_or("o modelo não respondeu")?.text;
        if !said.trim().is_empty() {
            text.push(said.trim().to_owned());
        }
    }
    std::io::stdout().write_all(text.join(" ").as_bytes()).map_err(|e| e.to_string())
}
