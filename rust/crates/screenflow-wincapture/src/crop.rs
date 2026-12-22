//! A região escolhida e as áreas tapadas (o `CaptureCrop` da 1.8.5): o corte é a cópia de um pedaço do quadro, e cada
//! área tapada é a cópia de um pedaço de uma textura preta. Tudo na GPU; o que fica embaixo de uma área tapada nunca
//! chega ao encoder.

use crate::gpu::{GpuDevice, text};
use screenflow_media::layout::{CaptureArea, PixelRect};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_FLAG, D3D11_USAGE_DEFAULT, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

pub struct CaptureCrop {
    gpu: Arc<GpuDevice>,
    region: PixelRect,
    masks: Vec<PixelRect>,
    black: Option<ID3D11Texture2D>,
    pub source_width: i32,
    pub source_height: i32,
}

// SAFETY: as texturas são do device com a proteção multithread ligada.
unsafe impl Send for CaptureCrop {}
unsafe impl Sync for CaptureCrop {}

impl CaptureCrop {
    pub fn new(gpu: Arc<GpuDevice>, area: &CaptureArea, source_width: i32, source_height: i32) -> Result<Self, String> {
        let region = area.region_in(source_width, source_height);
        let masks = area.masks_in(source_width, source_height);
        let black = if masks.is_empty() {
            None
        } else {
            let width = masks.iter().map(|m| m.width).max().unwrap_or(1);
            let height = masks.iter().map(|m| m.height).max().unwrap_or(1);
            let texture = gpu.create_texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT, D3D11_CPU_ACCESS_FLAG(0))?;
            let mut view = None;
            // SAFETY: textura válida, criada como destino de desenho.
            unsafe {
                gpu.device.CreateRenderTargetView(&texture, None, Some(&mut view)).map_err(text)?;
                if let Some(view) = &view {
                    gpu.context.ClearRenderTargetView(view, &[0.0, 0.0, 0.0, 1.0]);
                }
            }
            Some(texture)
        };
        Ok(Self { gpu, region, masks, black, source_width, source_height })
    }

    pub fn width(&self) -> i32 {
        self.region.width
    }

    pub fn height(&self) -> i32 {
        self.region.height
    }

    pub fn is_whole(&self) -> bool {
        self.region.x == 0 && self.region.y == 0 && self.masks.is_empty()
    }

    pub fn mask_count(&self) -> usize {
        self.masks.len()
    }

    /// Copia a região de `source` para `target` e tapa as áreas.
    pub fn copy(&self, source: &ID3D11Texture2D, target: &ID3D11Texture2D) {
        let r = self.region;
        let region = D3D11_BOX { left: r.x as u32, top: r.y as u32, front: 0, right: (r.x + r.width) as u32, bottom: (r.y + r.height) as u32, back: 1 };
        // SAFETY: as duas texturas são do mesmo device e as caixas estão dentro delas (a região vem do tamanho da origem).
        unsafe {
            self.gpu.context.CopySubresourceRegion(target, 0, 0, 0, 0, source, 0, Some(&region));
            let Some(black) = &self.black else { return };
            for mask in &self.masks {
                let piece = D3D11_BOX { left: 0, top: 0, front: 0, right: mask.width as u32, bottom: mask.height as u32, back: 1 };
                self.gpu.context.CopySubresourceRegion(target, 0, mask.x as u32, mask.y as u32, 0, black, 0, Some(&piece));
            }
        }
    }
}
