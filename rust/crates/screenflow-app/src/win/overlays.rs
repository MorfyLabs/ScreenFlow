//! O que aparece por cima da tela de quem transmite: o aviso "AO VIVO" com quem assiste (`LiveOverlayWindow.cs`), as setas de
//! quem controla o mouse (`RemotePointerOverlay.cs`) e a escolha de uma parte da tela (`AreaPickerWindow.cs`).

use super::layered::{self, Font, Input, Layer, Picture, rounded};
use crate::studio::{AreaPicked, AreaRequest, BadgeWindow, LiveBadge, Trouble};
use screenflow_control::area::ScreenRect;
use screenflow_control::host::{RemoteControlHost, RemotePointer};
use screenflow_media::layout::RelativeRect;
use screenflow_room::log;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use tiny_skia::PathBuilder;
use uuid::Uuid;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};

const WHITE: [u8; 4] = [255, 255, 255, 255];
const NIGHT: [u8; 3] = [0x0B, 0x10, 0x22];
const RED: [u8; 3] = [0xFF, 0x4D, 0x6D];
const YELLOW: [u8; 3] = [0xFF, 0xC8, 0x4A];
const PILL: f32 = 0.62;
const FACE: f32 = 0.42;

fn faded(color: [u8; 3], opacity: f32) -> [u8; 4] {
    [color[0], color[1], color[2], (opacity * 255.0).round() as u8]
}

// ───────────────────────── O aviso "AO VIVO" ─────────────────────────

pub struct Badge(Sender<LiveBadge>);

impl BadgeWindow for Badge {
    fn update(&self, badge: LiveBadge) {
        let _ = self.0.send(badge);
    }
}

/// Abre o aviso no canto de cima, à direita, da área. A thread termina quando o valor é solto.
pub fn live_badge(area: ScreenRect) -> Option<Badge> {
    let (sender, receiver) = channel();
    std::thread::Builder::new().name("ScreenFlow aviso ao vivo".into()).spawn(move || run_badge(area, &receiver)).ok()?;
    Some(Badge(sender))
}

