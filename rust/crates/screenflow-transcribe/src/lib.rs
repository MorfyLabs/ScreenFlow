//! A parte do transcritor que não depende do modelo: abrir o pacote baixado e cortar o áudio nas pausas.

use std::fs::{self, File};
use std::io;
use std::path::Path;

/// O som que o modelo recebe: mono, nesta taxa, em `f32` (little-endian na entrada do programa).
pub const SAMPLE_RATE: usize = 16_000;

/// Os arquivos do modelo que o programa usa (o resto do pacote fica de fora).
pub const MODEL_FILES: [&str; 4] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];

/// Um pedaço nunca passa disto, e o corte é procurado a partir do mínimo.
const LONGEST: usize = 25 * SAMPLE_RATE;
const SHORTEST: usize = 15 * SAMPLE_RATE;
const PAUSE: usize = SAMPLE_RATE / 5;

/// Corta o áudio em pedaços de até 25 s, cada corte no trecho mais silencioso, para não partir uma palavra. Juntos, os
/// pedaços são o áudio inteiro.
pub fn chunks(audio: &[f32]) -> Vec<&[f32]> {
    let mut rest = audio;
    let mut out = Vec::new();
    while rest.len() > LONGEST {
        let energy = |start: usize| rest[start..start + PAUSE].iter().map(|s| s * s).sum::<f32>();
        let quietest = (SHORTEST..=LONGEST - PAUSE).step_by(PAUSE / 4).min_by(|&a, &b| energy(a).total_cmp(&energy(b)));
        let cut = quietest.map_or(LONGEST, |start| start + PAUSE / 2);
        let (head, tail) = rest.split_at(cut);
        out.push(head);
        rest = tail;
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// O modelo está inteiro nesta pasta.
pub fn is_complete(folder: &Path) -> bool {
    MODEL_FILES.iter().all(|name| folder.join(name).is_file())
}

/// Abre o pacote `.tar.bz2` do modelo em `folder`. Só saem os arquivos de [`MODEL_FILES`], pelo nome (nenhum caminho de
/// dentro do pacote é usado), primeiro numa pasta ao lado: a pasta final só aparece com tudo dentro.
pub fn extract(archive: &Path, folder: &Path) -> io::Result<()> {
    let partial = folder.with_extension("abrindo");
    let _ = fs::remove_dir_all(&partial);
    fs::create_dir_all(&partial)?;
    let result = unpack(archive, &partial).and_then(|()| {
        if !is_complete(&partial) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "o pacote do modelo veio incompleto"));
        }
        let _ = fs::remove_dir_all(folder);
        fs::rename(&partial, folder)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result
}

fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    let mut package = tar::Archive::new(bzip2::read::BzDecoder::new(File::open(archive)?));
    for entry in package.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let wanted = MODEL_FILES.iter().find(|name| path.file_name().is_some_and(|found| found == **name));
        if let Some(name) = wanted.filter(|_| entry.header().entry_type().is_file()) {
            io::copy(&mut entry, &mut File::create(into.join(name))?)?;
        }
    }
    Ok(())
}
