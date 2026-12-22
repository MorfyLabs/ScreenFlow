//! A configuração automática (`AutoConfigurator.cs`): escolhe o melhor perfil para o PC e a rede. O encoder (AV1 >
//! HEVC > H.264, hardware primeiro), a resolução e o FPS limitados pelo monitor e pela placa, e o bitrate limitado pela
//! banda medida até quem assiste. Também o nome curto e o driver das placas de vídeo e o motivo, numa frase, de o
//! encoder da placa não ter aberto.

use crate::settings::AppSettings;
use regex::Regex;
use screenflow_media::quality::{self, EncoderVendor, FRAME_RATES, Resolution, VideoCodec};
use screenflow_room::net_time::NetTime;
use screenflow_room::text;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: EncoderVendor,
    pub dedicated_video_memory_mb: i64,
    /// A versão do driver como o fabricante mostra ("552.22" na NVIDIA), ou a do Windows ("31.0.15.5222").
    pub driver: Option<String>,
    /// O Windows achou a placa mas ela não está funcionando (driver com erro, desativada): o motivo, para o cartão.
    pub problem: Option<String>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static MARKS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\((R|TM)\)|[®™]"));
static BRAND: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^\s*(NVIDIA|AMD|Intel)\s+"));
// O C# usa `^GeForce\s+(?=(RTX|GTX)\b)`; aqui o "RTX/GTX" é capturado e devolvido no lugar (o regex do Rust não tem
// olhar adiante).
static GEFORCE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^GeForce\s+((?:RTX|GTX)\b)"));
static SUFFIX: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\s+(Graphics|Series)\s*$"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| regex(r"\s{2,}"));

impl GpuInfo {
    pub fn new(name: &str, vendor: EncoderVendor, dedicated_video_memory_mb: i64) -> Self {
        GpuInfo { name: name.into(), vendor, dedicated_video_memory_mb, driver: None, problem: None }
    }

    /// O nome curto para o cartão: "NVIDIA GeForce RTX 2060" vira "RTX 2060", "Intel(R) Arc(TM) A770 Graphics" vira
    /// "Arc A770".
    pub fn short_name(&self) -> String {
        let name = MARKS.replace_all(&self.name, "");
        let name = BRAND.replace(&name, "");
        let name = GEFORCE.replace(&name, "$1");
        let name = SUFFIX.replace(&name, "");
        let name = SPACES.replace_all(&name, " ");
        let name = text::trim(&name);
        if name.is_empty() { self.name.clone() } else { name.to_string() }
    }

    /// A memória que conta para escolher a principal. Uma NVIDIA ou AMD com problema que não informa a memória (sem o
    /// driver dela, o Windows não sabe) conta como uma dedicada de 4 GB: é ela que a pessoa espera ver no cartão.
    fn ranking_memory(&self) -> i64 {
        if self.problem.is_some() && self.dedicated_video_memory_mb <= 0 && matches!(self.vendor, EncoderVendor::Nvidia | EncoderVendor::Amd) {
            4096
        } else {
            self.dedicated_video_memory_mb
        }
    }

    /// A placa principal: as de verdade antes das virtuais e do vídeo básico da Microsoft ("Software"), e entre elas a
    /// com mais memória de vídeo (a dedicada, não a integrada).
    pub fn main(gpus: &[GpuInfo]) -> Option<&GpuInfo> {
        let mut sorted: Vec<&GpuInfo> = gpus.iter().collect();
        sorted.sort_by_key(|g| (g.vendor == EncoderVendor::Software, std::cmp::Reverse(g.ranking_memory()), g.problem.is_some()));
        sorted.first().copied()
    }

    /// A versão do driver da NVIDIA a partir da do Windows: "31.0.15.5222" vira "552.22" (os 5 últimos dígitos das duas
    /// últimas partes). `None` se o texto não tiver esse formato.
    pub fn nvidia_version(windows_version: Option<&str>) -> Option<String> {
        let parts: Vec<&str> = windows_version.unwrap_or_default().split('.').collect();
        // A NVIDIA usa sempre 2 dígitos na terceira parte e 4 na última ("31.0.15.5222").
        if parts.len() != 4 || parts[2].len() != 2 || parts[3].len() != 4 || !parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let digits = format!("{}{}", parts[2], parts[3]);
        let last = &digits[digits.len() - 5..];
        Some(format!("{}.{}", last[..3].parse::<i32>().ok()?, &last[3..]))
    }

