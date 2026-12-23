use screenflow_transcribe::{MODEL_FILES, SAMPLE_RATE, chunks, extract, is_complete};
use std::fs;
use std::io::Write;

#[test]
fn long_audio_is_cut_at_the_pauses_and_nothing_is_lost() {
    // 60 s de som com uma pausa nos segundos 20 e 40.
    let mut audio = vec![0.5f32; 60 * SAMPLE_RATE];
    for pause in [20, 40] {
        audio[pause * SAMPLE_RATE..pause * SAMPLE_RATE + SAMPLE_RATE / 2].fill(0.0);
    }
    let pieces = chunks(&audio);
    assert_eq!(pieces.iter().map(|p| p.len()).sum::<usize>(), audio.len());
    assert!(pieces.iter().all(|p| p.len() <= 25 * SAMPLE_RATE), "{:?}", pieces.iter().map(|p| p.len()).collect::<Vec<_>>());
    assert!((20 * SAMPLE_RATE..=20 * SAMPLE_RATE + SAMPLE_RATE / 2).contains(&pieces[0].len()));
    assert_eq!(chunks(&audio[..SAMPLE_RATE]).len(), 1);
    assert!(chunks(&[]).is_empty());
}

fn package(path: &std::path::Path, names: &[&str]) {
    let mut tar = tar::Builder::new(bzip2::write::BzEncoder::new(fs::File::create(path).unwrap(), bzip2::Compression::fast()));
    for name in names {
        let data = name.as_bytes();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, format!("modelo/{name}"), data).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap().flush().unwrap();
}

#[test]
fn the_package_opens_only_when_it_has_everything() {
    let base = std::env::temp_dir().join(format!("sf-transcrever-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();
    let (archive, folder) = (base.join("modelo.tar.bz2"), base.join("modelo"));
    package(&archive, &MODEL_FILES[..3]);
    assert!(extract(&archive, &folder).is_err());
    assert!(!folder.exists() && !folder.with_extension("abrindo").exists());
    package(&archive, &[MODEL_FILES[0], MODEL_FILES[1], MODEL_FILES[2], MODEL_FILES[3], "sobra.wav"]);
    extract(&archive, &folder).unwrap();
    assert!(is_complete(&folder));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
    fs::remove_dir_all(base).unwrap();
}
