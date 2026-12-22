//! A biblioteca de figurinhas e o arquivo de pacote: os mesmos casos dos testes da versão em C# (`StickerTests.cs`), e a
//! leitura de uma biblioteca e de um pacote gravados pela versão em C# 1.8.5 (a atualização lê o que já existe no PC).

use screenflow_media::sticker::{Sticker, StickerFrame, StickerFrameFormat};
use screenflow_media::sticker_library::{self, StickerLibrary, limits, pack_file};
use screenflow_media::voice_note::VoiceNote;
use screenflow_room::blob;
use screenflow_room::net_time::NetTime;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("sf-sticker-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn png(width: i32, height: i32, filler: usize) -> Vec<u8> {
    let mut data = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&width.to_be_bytes());
    data.extend_from_slice(&height.to_be_bytes());
    data.extend_from_slice(&[8, 6, 0, 0, 0, 1, 2, 3, 4]);
    data.extend(std::iter::repeat_n(7u8, filler));
    data
}

fn jpeg(width: i32, height: i32) -> Vec<u8> {
    let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    data.extend_from_slice(b"JFIF\0");
    data.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);
    data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 8, (height >> 8) as u8, height as u8, (width >> 8) as u8, width as u8]);
    data.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    data.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
    data.extend(std::iter::repeat_n(5u8, 60));
    data.extend_from_slice(&[0xFF, 0xD9]);
    data
}

fn audio() -> Vec<u8> {
    let packets: Vec<Vec<u8>> = (0..50).map(|i| vec![(i % 200 + 1) as u8; 80]).collect();
    VoiceNote::encode(&packets, &[10, 200, 30]).unwrap()
}

fn static_sticker(filler: usize) -> Vec<u8> {
    let frame = StickerFrame { delay_ms: 0, x: 0, y: 0, width: 256, height: 256, format: StickerFrameFormat::Png, color: png(256, 256, filler), alpha: Vec::new() };
    Sticker::write(256, 256, &[frame], 0, &[], 0).unwrap()
}

fn animated_sticker() -> Vec<u8> {
    let frame = |delay, x, y, width, height, format, color, alpha| StickerFrame { delay_ms: delay, x, y, width, height, format, color, alpha };
    let frames = [
        frame(100, 0, 0, 320, 240, StickerFrameFormat::JpegAlpha, jpeg(320, 240), png(320, 240, 40)),
        frame(80, 10, 20, 100, 50, StickerFrameFormat::Jpeg, jpeg(100, 50), Vec::new()),
        frame(120, 0, 0, 320, 240, StickerFrameFormat::Png, png(320, 240, 40), Vec::new()),
    ];
    Sticker::write(320, 240, &frames, 3, &audio(), 250).unwrap()
}

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn ids(list: &[sticker_library::StickerInfo]) -> Vec<String> {
    list.iter().map(|s| s.id.clone()).collect()
}

