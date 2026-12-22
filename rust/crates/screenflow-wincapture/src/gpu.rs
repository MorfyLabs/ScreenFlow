//! O device D3D11 compartilhado pela captura, pelo conversor de cor e pelo encoder (o `GpuDevice` da 1.8.5). Com a
//! proteção multithread ligada, o mesmo contexto serve à thread da captura (o retorno do WGC) e à do encoder.

use screenflow_media::display::is_all;
use screenflow_room::log;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_CPU_ACCESS_FLAG, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory4};
use windows::core::Interface;

pub(crate) fn text(error: windows::core::Error) -> String {
    let message = error.message();
    if message.trim().is_empty() { format!("{:?}", error.code()) } else { message.trim().to_string() }
}

/// Um texto do Windows de tamanho fixo, até o primeiro zero.
pub(crate) fn wide(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

const FEATURE_LEVELS: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];

/// A placa de vídeo, o device e o contexto imediato.
pub struct GpuDevice {
    pub adapter: IDXGIAdapter1,
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub adapter_name: String,
    pub vendor_id: u32,
}

// SAFETY: o device D3D11 é de threads livres, e o contexto imediato tem a proteção multithread ligada no `new` (o
// mesmo que a versão em C# faz para usar o contexto na thread do WGC e na do encoder).
unsafe impl Send for GpuDevice {}
unsafe impl Sync for GpuDevice {}

impl GpuDevice {
    fn new(adapter: IDXGIAdapter1, device: ID3D11Device, context: ID3D11DeviceContext) -> Self {
        // SAFETY: objetos válidos.
        unsafe {
            if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
                let _ = multithread.SetMultithreadProtected(true);
            }
            let description = adapter.GetDesc1().unwrap_or_default();
            Self { adapter_name: wide(&description.Description).trim_end().to_string(), vendor_id: description.VendorId, adapter, device, context }
        }
    }

    /// Cria o device na placa que controla o monitor (evita cópia entre placas em notebooks híbridos); sem monitor (ou
    /// com "Todos os monitores"), na primeira placa que não é de software.
    pub fn create(monitor_device_name: Option<&str>) -> Result<Self, String> {
        let monitor = monitor_device_name.filter(|name| !is_all(Some(name)));
        // SAFETY: chamadas COM/DXGI com objetos válidos.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(text)?;
            let mut chosen: Option<IDXGIAdapter1> = None;
            let mut index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(index) {
                index += 1;
                let owns = monitor.is_some_and(|monitor| {
                    let mut output = 0;
                    let mut found = false;
                    while let Ok(candidate) = adapter.EnumOutputs(output) {
                        output += 1;
                        if candidate.GetDesc().is_ok_and(|d| wide(&d.DeviceName).eq_ignore_ascii_case(monitor)) {
                            found = true;
                        }
                    }
                    found
                });
                let software = adapter.GetDesc1().is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0);
                if (chosen.is_none() && !software) || owns {
                    chosen = Some(adapter);
                    if owns {
                        break;
                    }
                }
            }
            let adapter = chosen.ok_or("Nenhuma GPU com suporte a Direct3D 11 foi encontrada.")?;
            let (device, context) = create_device(&adapter, D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)?;
            let gpu = Self::new(adapter, device, context);
            log::info(&format!("GPU de captura: {}", gpu.adapter_name));
            Ok(gpu)
        }
    }

    /// O device de software do Windows (WARP), para o autoteste em PCs sem placa de vídeo, como o CI. Sem o suporte a
    /// vídeo, como na versão em C#.
    pub fn create_software() -> Result<Self, String> {
        Self::software(D3D11_CREATE_DEVICE_BGRA_SUPPORT)
    }

    /// O WARP com o suporte a vídeo pedido (para conferir o conversor de cor sem placa de vídeo).
    pub fn create_software_with_video() -> Result<Self, String> {
        Self::software(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
    }

    fn software(flags: D3D11_CREATE_DEVICE_FLAG) -> Result<Self, String> {
        // SAFETY: chamadas DXGI com objetos válidos.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().map_err(text)?;
            let adapter: IDXGIAdapter1 = factory.EnumWarpAdapter().map_err(text)?;
            let (device, context) = create_device(&adapter, flags).map_err(|e| format!("Falha ao criar o device WARP ({e})."))?;
            Ok(Self::new(adapter, device, context))
        }
    }

    pub fn create_texture(
        &self,
        width: i32,
        height: i32,
        format: DXGI_FORMAT,
        bind: D3D11_BIND_FLAG,
        usage: D3D11_USAGE,
        cpu: D3D11_CPU_ACCESS_FLAG,
    ) -> Result<ID3D11Texture2D, String> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width.max(1) as u32,
            Height: height.max(1) as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind.0 as u32,
            CPUAccessFlags: cpu.0 as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: a descrição vive durante a chamada.
        unsafe { self.device.CreateTexture2D(&description, None, Some(&mut texture)) }.map_err(text)?;
        texture.ok_or_else(|| "O Direct3D não devolveu a textura.".into())
    }

    /// O `ID3D11Device*` (para o encoder receber a textura direto).
    pub fn device_pointer(&self) -> usize {
        self.device.as_raw() as usize
    }
}

fn create_device(adapter: &IDXGIAdapter1, flags: D3D11_CREATE_DEVICE_FLAG) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let (mut device, mut context) = (None, None);
    // SAFETY: os ponteiros de saída são locais.
    unsafe {
        D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), flags, Some(&FEATURE_LEVELS), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))
    }
    .map_err(|e| format!("Falha ao criar o device D3D11 ({:08X}).", e.code().0 as u32))?;
    match (device, context) {
        (Some(device), Some(context)) => Ok((device, context)),
        _ => Err("Falha ao criar o device D3D11.".into()),
    }
}

impl Drop for GpuDevice {
    fn drop(&mut self) {
        // SAFETY: contexto válido.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}
