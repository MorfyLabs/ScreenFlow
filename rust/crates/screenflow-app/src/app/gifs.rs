//! Os GIFs das conversas, animados. Eles vão como arquivo (com uma imagem parada de prévia, para quem usa uma versão
//! antiga); aqui o arquivo vem sozinho quando o GIF aparece na tela, e fica guardado para tocar mesmo sem quem mandou.

use super::App;
use crate::sticker_art::{Art, decode_gif};
use egui::Context;
use screenflow_room::file_download::{FileDownload, FileDownloadState};
use screenflow_room::log;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Acima disto, o GIF fica como um arquivo comum: a pessoa baixa se quiser.
const MAX_BYTES: i64 = 24 * 1024 * 1024;
const MAX_FOLDER_BYTES: u64 = 512 * 1024 * 1024;
const SIDE: u32 = 640;
const PARALLEL: usize = 4;
const RETRY: Duration = Duration::from_secs(45);

#[derive(Default)]
pub(super) struct Gifs {
    opening: HashSet<String>,
    downloads: HashMap<String, FileDownload>,
    failed: HashMap<String, Instant>,
}

impl App {
    /// Abre (ou traz) os GIFs que a tela quis mostrar.
    pub(super) fn sync_gifs(&mut self, _ctx: &Context) {
        for share in self.shell.gifs().take_wanted() {
            let gifs = &self.gifs;
            let waiting = gifs.failed.get(&share).is_some_and(|at| at.elapsed() < RETRY);
            if waiting || gifs.opening.contains(&share) || gifs.downloads.contains_key(&share) || gifs.opening.len() >= PARALLEL {
                continue;
            }
            let Some((file, found, cached)) = self.files.gif(&share) else { continue };
            if file.size > MAX_BYTES {
                continue;
            }
            if let Some(path) = found {
                self.gifs.opening.insert(share.clone());
                self.jobs.run("GIF da conversa", move || std::fs::read(path).ok().and_then(|data| decode_gif(&data, SIDE)), move |app, ctx, decoded| {
                    app.gifs.opening.remove(&share);
                    match decoded {
                        Some(decoded) => app.shell.gifs().set(&share, Some(Art::load(ctx, &share, decoded))),
                        // Não é um GIF que abre: fica a imagem parada.
                        None => app.shell.gifs().set(&share, None),
                    }
                    ctx.request_repaint();
                });
                continue;
            }
            if gifs.downloads.len() >= PARALLEL {
                continue;
            }
            let (post, name) = (self.jobs.post(), share.clone());
            let download = self.files.fetch_gif(file, &cached, move |state| {
                let name = name.clone();
                match state {
                    FileDownloadState::Completed => post.send(move |app, ctx| {
                        app.gifs.downloads.remove(&name);
                        ctx.request_repaint();
                    }),
                    FileDownloadState::Failed | FileDownloadState::Paused | FileDownloadState::Canceled => post.send(move |app, _| {
                        app.gifs.downloads.remove(&name);
                        app.gifs.failed.insert(name, Instant::now());
                    }),
                    _ => {}
                }
            });
            match download {
                Some(download) => _ = self.gifs.downloads.insert(share, download),
                None => _ = self.gifs.failed.insert(share, Instant::now()),
            }
        }
    }

    /// O arquivo de um GIF da conversa, se já está neste PC.
    pub(super) fn gif_bytes(&self, share: &str) -> Option<Vec<u8>> {
        std::fs::read(self.files.gif(share)?.1?).ok()
    }

    pub(super) fn trim_gifs(&self) {
        let folder = self.files.gifs();
        self.jobs.run("limpar GIFs antigos", move || trim(&folder), |_, _, ()| {});
    }
}

/// Os mais antigos saem quando a pasta passa do limite.
fn trim(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "gif"))
        .filter_map(|entry| entry.metadata().ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), entry.path())))
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total <= MAX_FOLDER_BYTES {
            break;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => total -= size,
            Err(error) => log::debug(&format!("Um GIF antigo não foi apagado: {error}")),
        }
    }
}
