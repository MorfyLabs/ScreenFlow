//! A prévia da transmissão: de tempos em tempos, uma imagem pequena do que está indo vai junto com a presença, e quem está
//! na mesma chamada vê ela no quadro da pessoa antes de assistir. As áreas tapadas e a região escolhida valem aqui também.

use super::App;
use image::{Rgba, RgbaImage, imageops};
use screenflow_media::layout::CaptureArea;
use screenflow_room::blob::{MAX_AVATAR_BYTES, RoomBlobRef};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(8);
/// A captura é um pouco maior que a prévia, para sobrar imagem depois de cortar a região.
const CAPTURE: (i32, i32) = (1280, 720);
const SIDE: u32 = 640;

#[derive(Default)]
pub(super) struct Preview {
    blob: Option<RoomBlobRef>,
    at: Option<Instant>,
    busy: bool,
}

impl Preview {
    pub fn shown(&self) -> Option<RoomBlobRef> {
        self.blob.clone()
    }
}

/// A imagem que vai: cortada na região escolhida, com as áreas tapadas de preto, em JPEG pequeno.
fn prepare(mut picture: RgbaImage, area: &CaptureArea) -> Option<Vec<u8>> {
    let (w, h) = (picture.width() as i32, picture.height() as i32);
    let region = area.region_in(w, h);
    let mut cut = imageops::crop(&mut picture, region.x as u32, region.y as u32, region.width as u32, region.height as u32).to_image();
    for mask in area.masks_in(w, h) {
        // Um pixel a mais de cada lado: a imagem foi reduzida, e a borda do que está tapado não pode vazar.
        let (left, top) = ((mask.x - 2).max(0) as u32, (mask.y - 2).max(0) as u32);
        let (right, bottom) = (((mask.right() + 2) as u32).min(cut.width()), ((mask.bottom() + 2) as u32).min(cut.height()));
        for y in top..bottom {
            for x in left..right {
                cut.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
    }
    // Algumas janelas não deixam ser copiadas e voltam todas pretas: melhor a foto da pessoa.
    if cut.pixels().all(|p| p.0[..3].iter().all(|c| *c < 4)) {
        return None;
    }
    let small = image::DynamicImage::ImageRgba8(cut).thumbnail(SIDE, SIDE).to_rgb8();
    [72, 55, 40].into_iter().find_map(|quality| {
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality).encode_image(&small).ok()?;
        (data.len() <= MAX_AVATAR_BYTES as usize).then_some(data)
    })
}

impl App {
    pub(super) fn sync_live_preview(&mut self) {
        let source = self.transmit.preview_source().filter(|_| self.rooms.in_voice());
        let studio = self.transmit.studio();
        let Some(preview) = self.transmit.preview() else { return };
        let Some(((serial, target, monitor), studio)) = source.zip(studio) else {
            if let Some(old) = preview.blob.take() {
                self.forget_preview(&old);
                self.push_on_air();
            }
            return;
        };
        if preview.busy || preview.at.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        (preview.busy, preview.at) = (true, Some(Instant::now()));
        let area = self.store.current.capture_area_now();
        let work = {
            let area = area.clone();
            move || {
                let shot = studio.thumbnail(&target, monitor.as_ref(), CAPTURE)?;
                prepare(RgbaImage::from_raw(shot.width, shot.height, shot.rgba)?, &area)
            }
        };
        self.jobs.run("prévia da transmissão", work, move |app, _, data| {
            if !app.transmit.is_serial(serial) {
                return;
            }
            // A pessoa tapou uma área enquanto a imagem era feita: esta não vai.
            let data = data.filter(|_| app.store.current.capture_area_now() == area);
            let blob = data.and_then(|data| {
                let size = data.len() as i32;
                Some(RoomBlobRef { id: app.rooms.blobs()?.put(data)?, size })
            });
            let Some(preview) = app.transmit.preview() else { return };
            preview.busy = false;
            if preview.blob == blob {
                return;
            }
            if let Some(old) = std::mem::replace(&mut preview.blob, blob) {
                app.forget_preview(&old);
            }
            app.push_on_air();
        });
    }

    pub(super) fn forget_preview(&mut self, blob: &RoomBlobRef) {
        if let Some(blobs) = self.rooms.blobs() {
            blobs.delete(&blob.id);
        }
    }
}
