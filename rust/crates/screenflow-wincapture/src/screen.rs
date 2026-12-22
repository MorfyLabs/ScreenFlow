//! A captura da tela para a sessão de quem transmite: abre a captura certa (o [`crate::plan`]) na placa do monitor,
//! converte para NV12 no tamanho do vídeo e entrega ao encoder (o pedaço do `PipelineLoop` da 1.8.5 que fala com a GPU).

use crate::camera::CameraCapture;
use crate::convert::{self, GpuColorConverter, Nv12Staging};
use crate::dxgi::DxgiDuplicationCapture;
use crate::gpu::GpuDevice;
use crate::multi::MultiMonitorCapture;
use crate::plan::{self, CaptureOpener};
use crate::source::GpuCapture;
use crate::wgc::{self, WgcCapture};
use crate::discovery;
use screenflow_ffmpeg::video::{EncodedPacket, VideoEncoder};
use screenflow_media::display::{CaptureTarget, DisplayMonitor};
use screenflow_media::layout::CaptureArea;
use screenflow_session::media::{CameraOverlay, CaptureSource};
use std::sync::Arc;
use std::time::Duration;

/// Abre cada tipo de captura no device da GPU.
struct Opener<'a> {
    gpu: &'a Arc<GpuDevice>,
    fps: i32,
    area: &'a CaptureArea,
}

impl CaptureOpener for Opener<'_> {
    type Capture = Box<dyn GpuCapture>;

    fn open_camera(&self, target: &CaptureTarget) -> Result<Self::Capture, String> {
        let fps = if target.refresh_rate_hz > 0 { target.refresh_rate_hz } else { self.fps };
        Ok(Box::new(CameraCapture::new(self.gpu.clone(), &target.id, target.width, target.height, fps)?))
    }

    fn open_all_monitors(&self) -> Result<Self::Capture, String> {
        let monitors = discovery::monitors();
        let capture = MultiMonitorCapture::new(self.gpu.clone(), &monitors, self.area, |monitor, area| {
            let part = Opener { gpu: self.gpu, fps: self.fps, area };
            plan::open(&part, &CaptureTarget::from_monitor(monitor), Some(monitor))
        })?;
        Ok(Box::new(capture))
    }

    fn wgc_supported(&self) -> bool {
        wgc::is_supported()
    }

    fn open_wgc(&self, monitor: isize, window: isize) -> Result<Self::Capture, String> {
        Ok(Box::new(WgcCapture::new(self.gpu.clone(), monitor, window, self.fps, self.area)?))
    }

    fn open_dxgi(&self, monitor: &DisplayMonitor) -> Result<Self::Capture, String> {
        Ok(Box::new(DxgiDuplicationCapture::new(self.gpu.clone(), &monitor.device_name, self.area)?))
    }
}

/// A tela (ou janela) aberta, pronta para o pipeline.
pub struct ScreenCapture {
    gpu: Arc<GpuDevice>,
    capture: Box<dyn GpuCapture>,
    converter: Option<GpuColorConverter>,
    staging: Option<Nv12Staging>,
}

impl ScreenCapture {
    /// Abre a captura de `target` na placa que controla o monitor.
    pub fn open(target: &CaptureTarget, monitor: Option<&DisplayMonitor>, fps: i32, area: &CaptureArea) -> Result<Self, String> {
        let gpu = Arc::new(GpuDevice::create(monitor.map(|m| m.device_name.as_str()))?);
        Self::open_on(gpu, target, monitor, fps, area)
    }

    /// A câmera junto com a tela (a segunda faixa de vídeo), na placa do monitor da transmissão.
    pub fn open_camera(camera: &CameraOverlay, monitor: Option<&DisplayMonitor>, fps: i32) -> Result<Self, String> {
        let gpu = Arc::new(GpuDevice::create(monitor.map(|m| m.device_name.as_str()))?);
        let capture = CameraCapture::new(gpu.clone(), &camera.device_id, camera.width, camera.height, fps)?;
        Ok(Self { gpu, capture: Box::new(capture), converter: None, staging: None })
    }

    /// Abre a captura num device já criado.
    pub fn open_on(gpu: Arc<GpuDevice>, target: &CaptureTarget, monitor: Option<&DisplayMonitor>, fps: i32, area: &CaptureArea) -> Result<Self, String> {
        let capture = plan::open(&Opener { gpu: &gpu, fps, area }, target, monitor)?;
        Ok(Self { gpu, capture, converter: None, staging: None })
    }
}

impl CaptureSource for ScreenCapture {
    fn backend(&self) -> String {
        self.capture.backend()
    }

    fn width(&self) -> i32 {
        self.capture.width()
    }

    fn height(&self) -> i32 {
        self.capture.height()
    }

    fn lost(&self) -> bool {
        self.capture.lost()
    }

    fn size_changed(&self) -> bool {
        self.capture.size_changed()
    }

    fn d3d11_device(&self) -> Option<usize> {
        Some(self.gpu.device_pointer())
    }

    fn wait_for_frame(&mut self, timeout: Duration) -> Option<i64> {
        self.capture.wait_for_frame(timeout)
    }

    fn configure_output(&mut self, width: i32, height: i32, fps: i32) -> Result<(), String> {
        self.converter = None;
        self.staging = None;
        let (source_width, source_height) = (self.capture.width(), self.capture.height());
        self.converter = Some(GpuColorConverter::new(self.gpu.clone(), self.capture.texture(), source_width, source_height, width, height, fps)?);
        Ok(())
    }

    fn encode(&mut self, encoder: &mut VideoEncoder, timestamp_us: i64) -> Result<Vec<EncodedPacket>, String> {
        let converter = self.converter.as_ref().ok_or("A saída da captura não foi preparada.")?;
        converter.convert()?;
        if !encoder.zero_copy() && self.staging.is_none() {
            self.staging = Some(Nv12Staging::new(self.gpu.clone(), converter.output_width, converter.output_height)?);
        }
        convert::encode(encoder, &self.gpu, &converter.output, self.staging.as_ref(), timestamp_us)
    }
}