#[test]
fn packs_favorites_and_recents_work() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let pack = library.create_pack(Some("  Memes da turma "), "Kayky", Uuid::new_v4()).unwrap();
    assert_eq!(pack.name, "Memes da turma");
    let first = library.add(&static_sticker(40), Some("Joinha"), Some(&tags(&["ok", "Legal"])), Some(pack.id), true).unwrap();
    let second = library.add(&animated_sticker(), Some("Pulo do gato"), None, Some(pack.id), true).unwrap();
    assert!(second.animated);
    assert!(second.has_audio());
    assert_eq!(first.tags, tags(&["ok", "legal"]));
    assert!(library.add(&[1, 2, 3], Some("lixo"), None, Some(pack.id), false).is_none());
    assert_eq!(library.in_pack(pack.id).len(), 2);
    // A mesma figurinha não entra duas vezes no pacote.
    assert!(library.add(&static_sticker(40), Some("Joinha de novo"), None, Some(pack.id), false).is_some());
    assert_eq!(library.in_pack(pack.id).len(), 2);

    assert!(library.set_favorite(&second.id, true));
    assert!(!library.set_favorite(&second.id, true));
    assert!(library.is_favorite(&second.id));
    library.mark_used(&first.id);
    library.mark_used(&second.id);
    assert_eq!(ids(&library.recents()), [second.id.clone(), first.id.clone()]);

    assert!(library.move_sticker(pack.id, &second.id, 0));
    assert_eq!(library.in_pack(pack.id)[0].id, second.id);
    assert!(library.set_cover(pack.id, &first.id));
    assert_eq!(library.find_pack(pack.id).unwrap().cover_id(), Some(first.id.as_str()));
    assert!(library.rename_pack(pack.id, Some("Clássicos")));
    assert!(!library.rename_pack(pack.id, Some("   ")));
    assert!(library.rename(&first.id, Some("Positivo"), Some(&tags(&["joia"]))));

    // Abre de novo do disco igual.
    let again = StickerLibrary::new(folder.join("lib"));
    let packs = again.packs();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].name, "Clássicos");
    assert_eq!(packs[0].creator, "Kayky");
    assert_eq!(packs[0].stickers, [second.id.clone(), first.id.clone()]);
    assert_eq!(again.find(&first.id).unwrap().name, "Positivo");
    assert!(again.find(&first.id).unwrap().mine);
    assert_eq!(again.read(&first.id).unwrap(), static_sticker(40));
    assert!(again.is_favorite(&second.id));
    assert_eq!(again.find(&first.id), library.find(&first.id));
}

#[test]
fn search_ignores_accents_and_looks_at_names_tags_and_packs() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let pack = library.create_pack(Some("Reações"), "Ana", Uuid::nil()).unwrap();
    library.add(&static_sticker(40), Some("Coração"), Some(&tags(&["amor"])), Some(pack.id), false);
    library.add(&animated_sticker(), Some("Pulo"), Some(&tags(&["festa"])), Some(pack.id), false);
    let names = |query: &str| library.search(Some(query)).into_iter().map(|s| s.name).collect::<Vec<_>>();
    assert_eq!(names("coracao"), ["Coração"]);
    assert_eq!(names("AMOR"), ["Coração"]);
    assert_eq!(names("reacoes").len(), 2);
    assert_eq!(names("festa reações"), ["Pulo"]);
    assert!(names("   ").is_empty());
    assert!(names("gato").is_empty());
}

#[test]
fn stickers_nobody_uses_are_deleted_with_their_files() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let pack = library.create_pack(Some("Um"), "Ana", Uuid::nil()).unwrap();
    let other = library.create_pack(Some("Dois"), "Ana", Uuid::nil()).unwrap();
    let info = library.add(&static_sticker(40), Some("Sozinha"), None, Some(pack.id), false).unwrap();
    let file = folder.join("lib").join("stickers").join(format!("{}.sfst", info.id));
    assert!(file.exists());
    assert!(library.add_to_pack(other.id, &info.id));
    assert!(library.delete_pack(pack.id));
    assert!(file.exists());
    assert!(library.set_favorite(&info.id, true));
    assert!(library.remove_from_pack(other.id, &info.id));
    assert!(file.exists());
    assert!(library.set_favorite(&info.id, false));
    assert!(!file.exists());
    assert!(library.find(&info.id).is_none());

    let again = library.add(&static_sticker(40), Some("De novo"), None, Some(other.id), false).unwrap();
    assert!(library.delete(&again.id));
    assert!(!file.exists());
    assert!(library.in_pack(other.id).is_empty());
}

#[test]
fn a_changed_file_on_disk_is_not_trusted() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let pack = library.create_pack(Some("Um"), "Ana", Uuid::nil()).unwrap();
    let info = library.add(&static_sticker(40), Some("Joinha"), None, Some(pack.id), false).unwrap();
    fs::write(folder.join("lib").join("stickers").join(format!("{}.sfst", info.id)), static_sticker(90)).unwrap();
    assert!(library.read(&info.id).is_none());
}

