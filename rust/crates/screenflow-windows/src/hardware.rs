//! As placas de vídeo, os encoders e decoders por hardware, a CPU, a memória e os monitores para a configuração automática
//! (o `HardwareDetector` da 1.8.5).

use screenflow_ffmpeg::video::{EncoderSettings, VideoEncoder};
use screenflow_media::quality::{EncoderVendor, VideoCodec};
use screenflow_room::log;
use screenflow_settings::auto_config::{EncoderInfo, GpuInfo, HardwareProfile};
use std::sync::{Mutex, PoisonError};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_PROB, CR_SUCCESS, DIGCF_PRESENT, DN_HAS_PROBLEM, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY,
    SP_DEVINFO_DATA, SPDRP_DEVICEDESC, SPDRP_DRIVER, SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SPDRP_SERVICE, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11VideoDevice};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_BINARY, REG_VALUE_TYPE, RRF_RT_ANY, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

/// Do melhor para o mais simples, por marca. O `libx264` só existe em builds GPL do FFmpeg; o `libopenh264` é a reserva
/// por software da build LGPL.
const CANDIDATES: [(&str, VideoCodec, EncoderVendor); 11] = [
    ("av1_nvenc", VideoCodec::Av1, EncoderVendor::Nvidia),
    ("hevc_nvenc", VideoCodec::Hevc, EncoderVendor::Nvidia),
    ("h264_nvenc", VideoCodec::H264, EncoderVendor::Nvidia),
    ("av1_amf", VideoCodec::Av1, EncoderVendor::Amd),
    ("hevc_amf", VideoCodec::Hevc, EncoderVendor::Amd),
    ("h264_amf", VideoCodec::H264, EncoderVendor::Amd),
    ("av1_qsv", VideoCodec::Av1, EncoderVendor::Intel),
    ("hevc_qsv", VideoCodec::Hevc, EncoderVendor::Intel),
    ("h264_qsv", VideoCodec::H264, EncoderVendor::Intel),
    ("libx264", VideoCodec::H264, EncoderVendor::Software),
    ("libopenh264", VideoCodec::H264, EncoderVendor::Software),
];

const H264_VLD: GUID = GUID::from_u128(0x1b81be68_a0c7_11d3_b984_00c04f2e73c5);
const HEVC_MAIN: GUID = GUID::from_u128(0x5b11d51b_2f4c_4452_bcc3_09f2a1160cc0);
const AV1_PROFILE0: GUID = GUID::from_u128(0xb8be4ccb_cf53_46ba_8d59_d6b8a6da5d2a);
const DISPLAY_CLASS: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

const MICROSOFT: u32 = 0x1414;
const NVIDIA: u32 = 0x10DE;
const NO_VENDOR_DRIVER: &str = "está sem o driver do fabricante (o Windows usa o vídeo básico): instale o driver da placa";

/// Tudo o que a configuração automática usa. Demora (abre cada encoder): chame fora da thread da tela. O resultado fica
/// guardado; `refresh` detecta de novo.
pub fn detect(refresh: bool) -> HardwareProfile {
    static CACHED: Mutex<Option<HardwareProfile>> = Mutex::new(None);
    let mut cached = CACHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(profile) = cached.as_ref().filter(|_| !refresh) {
        return profile.clone();
    }
    let gpus = gpus(refresh);
    let (encoders, encoder_failures) = encoders(&gpus);
    let monitors = screenflow_wincapture::discovery::monitors();
    let best = monitors.iter().find(|m| m.is_primary).or(monitors.first());
    let profile = HardwareProfile {
        hardware_decoders: hardware_decoders(),
        cpu_cores: std::thread::available_parallelism().map_or(1, |n| n.get()) as i32,
        memory_mb: memory_mb(),
        monitor_width: best.map_or(1920, |m| m.width),
        monitor_height: best.map_or(1080, |m| m.height),
        monitor_refresh_hz: monitors.iter().map(|m| m.refresh_rate_hz).max().unwrap_or(60),
        os_version: os_version(),
        gpus,
        encoders,
        encoder_failures,
    };
    let names = |list: Vec<String>| list.join(", ");
    log::info(&format!(
        "Hardware: GPUs=[{}] encoders=[{}] decodersHW=[{}] CPU={} RAM={} MB",
        names(profile.gpus.iter().map(describe).collect()),
        names(profile.encoders.iter().map(|e| e.ffmpeg_name.clone()).collect()),
        names(profile.hardware_decoders.iter().map(|d| format!("{d:?}")).collect()),
        profile.cpu_cores,
        profile.memory_mb
    ));
    for (name, messages) in &profile.encoder_failures {
        log::info(&format!("Encoder {name} não abriu: {}", if messages.is_empty() { "sem mensagem do FFmpeg".into() } else { messages.join(" | ") }));
    }
    *cached = Some(profile.clone());
    profile
}