fn run_badge(area: ScreenRect, orders: &Receiver<LiveBadge>) {
    let Some(layer) = Layer::new("ScreenFlow ao vivo", true) else { return };
    // O aviso nunca pode entrar na transmissão: sem como excluir da captura (Windows 10 antes da versão 2004), não aparece.
    if unsafe { SetWindowDisplayAffinity(layer.window(), WDA_EXCLUDEFROMCAPTURE) }.is_err() {
        return log::warn("O Windows não deixou excluir o aviso AO VIVO da captura; ele não será mostrado.");
    }
    let scale = layered::scale_at(area.x + area.width / 2, area.y + area.height / 2);
    let mut turns = 0u32;
    loop {
        match orders.recv_timeout(Duration::from_millis(100)) {
            Ok(mut badge) => {
                while let Ok(newer) = orders.try_recv() {
                    badge = newer;
                }
                if let Some(picture) = draw_badge(&badge, scale) {
                    layer.paint(&picture, area.x + area.width - picture.width() - 24, area.y + 24);
                    layer.show();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        layered::pump();
        turns += 1;
        if turns.is_multiple_of(20) {
            layer.raise();
        }
    }
}

fn draw_badge(badge: &LiveBadge, scale: f32) -> Option<Picture> {
    let s = |v: f32| v * scale;
    let bold = |size: f32| Font { size: s(size), bold: true };
    let live = layered::text("AO VIVO", bold(12.5), 600, false);
    let count = layered::text(&badge.text, bold(12.5), 600, false);
    let pill_w = s(13.0 + 9.0 + 8.0) + live.width as f32 + s(10.0) + count.width as f32 + s(13.0);
    let pill_h = live.height.max(count.height) as f32 + s(12.0);
    let links: Vec<Option<layered::Text>> =
        badge.faces.iter().map(|f| (f.trouble != Trouble::None).then(|| layered::text(&f.link, bold(11.0), 400, false))).collect();
    let column = |link: &Option<layered::Text>| link.as_ref().map_or(s(40.0), |t| (t.width as f32 + s(14.0)).max(s(40.0)));
    let mut faces_w: f32 = links.iter().map(|l| column(l) + s(6.0)).sum();
    if badge.more > 0 {
        faces_w += s(46.0);
    }
    let link_h = links.iter().flatten().map(|t| t.height as f32 + s(9.0)).fold(0.0, f32::max);
    let faces_h = if faces_w > 0.0 { s(48.0) + link_h } else { 0.0 };
    let margin = s(6.0);
    let width = pill_w.max(faces_w) + margin * 2.0;
    let mut picture = Picture::new(width.ceil() as i32, (pill_h + faces_h + margin * 2.0).ceil() as i32)?;
    let right = picture.width() as f32 - margin;

    let left = right - pill_w;
    picture.fill(rounded(left, margin, pill_w, pill_h, s(15.0)), faded(NIGHT, 0.8 * PILL));
    let middle = margin + pill_h / 2.0;
    picture.circle(left + s(17.5), middle, s(4.5), faded(RED, PILL));
    let ink = faded([255; 3], PILL);
    picture.text(&live, left + s(30.0), middle - live.height as f32 / 2.0, ink);
    picture.text(&count, left + s(40.0) + live.width as f32, middle - count.height as f32 / 2.0, ink);

    let top = margin + pill_h + s(8.0);
    let mut x = right - faces_w;
    for (face, link) in badge.faces.iter().zip(&links) {
        x += s(6.0);
        let w = column(link);
        let (cx, cy) = (x + w / 2.0, top + s(20.0));
        match &face.photo {
            Some(photo) => picture.photo(cx, cy, s(20.0), photo, FACE),
            None => {
                picture.circle(cx, cy, s(20.0), faded(face.color, FACE));
                let initial = layered::text(&face.initial, bold(17.0), 200, false);
                picture.text(&initial, cx - initial.width as f32 / 2.0, cy - initial.height as f32 / 2.0, faded([255; 3], FACE));
            }
        }
        if let Some(text) = link {
            let color = if face.trouble == Trouble::Bad { RED } else { YELLOW };
            let (lw, lh) = (text.width as f32 + s(14.0), text.height as f32 + s(5.0));
            let path = rounded(cx - lw / 2.0, top + s(44.0), lw, lh, s(8.0));
            picture.fill(path.clone(), faded(NIGHT, 0.88 * (PILL + 0.2)));
            picture.stroke(path, faded(color, PILL + 0.2), scale, None);
            picture.text(text, cx - text.width as f32 / 2.0, top + s(46.0), faded(color, PILL + 0.2));
        }
        x += w;
    }
    if badge.more > 0 {
        let (cx, cy) = (x + s(26.0), top + s(20.0));
        picture.circle(cx, cy, s(20.0), faded(NIGHT, 0.8));
        let more = layered::text(&format!("+{}", badge.more), bold(14.0), 200, false);
        picture.text(&more, cx - more.width as f32 / 2.0, cy - more.height as f32 / 2.0, WHITE);
    }
    Some(picture)
}

// ───────────────────────── As setas de quem controla ─────────────────────────

/// Enquanto existir, desenha a seta de cada pessoa que mexe no mouse. Aparecem também na transmissão.
pub struct Pointers {
    stop: Arc<AtomicBool>,
}

impl Pointers {
    pub fn start(control: Arc<RemoteControlHost>) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new().name("ScreenFlow setas".into()).spawn(move || run_pointers(&control, &stopped)).ok()?;
        Some(Pointers { stop })
    }
}

impl Drop for Pointers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

struct Arrow {
    layer: Layer,
    look: Option<(String, u32, bool, u32)>,
    at: (i32, i32),
}

fn run_pointers(control: &RemoteControlHost, stop: &AtomicBool) {
    let mut seen = -1;
    let mut arrows: HashMap<Uuid, Arrow> = HashMap::new();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(if arrows.is_empty() { 50 } else { 16 }));
        layered::pump();
        let version = control.pointer_version();
        if version == seen {
            continue;
        }
        seen = version;
        let pointers = control.pointers();
        arrows.retain(|id, _| pointers.iter().any(|p| p.viewer_id == *id));
        let screen = screenflow_wincontrol::areas::virtual_screen();
        for pointer in &pointers {
            // O mesmo cálculo do Windows para o pixel de uma posição de 0 a 65535.
            let x = screen.x + (pointer.x as i64 * screen.width as i64 / 65536) as i32;
            let y = screen.y + (pointer.y as i64 * screen.height as i64 / 65536) as i32;
            match arrows.entry(pointer.viewer_id) {
                Entry::Occupied(arrow) => place(arrow.into_mut(), pointer, x, y),
                Entry::Vacant(slot) => {
                    if let Some(layer) = Layer::new("ScreenFlow seta", true) {
                        place(slot.insert(Arrow { layer, look: None, at: (i32::MIN, i32::MIN) }), pointer, x, y);
                    }
                }
            }
        }
    }
}