#[test]
fn a_broken_list_starts_over_and_keeps_a_copy() {
    let folder = Folder::new();
    let lib = folder.join("lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("biblioteca.json"), "{ não é json").unwrap();
    let library = StickerLibrary::new(&lib);
    assert!(library.packs().is_empty());
    assert!(lib.join("biblioteca.json.bad").exists());
    assert!(library.create_pack(Some("Novo"), "Ana", Uuid::nil()).is_some());
    // Um campo com o tipo errado também perde a lista (como o System.Text.Json).
    fs::write(lib.join("biblioteca.json"), r#"{"version":1,"packs":[{"id":"00000000-0000-0000-0000-000000000001","imported":"sim"}]}"#).unwrap();
    assert!(StickerLibrary::new(&lib).packs().is_empty());
}

#[test]
fn recents_and_pack_size_have_limits() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let pack = library.create_pack(Some("Grande"), "Ana", Uuid::nil()).unwrap();
    let mut list = Vec::new();
    for i in 0..limits::MAX_RECENTS + 3 {
        let info = library.add(&static_sticker(40 + i), Some(&format!("n{i}")), None, Some(pack.id), false).unwrap();
        library.mark_used(&info.id);
        list.push(info.id);
    }
    assert_eq!(library.recents().len(), limits::MAX_RECENTS);
    assert_eq!(&library.recents()[0].id, list.last().unwrap());
    for i in list.len()..limits::MAX_STICKERS_PER_PACK {
        assert!(library.add(&static_sticker(40 + i), None, None, Some(pack.id), false).is_some());
    }
    assert!(library.add(&static_sticker(9999), Some("sobrando"), None, Some(pack.id), false).is_none());
    assert_eq!(library.in_pack(pack.id).len(), limits::MAX_STICKERS_PER_PACK);
}

#[test]
fn pack_files_export_and_import() {
    let folder = Folder::new();
    let mine = StickerLibrary::new(folder.join("minha"));
    let creator = Uuid::new_v4();
    let pack = mine.create_pack(Some("Da turma"), "Kayky", creator).unwrap();
    let a = mine.add(&static_sticker(40), Some("Joinha"), Some(&tags(&["ok"])), Some(pack.id), true).unwrap();
    let b = mine.add(&animated_sticker(), Some("Pulo"), None, Some(pack.id), true).unwrap();
    mine.set_cover(pack.id, &b.id);
    let file = mine.export_pack(pack.id).unwrap();
    // O mesmo pacote dá sempre o mesmo arquivo.
    assert_eq!(mine.export_pack(pack.id).unwrap(), file);

    // O gerador em C# importou com o relógio parado em um dia depois do relógio da biblioteca.
    let tomorrow = NetTime::parse_json("2026-12-18T15:04:05.1234567-03:00").unwrap();
    let friend = StickerLibrary::with_clock(folder.join("amiga"), Box::new(move || tomorrow));
    let result = friend.import_pack(&file).unwrap();
    assert!(!result.merged);
    assert_eq!((result.added, result.already_had, result.skipped), (2, 0, 0));
    assert_eq!(result.pack.id, pack.id);
    assert_eq!(result.pack.name, "Da turma");
    assert_eq!(result.pack.creator, "Kayky");
    assert_eq!(result.pack.creator_id, creator);
    assert!(result.pack.imported);
    assert_eq!(result.pack.cover_id(), Some(b.id.as_str()));
    assert_eq!(result.pack.stickers, [a.id.clone(), b.id.clone()]);
    assert_eq!(friend.find(&a.id).unwrap().name, "Joinha");
    assert_eq!(friend.find(&a.id).unwrap().tags, tags(&["ok"]));
    assert!(!friend.find(&a.id).unwrap().mine);
    assert_eq!(friend.read(&b.id).unwrap(), animated_sticker());

    // Importar de novo junta (nada repetido); uma figurinha nova no pacote entra.
    mine.add(&static_sticker(77), Some("Nova"), None, Some(pack.id), true);
    let newer = mine.export_pack(pack.id).unwrap();
    let merged = friend.import_pack(&newer).unwrap();
    assert!(merged.merged);
    assert_eq!((merged.added, merged.already_had), (1, 2));
    assert_eq!(friend.in_pack(pack.id).len(), 3);
    assert_eq!(friend.packs().len(), 1);

    assert!(mine.export_pack(Uuid::new_v4()).is_err());
    let empty = mine.create_pack(Some("Vazio"), "Kayky", creator).unwrap();
    assert_eq!(mine.export_pack(empty.id).unwrap_err(), "O pacote está vazio.");
}

fn zip_of(entries: &[(&str, Vec<u8>, CompressionMethod)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, method) in entries {
        zip.start_file(*name, SimpleFileOptions::default().compression_method(*method)).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn manifest(id: Uuid, stickers: &[&str]) -> Vec<u8> {
    let list: Vec<String> = stickers.iter().map(|s| format!(r#"{{"id":"{s}","name":"n"}}"#)).collect();
    format!(r#"{{"format":"screenflow-figurinhas","version":1,"id":"{id}","name":"Teste","creator":"X","stickers":[{}]}}"#, list.join(",")).into_bytes()
}

#[test]
fn pack_files_are_checked_before_anything_is_kept() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let d = CompressionMethod::Deflated;
    // Não é zip, ou é zip sem pack.json.
    assert!(library.import_pack(&[1, 2, 3, 4]).is_err());
    assert!(library.import_pack(&zip_of(&[("outra.txt", vec![1], d)])).is_err());
    // Formato de outro programa.
    assert!(library.import_pack(&zip_of(&[("pack.json", br#"{"format":"x","version":1}"#.to_vec(), d)])).is_err());

    let good = static_sticker(40);
    let good_id = blob::id_of(&good);
    let liar = animated_sticker();
    let liar_id = blob::id_of(&static_sticker(55));
    let junk = vec![9u8, 9, 9];
    let junk_id = blob::id_of(&junk);
    let file = zip_of(&[
        ("pack.json", manifest(Uuid::new_v4(), &[&good_id, &liar_id, &junk_id, "../../windows/system32/x", &good_id]), d),
        (&format!("stickers/{good_id}.sfst"), good.clone(), d),
        (&format!("stickers/{liar_id}.sfst"), liar, d),
        (&format!("stickers/{junk_id}.sfst"), junk.clone(), d),
        ("stickers/../../evil.sfst", good.clone(), d),
        ("../fora.sfst", good.clone(), d),
    ]);
    let result = library.import_pack(&file).unwrap();
    assert_eq!(result.added, 1);
    assert_eq!(result.skipped, 4);
    assert_eq!(result.pack.stickers, std::slice::from_ref(&good_id));
    assert!(!folder.join("evil.sfst").exists());
    assert!(!folder.join("fora.sfst").exists());
    let files: Vec<String> = fs::read_dir(folder.join("lib").join("stickers")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(files, [format!("{good_id}.sfst")]);

    // Pacote sem nenhuma figurinha boa.
    let none = zip_of(&[("pack.json", manifest(Uuid::new_v4(), &[&junk_id]), d), (&format!("stickers/{junk_id}.sfst"), junk, d)]);
    assert_eq!(library.import_pack(&none).unwrap_err(), "O pacote não tem nenhuma figurinha que abra.");
}

#[test]
fn a_bomb_inside_the_pack_stops_at_the_limit() {
    let folder = Folder::new();
    let library = StickerLibrary::new(folder.join("lib"));
    let good = static_sticker(40);
    let good_id = blob::id_of(&good);
    let bomb = vec![0u8; 64 * 1024 * 1024];
    let bomb_id = blob::id_of(&bomb);
    let d = CompressionMethod::Deflated;
    let file = zip_of(&[
        ("pack.json", manifest(Uuid::new_v4(), &[&bomb_id, &good_id]), d),
        (&format!("stickers/{bomb_id}.sfst"), bomb, d),
        (&format!("stickers/{good_id}.sfst"), good, d),
    ]);
    assert!(file.len() < 1024 * 1024);
    let result = library.import_pack(&file).unwrap();
    assert_eq!(result.pack.stickers, std::slice::from_ref(&good_id));
    assert_eq!(result.skipped, 1);

    // Um zip com partes demais nem é aberto.
    let mut entries = vec![("pack.json".to_string(), manifest(Uuid::new_v4(), &[&good_id]))];
    for i in 0..=pack_file::MAX_ENTRIES {
        entries.push((format!("x/{i}"), Vec::new()));
    }
    let list: Vec<(&str, Vec<u8>, CompressionMethod)> = entries.iter().map(|(n, data)| (n.as_str(), data.clone(), d)).collect();
    assert_eq!(library.import_pack(&zip_of(&list)).unwrap_err(), "O pacote tem arquivos demais.");
}

#[test]
fn names_and_tags_are_cleaned() {
    assert_eq!(sticker_library::clean_pack_name(Some("  a\u{0}b  c ")), "ab c");
    let long = "x".repeat(39) + "😀z";
    // O nome da figurinha já corta antes da metade do emoji (`ChatStickers.CleanName`).
    assert_eq!(sticker_library::clean_pack_name(Some(&long)), "x".repeat(39));
    assert_eq!(
        sticker_library::clean_tags(["Ok", "ok", " ", "ÁRVORE", "a", "b", "c", "d", "e", "f", "g"].into_iter().map(Some)),
        ["ok", "árvore", "a", "b", "c", "d", "e", "f"]
    );
    assert_eq!(sticker_library::fold(Some("  Ação\tÉ  ")), "acao e");
    assert_eq!(sticker_library::fold(None), "");
}

/// Uma biblioteca e um pacote gravados pela versão em C# 1.8.5 (`tests/data/stickers-1.8.5`): a lista abre igual, as
/// figurinhas leem e o pacote importa.
#[test]
fn reads_what_the_csharp_version_wrote() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/stickers-1.8.5");
    let folder = Folder::new();
    let lib = folder.join("lib");
    copy_dir(&data.join("lib"), &lib);
    let library = StickerLibrary::new(&lib);
    let expected = fs::read_to_string(data.join("esperado.txt")).unwrap().replace("\r\n", "\n");
    assert_eq!(dump(&library), expected);
    for pack in library.packs() {
        for info in library.in_pack(pack.id) {
            assert!(library.read(&info.id).is_some(), "{}", info.id);
        }
    }
    // O gerador em C# importou com o relógio parado em um dia depois do relógio da biblioteca.
    let tomorrow = NetTime::parse_json("2026-12-18T15:04:05.1234567-03:00").unwrap();
    let friend = StickerLibrary::with_clock(folder.join("amiga"), Box::new(move || tomorrow));
    let result = friend.import_pack(&fs::read(data.join("pacote.sfpack")).unwrap()).unwrap();
    let expected_import = fs::read_to_string(data.join("importado.txt")).unwrap().replace("\r\n", "\n");
    let text = format!("{} {} {} {}\n{}", result.added, result.already_had, result.skipped, result.merged, dump(&friend));
    assert_eq!(text, expected_import);
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// O estado da biblioteca em texto (o mesmo formato que o programa em C# escreve).
pub fn dump(library: &StickerLibrary) -> String {
    let mut out = String::new();
    for pack in library.packs() {
        out += &format!(
            "pack {} {:?} cover={:?} created={} creator={:?} creatorId={} imported={} stickers={}\n",
            pack.id,
            pack.name,
            pack.cover_id().unwrap_or("-"),
            pack.created.to_json(),
            pack.creator,
            pack.creator_id,
            pack.imported,
            pack.stickers.join(",")
        );
        for info in library.in_pack(pack.id) {
            out += &format!(
                "  sticker {} {:?} tags={} size={} {}x{} animated={} audio={} mine={} added={} {:?}\n",
                info.id,
                info.name,
                info.tags.join(","),
                info.size,
                info.width,
                info.height,
                info.animated,
                info.audio_ms,
                info.mine,
                info.added.to_json(),
                info.description()
            );
        }
    }
    out += &format!("favorites={}\n", ids(&library.favorites()).join(","));
    out += &format!("recents={}\n", ids(&library.recents()).join(","));
    out
}