fn describe(gpu: &GpuInfo) -> String {
    let extra = |value: &Option<String>, before: &str| value.as_ref().map(|v| format!(", {before}{v}")).unwrap_or_default();
    format!("{} ({:?}, {} MB{}{})", gpu.name, gpu.vendor, gpu.dedicated_video_memory_mb, extra(&gpu.driver, "driver "), extra(&gpu.problem, ""))
}

/// Só as placas de vídeo: rápido (não abre encoders), para o cartão da placa aparecer logo.
pub fn gpus(refresh: bool) -> Vec<GpuInfo> {
    static CACHED: Mutex<Option<Vec<GpuInfo>>> = Mutex::new(None);
    let mut cached = CACHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(gpus) = cached.as_ref().filter(|_| !refresh) {
        return gpus.clone();
    }
    let gpus = detect_gpus();
    *cached = Some(gpus.clone());
    gpus
}

fn vendor_from_id(id: u32) -> EncoderVendor {
    match id {
        NVIDIA => EncoderVendor::Nvidia,
        0x1002 | 0x1022 => EncoderVendor::Amd,
        0x8086 => EncoderVendor::Intel,
        _ => EncoderVendor::Software,
    }
}

/// As placas pelo DXGI (cada uma lida à parte) e, para as que ele não mostra, pela lista de dispositivos do Windows: uma
/// placa com erro no driver (o famoso código 43) ou desativada não aparece no DXGI, mas aparece lá com o motivo.
fn detect_gpus() -> Vec<GpuInfo> {
    let devices = display_devices();
    let mut list: Vec<GpuInfo> = Vec::new();
    let mut seen: Vec<(u32, u32)> = Vec::new();
    // SAFETY: chamadas COM com objetos válidos.
    match unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        Err(error) => log::warn(&format!("Falha ao listar GPUs pelo DXGI: {}", error.message())),
        Ok(factory) => {
            for index in 0..16 {
                // SAFETY: idem.
                let adapter = match unsafe { factory.EnumAdapters1(index) } {
                    Ok(adapter) => adapter,
                    Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                    // Um adaptador que não abre não para a lista: o próximo pode ser a placa de verdade.
                    Err(error) => {
                        log::warn(&format!("DXGI: o adaptador {index} não abriu ({}).", error.message()));
                        continue;
                    }
                };
                // SAFETY: idem.
                let Ok(description) = (unsafe { adapter.GetDesc1() }) else { continue };
                // O renderizador por software (WARP) não é placa de vídeo.
                if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let end = description.Description.iter().position(|c| *c == 0).unwrap_or(description.Description.len());
                let name = String::from_utf16_lossy(&description.Description[..end]).trim().to_owned();
                let (vendor_id, device_id) = (description.VendorId, description.DeviceId);
                let device = devices.iter().find(|d| (d.vendor_id, d.device_id) == (vendor_id, device_id));
                seen.push((vendor_id, device_id));
                let vendor = vendor_from_id(vendor_id);
                let basic = vendor != EncoderVendor::Software && (is_basic_name(&name) || device.is_some_and(|d| d.basic_driver));
                let shown = match (basic, name.is_empty()) {
                    (true, _) => no_driver_name(vendor).into(),
                    (_, false) => name,
                    _ => device.map_or("Placa de vídeo".into(), |d| d.name.clone()),
                };
                list.push(GpuInfo {
                    driver: if basic { None } else { driver_label(vendor_id, driver_version(&adapter).or_else(|| device.and_then(|d| d.driver_version.clone()))) },
                    problem: device.and_then(|d| d.problem.clone()).or_else(|| basic.then(|| NO_VENDOR_DRIVER.into())),
                    ..GpuInfo::new(&shown, vendor, (description.DedicatedVideoMemory / (1024 * 1024)) as i64)
                });
            }
        }
    }
    for device in devices.into_iter().filter(|d| d.vendor_id != MICROSOFT) {
        let vendor = vendor_from_id(device.vendor_id);
        // Sem o driver do fabricante a placa se chama "Vídeo Básico da Microsoft", igual à entrada do DXGI: o nome não conta.
        let basic = device.basic_driver && vendor != EncoderVendor::Software;
        let listed = seen.contains(&(device.vendor_id, device.device_id)) || (!basic && list.iter().any(|g| g.name.to_lowercase() == device.name.to_lowercase()));
        // Uma placa que o DXGI não mostrou: com problema no Windows, sem o driver do fabricante, ou o DXGI não respondeu.
        if listed || (device.problem.is_none() && !basic && list.iter().any(|g| g.vendor != EncoderVendor::Software)) {
            continue;
        }
        list.push(GpuInfo {
            driver: if basic { None } else { driver_label(device.vendor_id, device.driver_version) },
            problem: device.problem.or_else(|| basic.then(|| NO_VENDOR_DRIVER.into())),
            ..GpuInfo::new(if basic { no_driver_name(vendor) } else { &device.name }, vendor, device.memory_mb)
        });
    }
    list
}

