//! "Todos os monitores" numa transmissão só (o `MultiMonitorCapture` da 1.8.5): uma captura por monitor, cada uma
//! copiada na posição que o monitor tem no Windows para uma textura que cobre a área de trabalho inteira. Tudo na GPU;
//! o que não é tela fica preto, e o recorte e as áreas tapadas valem para a imagem junta.

use crate::crop::CaptureCrop;
use crate::gpu::{GpuDevice, text};
use crate::source::GpuCapture;
use screenflow_media::display::{DisplayMonitor, bounding_box, offset_of};
use screenflow_media::layout::CaptureArea;
use screenflow_room::log;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_FLAG, D3D11_USAGE_DEFAULT, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

pub struct MultiMonitorCapture {
    gpu: Arc<GpuDevice>,
    parts: Vec<(Box<dyn GpuCapture>, i32, i32)>,
    /// A imagem de todos os monitores antes do recorte (nada quando não há recorte: a saída é ela mesma).
    whole: Option<ID3D11Texture2D>,
    texture: ID3D11Texture2D,
    crop: CaptureCrop,
    full_width: i32,
    full_height: i32,
    width: i32,
    height: i32,
    backend: String,
}

// SAFETY: objetos do device com a proteção multithread ligada; a captura é usada por uma thread de cada vez.
unsafe impl Send for MultiMonitorCapture {}

impl MultiMonitorCapture {
    /// `open_part` abre a captura de uma tela (inteira, com o cursor conforme a escolha).
    pub fn new(
        gpu: Arc<GpuDevice>,
        monitors: &[DisplayMonitor],
        area: &CaptureArea,
        mut open_part: impl FnMut(&DisplayMonitor, &CaptureArea) -> Result<Box<dyn GpuCapture>, String>,
    ) -> Result<Self, String> {
        let (_, _, full_width, full_height) = bounding_box(monitors);
        let part_area = CaptureArea { show_cursor: area.show_cursor, ..Default::default() };
        // Uma tela que falha solta as que já abriram (ao sair daqui).
        let mut parts = Vec::new();
        for monitor in monitors.iter().filter(|m| m.width > 0 && m.height > 0) {
            let (x, y) = offset_of(monitor, monitors);
            parts.push((open_part(monitor, &part_area)?, x, y));
        }
        let Some((first, _, _)) = parts.first() else { return Err("Nenhum monitor para juntar.".into()) };
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        let whole = gpu.create_texture(full_width, full_height, DXGI_FORMAT_B8G8R8A8_UNORM, bind, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
        let mut view = None;
        // SAFETY: textura válida, criada como destino de desenho.
        unsafe {
            gpu.device.CreateRenderTargetView(&whole, None, Some(&mut view)).map_err(text)?;
            if let Some(view) = &view {
                gpu.context.ClearRenderTargetView(view, &[0.0, 0.0, 0.0, 1.0]);
            }
        }
        let crop = CaptureCrop::new(gpu.clone(), area, full_width, full_height)?;
        let backend = format!("{} × {} monitores", first.backend(), parts.len());
        let (whole, texture, width, height) = if crop.is_whole() && crop.width() == full_width && crop.height() == full_height {
            (None, whole, full_width, full_height)
        } else {
            let texture = gpu.create_texture(crop.width(), crop.height(), DXGI_FORMAT_B8G8R8A8_UNORM, bind, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
            crop.copy(&whole, &texture);
            (Some(whole), texture, crop.width(), crop.height())
        };
        log::info(&format!("Todos os monitores: {} telas numa imagem de {width}x{height}.", parts.len()));
        Ok(Self { gpu, parts, whole, texture, crop, full_width, full_height, width, height, backend })
    }
}

impl GpuCapture for MultiMonitorCapture {
    fn backend(&self) -> String {
        self.backend.clone()
    }

    fn width(&self) -> i32 {
        self.width
    }

    fn height(&self) -> i32 {
        self.height
    }

    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    fn size_changed(&self) -> bool {
        self.parts.iter().any(|(part, _, _)| part.size_changed())
    }

    /// Uma das telas sumiu: a imagem junta tudo, então a transmissão pede uma captura nova (ou desiste).
    fn lost(&self) -> bool {
        self.parts.iter().any(|(part, _, _)| part.lost())
    }

    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut stamp = None;
            let target = self.whole.as_ref().unwrap_or(&self.texture);
            for (part, x, y) in &mut self.parts {
                let Some(timestamp) = part.wait_for_frame(Duration::ZERO) else { continue };
                stamp = Some(timestamp);
                let width = part.width().min(self.full_width - *x);
                let height = part.height().min(self.full_height - *y);
                if width <= 0 || height <= 0 {
                    continue;
                }
                let piece = D3D11_BOX { left: 0, top: 0, front: 0, right: width as u32, bottom: height as u32, back: 1 };
                // SAFETY: as texturas são do mesmo device e a caixa cabe nas duas.
                unsafe { self.gpu.context.CopySubresourceRegion(target, 0, *x as u32, *y as u32, 0, part.texture(), 0, Some(&piece)) };
            }
            if let Some(stamp) = stamp {
                if let Some(whole) = &self.whole {
                    self.crop.copy(whole, &self.texture);
                }
                return Some(stamp);
            }
            if self.size_changed() || self.lost() || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