fn place(arrow: &mut Arrow, pointer: &RemotePointer, x: i32, y: i32) {
    let dpi = layered::scale_at(x, y);
    let look = (pointer.name.clone(), pointer.color, pointer.holding, (dpi * 96.0) as u32);
    let margin = (4.0 * dpi).round() as i32;
    let corner = (x - margin, y - margin);
    if arrow.look.as_ref() != Some(&look) {
        // Segurando um botão (clicando ou arrastando): a seta fica um pouco maior.
        if let Some(picture) = draw_arrow(&pointer.name, pointer.color, dpi, if pointer.holding { 1.18 } else { 1.0 }) {
            arrow.layer.paint(&picture, corner.0, corner.1);
            if arrow.look.is_none() {
                arrow.layer.show();
            }
        }
        arrow.look = Some(look);
    } else if arrow.at != corner {
        arrow.layer.move_to(corner.0, corner.1);
    }
    arrow.at = corner;
}

fn draw_arrow(name: &str, argb: u32, dpi: f32, grow: f32) -> Option<Picture> {
    let s = |v: f32| v * dpi * grow;
    let margin = 4.0 * dpi;
    let [_, r, g, b] = argb.to_be_bytes();
    let light = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000 > 150;
    let text = layered::text(name, Font { size: s(12.0), bold: true }, s(180.0) as i32, false);
    let (lw, lh) = (text.width as f32 + s(16.0), text.height as f32 + s(6.0));
    let mut picture = Picture::new((margin * 2.0 + s(13.0) + lw).ceil() as i32, (margin * 2.0 + s(15.0) + lh).ceil() as i32)?;
    let fill = [r, g, b, 255];
    let label = rounded(margin + s(13.0), margin + s(15.0), lw, lh, s(7.0));
    picture.fill(label.clone(), fill);
    picture.stroke(label, WHITE, s(1.0), None);
    picture.text(&text, margin + s(21.0), margin + s(17.5), if light { [0x10, 0x14, 0x20, 255] } else { WHITE });
    let mut path = PathBuilder::new();
    for (i, (px, py)) in [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.2, 20.0), (10.0, 18.8), (7.1, 12.2), (12.4, 12.2)].into_iter().enumerate() {
        let (px, py) = (margin + s(px), margin + s(py));
        if i == 0 { path.move_to(px, py) } else { path.line_to(px, py) }
    }
    path.close();
    let path = path.finish();
    picture.stroke(path.clone(), [0, 0, 0, 70], s(3.4), None);
    picture.fill(path.clone(), fill);
    picture.stroke(path, WHITE, s(1.4), None);
    Some(picture)
}

// ───────────────────────── A escolha de uma área ─────────────────────────

/// Mostra a escolha por cima da fonte, numa thread própria; `picked` recebe a área (nada: cancelou).
pub fn pick_area(request: AreaRequest, picked: AreaPicked) {
    let spawned = std::thread::Builder::new().name("ScreenFlow escolher área".into()).spawn(move || picked(choose(&request)));
    if let Err(error) = spawned {
        log::warn(&format!("A escolha da área não abriu: {error}"));
    }
}