/// Sem o driver do fabricante, o Windows mostra a placa como "Vídeo Básico da Microsoft" (em inglês ou em português).
fn is_basic_name(name: &str) -> bool {
    let name = name.to_lowercase();
    ["basic display", "vídeo básico", "video básico", "video basico"].iter().any(|basic| name.contains(basic))
}

fn no_driver_name(vendor: EncoderVendor) -> &'static str {
    match vendor {
        EncoderVendor::Nvidia => "Placa NVIDIA sem driver",
        EncoderVendor::Amd => "Placa AMD sem driver",
        EncoderVendor::Intel => "Placa Intel sem driver",
        EncoderVendor::Software => "Placa de vídeo sem driver",
    }
}

fn driver_label(vendor_id: u32, version: Option<String>) -> Option<String> {
    let version = version?;
    Some(if vendor_id == NVIDIA { GpuInfo::nvidia_version(Some(&version)).unwrap_or(version) } else { version })
}

/// "31.0.15.5222": a versão do driver de vídeo, pelo DXGI.
fn driver_version(adapter: &IDXGIAdapter1) -> Option<String> {
    // SAFETY: chamada COM com um objeto válido.
    let version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok()?;
    Some(format!("{}.{}.{}.{}", version >> 48 & 0xFFFF, version >> 32 & 0xFFFF, version >> 16 & 0xFFFF, version & 0xFFFF))
}