    /// Por que o encoder da placa não abriu, numa frase para o cartão, a partir das mensagens do FFmpeg ao tentar abrir.
    /// `None` quando as mensagens não dizem nada conhecido.
    pub fn encoder_hint<S: AsRef<str>>(vendor: EncoderVendor, messages: &[S]) -> Option<String> {
        let text = messages.iter().map(|m| m.as_ref()).collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return None;
        }
        let found = |pattern: &str| regex(&format!("(?i){pattern}")).is_match(&text);
        if vendor == EncoderVendor::Nvidia {
            if found(r"required nvenc API version|minimum required Nvidia driver|nvenc API version") {
                return Some(match regex(r"(?i)driver for nvenc is (\d{3}\.\d{2})").captures(&text) {
                    Some(minimum) => format!("o driver da NVIDIA é antigo para o NVENC: atualize para o {} ou mais novo", &minimum[1]),
                    None => "o driver da NVIDIA é antigo para o NVENC: atualize o driver".into(),
                });
            }
            if found(r"out of memory|incompatible client key|OpenEncodeSessionEx failed") {
                return Some("o NVENC está ocupado por outro app (OBS, Discord, gravação da NVIDIA): feche e detecte de novo".into());
            }
            if found(r"Cannot load nvcuda|Cannot load nvEncodeAPI|CUDA_ERROR") {
                return Some("o driver da NVIDIA não carregou o NVENC: reinstale o driver".into());
            }
            if found(r"No capable devices found|No NVENC capable devices") {
                return Some("a placa não tem NVENC para esse formato".into());
            }
        }
        if vendor == EncoderVendor::Amd && found(r"amfrt|AMF") {
            return Some("o driver da AMD não abriu o AMF: atualize o driver".into());
        }
        if vendor == EncoderVendor::Intel && found(r"mfx|qsv|vpl") {
            return Some("o driver da Intel não abriu o Quick Sync: atualize o driver".into());
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderInfo {
    pub ffmpeg_name: String,
    pub codec: VideoCodec,
    pub vendor: EncoderVendor,
    pub hardware: bool,
    pub max_width: i32,
    pub max_height: i32,
}

impl EncoderInfo {
    pub fn label(&self) -> String {
        format!("{} · {}{}", quality::codec_label(self.codec), self.ffmpeg_name, if self.hardware { "" } else { " (software)" })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareProfile {
    pub gpus: Vec<GpuInfo>,
    pub encoders: Vec<EncoderInfo>,
    pub hardware_decoders: Vec<VideoCodec>,
    pub cpu_cores: i32,
    pub memory_mb: i64,
    pub monitor_width: i32,
    pub monitor_height: i32,
    pub monitor_refresh_hz: i32,
    pub os_version: String,
    /// Os encoders por hardware que não abriram e as mensagens do FFmpeg de cada um ("hevc_nvenc" → mensagens).
    pub encoder_failures: Vec<(String, Vec<String>)>,
}

impl HardwareProfile {
    pub fn main_gpu(&self) -> Option<&GpuInfo> {
        GpuInfo::main(&self.gpus)
    }

    /// O encoder da placa principal (o melhor formato dela), ou `None` se ela não tiver um que abriu.
    pub fn main_gpu_encoder(&self) -> Option<&EncoderInfo> {
        let gpu = self.main_gpu()?;
        best_by_codec(self.encoders.iter().filter(|e| e.hardware && e.vendor == gpu.vendor))
    }

    /// Por que a placa principal ficou sem encoder (para o cartão), ou `None`.
    pub fn main_gpu_encoder_hint(&self) -> Option<String> {
        let gpu = self.main_gpu()?;
        if self.main_gpu_encoder().is_some() {
            return None;
        }
        let messages: Vec<&String> = self.encoder_failures.iter().filter(|(name, _)| vendor_of(name) == gpu.vendor).flat_map(|(_, m)| m).collect();
        GpuInfo::encoder_hint(gpu.vendor, &messages)
    }
}

/// O primeiro com o melhor codec (o `OrderByDescending(Codec).First()` do C#, que é estável).
fn best_by_codec<'a>(encoders: impl Iterator<Item = &'a EncoderInfo>) -> Option<&'a EncoderInfo> {
    encoders.fold(None, |best: Option<&EncoderInfo>, e| match best {
        Some(b) if (b.codec as i32) >= (e.codec as i32) => Some(b),
        _ => Some(e),
    })
}

/// O fabricante pelo nome do encoder do FFmpeg ("hevc_nvenc" → NVIDIA).
pub fn vendor_of(ffmpeg_name: &str) -> EncoderVendor {
    if ffmpeg_name.ends_with("_nvenc") {
        EncoderVendor::Nvidia
    } else if ffmpeg_name.ends_with("_amf") {
        EncoderVendor::Amd
    } else if ffmpeg_name.ends_with("_qsv") {
        EncoderVendor::Intel
    } else {
        EncoderVendor::Software
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetworkProfile {
    pub radmin_address: Option<String>,
    pub link_speed_mbps: i64,
    pub measured_mbps: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoConfigResult {
    pub resolution: Resolution,
    pub fps: i32,
    pub codec: VideoCodec,
    pub encoder: String,
    pub bitrate_kbps: i32,
    pub fec_group_size: i32,
    pub notes: Vec<String>,
}

/// Um número como o `ToString()` do .NET em pt-BR mostra (vírgula decimal).
fn pt_number(value: f64) -> String {
    crate::dotnet::double(value).replace('.', ",")
}

pub fn recommend(hardware: &HardwareProfile, network: &NetworkProfile) -> AutoConfigResult {
    let mut notes = Vec::new();
    // Hardware primeiro; depois o melhor codec; no empate, o primeiro da lista.
    let mut best: Option<&EncoderInfo> = None;
    for e in &hardware.encoders {
        let better = match best {
            None => true,
            Some(b) => (e.hardware, e.codec as i32) > (b.hardware, b.codec as i32),
        };
        if better {
            best = Some(e);
        }
    }
    let encoder = match best {
        Some(e) => e.clone(),
        None => {
            notes.push("Nenhum encoder de vídeo encontrado. Confira se a pasta \"ffmpeg\" está junto do ScreenFlow.exe.".into());
            EncoderInfo { ffmpeg_name: "libx264".into(), codec: VideoCodec::H264, vendor: EncoderVendor::Software, hardware: false, max_width: 1920, max_height: 1080 }
        }
    };
    if !encoder.hardware {
        notes.push("Sem encoder por hardware: 4K a 165 FPS não vai rodar. O perfil foi limitado a 1080p 60 FPS.".into());
    }

    // Resolução: a maior da lista que cabe no monitor e no encoder.
    let max_w = (if hardware.monitor_width > 0 { hardware.monitor_width } else { 1920 }).min(encoder.max_width);
    let max_h = (if hardware.monitor_height > 0 { hardware.monitor_height } else { 1080 }).min(encoder.max_height);
    let all = Resolution::all();
    let mut resolution = all.iter().rfind(|r| r.width <= max_w && r.height <= max_h).cloned().unwrap_or_else(Resolution::p720);

    // FPS: até a taxa do monitor (165 no máximo).
    let refresh = if hardware.monitor_refresh_hz > 0 { hardware.monitor_refresh_hz } else { 60 };
    let mut fps = FRAME_RATES.iter().copied().filter(|f| *f <= refresh.wrapping_add(1)).max().unwrap_or(30);

    if !encoder.hardware {
        let limit = Resolution::p1080().pixels().min(resolution.pixels());
        resolution = all.iter().rfind(|r| r.pixels() <= limit).cloned().unwrap_or_else(Resolution::p720);
        fps = fps.min(if hardware.cpu_cores >= 8 { 60 } else { 30 });
    } else if resolution == Resolution::p2160() && fps > 60 && !supports_high_rate_4k(hardware, &encoder) {
        fps = 120;
        notes.push("A GPU detectada provavelmente não codifica 4K acima de 120 FPS em tempo real. FPS limitado a 120.".into());
    }

    if hardware.cpu_cores < 4 {
        fps = fps.min(60);
        notes.push("CPU com menos de 4 núcleos: FPS limitado a 60 para não travar a rede e o áudio.".into());
    }

    // Bitrate: a tabela de perfis, limitada a 70% da banda medida (ou da velocidade do link).
    let mut bitrate = quality::target_bitrate_kbps(&resolution, fps, encoder.codec);
    let budget = network.measured_mbps.unwrap_or(if network.link_speed_mbps > 0 { network.link_speed_mbps as f64 } else { 0.0 });
    if budget > 0.0 {
        let cap = (budget * 1000.0 * 0.7) as i32;
        while bitrate > cap {
            // Reduz o FPS acima de 60 primeiro, depois a resolução, como no controle adaptativo.
            if fps > 60 {
                fps = FRAME_RATES.iter().copied().filter(|f| *f < fps).max().unwrap_or(fps);
            } else if resolution != Resolution::p720() {
                let index = all.iter().position(|r| *r == resolution).unwrap_or(1);
                resolution = all[index - 1].clone();
            } else if fps > 30 {
                fps = 30;
            } else {
                break;
            }
            bitrate = quality::target_bitrate_kbps(&resolution, fps, encoder.codec);
        }
        bitrate = bitrate.min(cap.max(2_000));
        match network.measured_mbps {
            None => notes.push(format!(
                "Bitrate limitado pela velocidade do adaptador ({} Mbps). Rode o teste de banda com um viewer conectado para um ajuste mais preciso.",
                pt_number(budget)
            )),
            Some(_) => notes.push(format!("Banda medida até o viewer: {:.0} Mbps. Bitrate limitado a 70% disso.", budget.round())),
        }
    }

    if network.radmin_address.is_none() {
        notes.push("Radmin VPN não detectado. Instale e entre numa rede para transmitir pela internet.".into());
    }

    // Mais FEC em links lentos ou instáveis, menos em links rápidos.
    let fec = if budget > 0.0 && budget < 50.0 { 6 } else { 10 };
    AutoConfigResult { resolution, fps, codec: encoder.codec, encoder: encoder.ffmpeg_name, bitrate_kbps: bitrate, fec_group_size: fec, notes }
}

fn supports_high_rate_4k(hardware: &HardwareProfile, encoder: &EncoderInfo) -> bool {
    let gpu = hardware.gpus.iter().find(|g| g.vendor == encoder.vendor).map(|g| text::upper_invariant(&g.name)).unwrap_or_default();
    match encoder.vendor {
        // Gerações com NVENC de 8ª geração ou mais nova (Ada/Blackwell) ou dois encoders.
        EncoderVendor::Nvidia => gpu.contains("RTX 40") || gpu.contains("RTX 50") || gpu.contains("RTX 6000 ADA"),
        EncoderVendor::Amd => gpu.contains("RX 7") || gpu.contains("RX 9"),
        EncoderVendor::Intel => gpu.contains("ARC"),
        EncoderVendor::Software => false,
    }
}

/// Grava o perfil recomendado nas configurações (o bitrate fica no automático: o controle adaptativo cuida do resto).
pub fn apply(result: &AutoConfigResult, settings: &mut AppSettings) {
    settings.resolution = result.resolution.label.clone();
    settings.fps = result.fps;
    settings.preferred_codec = Some(result.codec as i32);
    settings.preferred_encoder = Some(result.encoder.clone());
    settings.bitrate_kbps = 0;
    settings.fec_group_size = result.fec_group_size;
    settings.auto_configured = true;
    settings.last_auto_config = Some(NetTime::now_local());
}