fn choose(request: &AreaRequest) -> Option<RelativeRect> {
    let bounds = request.bounds;
    let layer = Layer::new(if request.mask { "Tapar uma área" } else { "Escolher uma parte" }, false)?;
    let base = draw_base(request)?;
    layer.paint(&base, bounds.x, bounds.y);
    layer.show();
    unsafe {
        let _ = SetForegroundWindow(layer.window());
        let _ = SetFocus(Some(layer.window()));
    }
    layered::pump();
    let mut start: Option<(i32, i32)> = None;
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let mut pointer = None;
        for input in layered::pump() {
            match input {
                Input::Key(key) if key == VK_ESCAPE.0 => return None,
                Input::Down(x, y) => {
                    unsafe { SetCapture(layer.window()) };
                    start = Some((x, y));
                    pointer = Some((x, y));
                }
                Input::Move(x, y) if start.is_some() => pointer = Some((x, y)),
                Input::Up(x, y) => {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let Some(from) = start.take() else { continue };
                    let (w, h) = (bounds.width.max(1) as f64, bounds.height.max(1) as f64);
                    let rect = RelativeRect {
                        x: from.0.min(x) as f64 / w,
                        y: from.1.min(y) as f64 / h,
                        width: (from.0 - x).abs() as f64 / w,
                        height: (from.1 - y).abs() as f64 / h,
                    };
                    // Um clique sem arrastar não escolhe nada: continua esperando.
                    match rect.clean().filter(|r| r.width >= 0.03 && r.height >= 0.03) {
                        Some(rect) => return Some(rect),
                        None => layer.paint(&base, bounds.x, bounds.y),
                    }
                    pointer = None;
                }
                // Outra janela pegou a frente: sem o teclado, o Esc não chegaria.
                Input::LostFocus if start.is_none() => return None,
                _ => {}
            }
        }
        if let (Some(from), Some(to)) = (start, pointer) {
            let mut picture = draw_base(request)?;
            let (x, y) = (from.0.min(to.0) as f32, from.1.min(to.1) as f32);
            let (w, h) = ((from.0 - to.0).abs().max(1) as f32, (from.1 - to.1).abs().max(1) as f32);
            let (fill, stroke) = if request.mask { ([0, 0, 0, 0xE0], [0xFF, 0x5C, 0x8A, 255]) } else { ([0x7C, 0x6C, 0xFF, 0x30], [0x7C, 0x6C, 0xFF, 255]) };
            let path = rounded(x, y, w, h, 0.0);
            picture.fill(path.clone(), fill);
            picture.stroke(path, stroke, 2.0 * layered::scale_at(bounds.x, bounds.y), None);
            layer.paint(&picture, bounds.x, bounds.y);
        }
    }
}

fn draw_base(request: &AreaRequest) -> Option<Picture> {
    let (width, height) = (request.bounds.width, request.bounds.height);
    let mut picture = Picture::new(width, height)?;
    picture.clear([0, 0, 0, 0x70]);
    for area in &request.existing {
        let path = rounded(area.x as f32 * width as f32, area.y as f32 * height as f32, area.width as f32 * width as f32, area.height as f32 * height as f32, 0.0);
        picture.fill(path.clone(), [0, 0, 0, 0x90]);
        picture.stroke(path, WHITE, 1.0, Some((4.0, 3.0)));
    }
    let hint = if request.mask {
        "Arraste por cima do que ninguém deve ver. A área fica preta para quem assiste."
    } else {
        "Arraste para escolher a parte da tela que vai para quem assiste."
    };
    let scale = layered::scale_at(request.bounds.x + width / 2, request.bounds.y + height / 2);
    let s = |v: f32| v * scale;
    let text = layered::text(&format!("{hint}  ·  Esc cancela"), Font { size: s(15.0), bold: false }, (s(640.0) as i32).min(width - 40).max(40), true);
    let (w, h) = (text.width as f32 + s(32.0), text.height as f32 + s(20.0));
    let left = (width as f32 - w) / 2.0;
    picture.fill(rounded(left, s(24.0), w, h, s(10.0)), [0x17, 0x17, 0x1F, 0xE6]);
    picture.text(&text, left + s(16.0), s(34.0), WHITE);
    Some(picture)
}