/// Uma placa de vídeo na lista de dispositivos do Windows.
struct DisplayDevice {
    name: String,
    vendor_id: u32,
    device_id: u32,
    driver_version: Option<String>,
    memory_mb: i64,
    problem: Option<String>,
    basic_driver: bool,
}

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: a lista é a do `SetupDiGetClassDevsW`, solta uma vez.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// As placas de vídeo presentes no Windows (Gerenciador de Dispositivos), com o problema de cada uma.
fn display_devices() -> Vec<DisplayDevice> {
    // SAFETY: a classe é uma constante; a lista é solta em `drop`.
    let set = match unsafe { SetupDiGetClassDevsW(Some(&DISPLAY_CLASS), PCWSTR::null(), None, DIGCF_PRESENT) } {
        Ok(set) => DeviceSet(set),
        Err(error) => {
            log::warn(&format!("Falha ao ler as placas de vídeo do Windows: {}", error.message()));
            return Vec::new();
        }
    };
    let mut list = Vec::new();
    for index in 0..16 {
        let mut data = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        // SAFETY: a estrutura tem o tamanho informado.
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut data) }.is_err() {
            break;
        }
        let read = |what| property(&set, &data, what);
        let name = read(SPDRP_FRIENDLYNAME).or_else(|| read(SPDRP_DEVICEDESC)).unwrap_or_else(|| "Placa de vídeo".into());
        let hardware_id = read(SPDRP_HARDWAREID).unwrap_or_default().to_uppercase();
        let key = read(SPDRP_DRIVER).map(|key| format!("SYSTEM\\CurrentControlSet\\Control\\Class\\{key}"));
        let value = |name| key.as_deref().and_then(|key| registry(key, name));
        let bytes = value("HardwareInformation.qwMemorySize").or_else(|| value("HardwareInformation.MemorySize")).map_or(0, |(_, raw)| number(&raw));
        list.push(DisplayDevice {
            vendor_id: hex_after(&hardware_id, "VEN_"),
            device_id: hex_after(&hardware_id, "DEV_"),
            driver_version: value("DriverVersion").filter(|(kind, _)| *kind != REG_BINARY).map(|(_, raw)| wide(&raw)).filter(|v| !v.is_empty()),
            memory_mb: (bytes / (1024 * 1024)) as i64,
            problem: problem_of(data.DevInst),
            // O serviço "BasicDisplay" é o vídeo básico da Microsoft (vale em qualquer idioma).
            basic_driver: read(SPDRP_SERVICE).is_some_and(|s| s.eq_ignore_ascii_case("BasicDisplay")) || is_basic_name(&name),
            name,
        });
    }
    list
}

fn number(raw: &[u8]) -> u64 {
    let mut value = [0u8; 8];
    let length = if raw.len() >= 8 { 8 } else { raw.len().min(4) };
    value[..length].copy_from_slice(&raw[..length]);
    u64::from_le_bytes(value)
}

/// O primeiro texto de um valor do Windows em UTF-16.
fn wide(raw: &[u8]) -> String {
    let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&units).trim().to_owned()
}

fn registry(key: &str, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let (mut kind, mut data, mut size) = (REG_VALUE_TYPE::default(), vec![0u8; 512], 512u32);
    // SAFETY: o tamanho informado é o do vetor.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_ANY,
            Some(&mut kind),
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    result.is_ok().then(|| {
        data.truncate(size as usize);
        (kind, data)
    })
}

/// O problema que o Gerenciador de Dispositivos mostra (o código e o que ele quer dizer).
fn problem_of(device: u32) -> Option<String> {
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS::default(), CM_PROB::default());
    // SAFETY: os ponteiros são locais.
    if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device, 0) } != CR_SUCCESS || status.0 & DN_HAS_PROBLEM.0 == 0 {
        return None;
    }
    Some(match problem.0 {
        14 => "o Windows precisa reiniciar para a placa funcionar (código 14)".into(),
        22 => "desativada no Gerenciador de Dispositivos (código 22)".into(),
        28 => "sem driver instalado (código 28)".into(),
        code @ (31 | 39) => format!("o driver não carregou (código {code})"),
        43 => "o Windows parou a placa porque ela relatou problemas (código 43)".into(),
        code => format!("com problema no Gerenciador de Dispositivos (código {code})"),
    })
}

