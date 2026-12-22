//! As fotos das pessoas na janela: o arquivo de cada uma vira uma textura, e a sua troca nas Configurações.

use super::App;
use crate::desk::{FileDialog, Filter};
use crate::pictures;
use crate::ui::toast::ToastKind;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct PhotoCache {
    /// As fotos já abertas, pelo arquivo (nada: o arquivo não é uma foto que abre).
    textures: HashMap<String, Option<TextureHandle>>,
    /// Quem está com foto nas telas.
    shown: HashSet<String>,
}

impl App {
    /// Se alguma foto mudou ou chegou, passa para as telas.
    pub(super) fn sync_photos(&mut self, ctx: &Context) {
        let Some(photos) = self.rooms.take_photos(&self.store.current) else { return };
        let used: HashSet<&str> = photos.iter().map(|(_, file)| file.as_str()).collect();
        self.photos.textures.retain(|file, _| used.contains(file.as_str()));
        let mut gone = std::mem::take(&mut self.photos.shown);
        for (person, file) in &photos {
            if !self.photos.textures.contains_key(file) {
                // Ainda não chegou: fica a inicial, e a foto entra quando chegar.
                let Some(data) = self.rooms.blob(file) else { continue };
                let texture = pictures::decode(&data, pictures::AVATAR_SIDE).map(|image| {
                    let size = [image.width() as usize, image.height() as usize];
                    ctx.load_texture(format!("foto-{file}"), ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR)
                });
                self.photos.textures.insert(file.clone(), texture);
            }
            let Some(Some(texture)) = self.photos.textures.get(file) else { continue };
            let who = person.map_or_else(|| "eu".to_owned(), |id| id.simple().to_string());
            gone.remove(&who);
            self.shell.set_photo(&who, Some(texture.clone()));
            self.calls.gradients.set_photo(&who, Some(texture.clone()));
            self.photos.shown.insert(who);
        }
        for who in gone {
            self.shell.set_photo(&who, None);
            self.calls.gradients.set_photo(&who, None);
        }
        ctx.request_repaint();
    }

    /// O arquivo da foto de alguém (o seu também).
    pub(super) fn photo_file(&self, person: Uuid) -> Option<String> {
        if person == self.rooms.self_id() { self.store.current.avatar_id.clone() } else { self.rooms.photo_of(person) }
    }

    pub(super) fn photo_bytes(&self, file: &str) -> Option<Vec<u8>> {
        self.rooms.blob(file).map(|data| data.to_vec())
    }

    /// A foto de alguém, ampliada.
    pub(super) fn enlarge_photo(&mut self, person: Uuid, name: &str) {
        let Some(file) = self.photo_file(person) else { return };
        let item = super::viewer::Item { id: String::new(), source: super::viewer::Source::Photo(file), gif: None, author: name.to_owned(), caption: String::new() };
        self.open_window(super::viewer::Viewer::new(vec![item], 0));
    }

    pub(super) fn choose_photo(&mut self) {
        let filters = vec![Filter { name: "Imagens".into(), patterns: pictures::PATTERNS.into() }];
        let dialog = FileDialog::Open { title: "Escolha a sua foto".into(), filters, many: false };
        self.pick(dialog, |app, _, paths| {
            let Some(path) = paths.into_iter().next() else { return };
            app.jobs.run(
                "foto do perfil",
                move || pictures::load_file(&path).and_then(|image| pictures::make_avatar(&image)),
                |app, _, photo| match photo.and_then(|data| app.rooms.set_photo(&mut app.store, Some(data))) {
                    Ok(()) => app.toasts.push(ToastKind::Success, "Foto trocada. Quem está na rede vê a nova em alguns segundos."),
                    Err(problem) => app.toasts.push(ToastKind::Warning, problem),
                },
            );
        });
    }

    pub(super) fn remove_photo(&mut self) {
        match self.rooms.set_photo(&mut self.store, None) {
            Ok(()) => self.toasts.push(ToastKind::Success, "Foto tirada. Agora aparece a inicial do seu nome."),
            Err(problem) => self.toasts.push(ToastKind::Warning, problem),
        }
    }
}