fn hex_after(text: &str, marker: &str) -> u32 {
    text.find(marker).and_then(|at| text.get(at + marker.len()..at + marker.len() + 4)).and_then(|hex| u32::from_str_radix(hex, 16).ok()).unwrap_or(0)
}

fn property(set: &DeviceSet, data: &SP_DEVINFO_DATA, what: SETUP_DI_REGISTRY_PROPERTY) -> Option<String> {
    let (mut buffer, mut size) = ([0u8; 1024], 0u32);
    // SAFETY: o tamanho do vetor vai junto.
    unsafe { SetupDiGetDeviceRegistryPropertyW(set.0, data, what, None, Some(&mut buffer), Some(&mut size)) }.ok()?;
    let text = wide(&buffer[..(size as usize).min(buffer.len())]);
    (!text.is_empty()).then_some(text)
}

type Failures = Vec<(String, Vec<String>)>;

/// Abre cada encoder num quadro pequeno. Só tenta os da marca das placas que existem (uma NVIDIA sozinha não precisa
/// esperar o AMF e o Quick Sync falharem); se nenhuma placa for achada, tenta todos.
fn encoders(gpus: &[GpuInfo]) -> (Vec<EncoderInfo>, Failures) {
    let (mut list, mut failures): (Vec<EncoderInfo>, Failures) = Default::default();
    let Ok(api) = screenflow_ffmpeg::ensure_loaded() else { return (list, failures) };
    // Uma placa com problema também entra: o Windows pode apontar algo com o encoder funcionando.
    let vendors: Vec<EncoderVendor> = gpus.iter().map(|g| g.vendor).filter(|v| *v != EncoderVendor::Software).collect();
    for (name, codec, vendor) in CANDIDATES {
        let software = vendor == EncoderVendor::Software;
        // Um software basta.
        if (software && list.iter().any(|e| !e.hardware)) || (!software && !vendors.is_empty() && !vendors.contains(&vendor)) {
            continue;
        }
        let settings = EncoderSettings { encoder_name: name.into(), codec, width: 1280, height: 720, fps: 60, bitrate_kbps: 5000 };
        let (opened, messages) = screenflow_ffmpeg::log::capture(api, || VideoEncoder::open(settings, None));
        match opened {
            Ok(_) => {
                let max = if codec == VideoCodec::H264 { 4096 } else { 8192 };
                list.push(EncoderInfo { ffmpeg_name: name.into(), codec, vendor, hardware: !software, max_width: max, max_height: max });
            }
            Err(error) if !software && !error.contains("não existe nesta build") => failures.push((name.into(), messages)),
            Err(_) => {}
        }
    }
    (list, failures)
}

fn hardware_decoders() -> Vec<VideoCodec> {
    let mut found = Vec::new();
    let mut device: Option<ID3D11Device> = None;
    // SAFETY: chamadas COM com objetos válidos.
    unsafe {
        let created = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        );
        let Some(video) = created.ok().and(device).and_then(|d| d.cast::<ID3D11VideoDevice>().ok()) else { return found };
        for index in 0..video.GetVideoDecoderProfileCount() {
            let Ok(profile) = video.GetVideoDecoderProfile(index) else { continue };
            let codec = match profile {
                H264_VLD => VideoCodec::H264,
                HEVC_MAIN => VideoCodec::Hevc,
                AV1_PROFILE0 => VideoCodec::Av1,
                _ => continue,
            };
            if !found.contains(&codec) {
                found.push(codec);
            }
        }
    }
    found
}

fn memory_mb() -> i64 {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a estrutura tem o tamanho informado.
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => (status.ullTotalPhys / (1024 * 1024)) as i64,
        Err(_) => 0,
    }
}

fn os_version() -> String {
    let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: a estrutura tem o tamanho informado.
    let _ = unsafe { RtlGetVersion(&mut version) };
    format!("Microsoft Windows NT {}.{}.{}.0", version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber)
}
