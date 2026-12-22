//! A configuração automática (nome curto e driver das placas, motivo do encoder, perfil recomendado) conferida com
//! vetores gerados pela versão em C# 1.8.5.

use screenflow_media::quality::{EncoderVendor, VideoCodec};
use screenflow_security::b64;
use screenflow_settings::auto_config::{self, EncoderInfo, GpuInfo, HardwareProfile, NetworkProfile};

fn opt(field: &str) -> Option<String> {
    (field != "<null>").then(|| String::from_utf8(b64::decode(field).unwrap()).unwrap())
}

fn text(field: &str) -> String {
    opt(field).unwrap()
}

fn list(field: &str) -> Vec<String> {
    if field.is_empty() { Vec::new() } else { field.split(',').map(text).collect() }
}

fn vendor(field: &str) -> EncoderVendor {
    [EncoderVendor::Nvidia, EncoderVendor::Amd, EncoderVendor::Intel, EncoderVendor::Software][field.parse::<usize>().unwrap()]
}

fn items(field: &str) -> Vec<&str> {
    if field.is_empty() { Vec::new() } else { field.split(';').collect() }
}

#[test]
fn auto_config_matches_csharp() {
    let data = include_str!("data/csharp-autoconfig-1.8.5.txt");
    let mut counts = std::collections::BTreeMap::new();
    let mut failures = Vec::new();
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        *counts.entry(f[0]).or_insert(0) += 1;
        let (got, want) = match f[0] {
            "short" => (GpuInfo::new(&text(f[1]), EncoderVendor::Nvidia, 0).short_name(), text(f[2])),
            "nv" => (format!("{:?}", GpuInfo::nvidia_version(opt(f[1]).as_deref())), format!("{:?}", opt(f[2]))),
            "hint" => (format!("{:?}", GpuInfo::encoder_hint(vendor(f[1]), &list(f[2]))), format!("{:?}", opt(f[3]))),
            "rec" => {
                let gpus: Vec<GpuInfo> = items(f[1])
                    .into_iter()
                    .map(|g| {
                        let p: Vec<&str> = g.split('|').collect();
                        GpuInfo { name: text(p[0]), vendor: vendor(p[1]), dedicated_video_memory_mb: p[2].parse().unwrap(), problem: opt(p[3]), driver: opt(p[4]) }
                    })
                    .collect();
                let encoders: Vec<EncoderInfo> = items(f[2])
                    .into_iter()
                    .map(|e| {
                        let p: Vec<&str> = e.split('|').collect();
                        EncoderInfo {
                            ffmpeg_name: p[0].into(),
                            codec: VideoCodec::from_i64(p[1].parse().unwrap()).unwrap(),
                            vendor: vendor(p[2]),
                            hardware: p[3] == "True",
                            max_width: p[4].parse().unwrap(),
                            max_height: p[5].parse().unwrap(),
                        }
                    })
                    .collect();
                let encoder_failures = items(f[3])
                    .into_iter()
                    .map(|x| {
                        let (name, messages) = x.split_once(':').unwrap();
                        (name.to_string(), list(messages))
                    })
                    .collect();
                let hardware = HardwareProfile {
                    gpus: gpus.clone(),
                    encoders: encoders.clone(),
                    hardware_decoders: Vec::new(),
                    cpu_cores: f[4].parse().unwrap(),
                    memory_mb: 16384,
                    monitor_width: f[5].parse().unwrap(),
                    monitor_height: f[6].parse().unwrap(),
                    monitor_refresh_hz: f[7].parse().unwrap(),
                    os_version: "Windows".into(),
                    encoder_failures,
                };
                let measured = (f[10] != "-").then(|| f64::from_bits(u64::from_str_radix(f[10], 16).unwrap()));
                let network = NetworkProfile { radmin_address: opt(f[8]), link_speed_mbps: f[9].parse().unwrap(), measured_mbps: measured };
                let r = auto_config::recommend(&hardware, &network);
                let main = hardware.main_gpu().map_or(-1, |g| gpus.iter().position(|x| x == g).unwrap() as i64);
                let main_encoder = hardware.main_gpu_encoder().map_or(-1, |e| encoders.iter().position(|x| x == e).unwrap() as i64);
                let got = format!(
                    "{} {} {} {} {} {} {:?} | {} {} {:?} {:?}",
                    r.resolution.label,
                    r.fps,
                    r.codec as i32,
                    r.encoder,
                    r.bitrate_kbps,
                    r.fec_group_size,
                    r.notes,
                    main,
                    main_encoder,
                    hardware.main_gpu_encoder_hint(),
                    encoders.iter().map(|e| e.label()).collect::<Vec<_>>()
                );
                let want = format!(
                    "{} {} {} {} {} {} {:?} | {} {} {:?} {:?}",
                    f[11],
                    f[12],
                    f[13],
                    f[14],
                    f[15],
                    f[16],
                    list(f[17]),
                    f[18],
                    f[19],
                    opt(f[20]),
                    list(f[21])
                );
                (got, want)
            }
            other => panic!("linha desconhecida: {other}"),
        };
        if got != want {
            failures.push(format!("linha {}: {}\n  rust: {got}\n  c#:   {want}", number + 1, &line[..line.len().min(300)]));
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.iter().take(15).cloned().collect::<Vec<_>>().join("\n"));
    assert!(counts["short"] > 2000 && counts["rec"] > 3000 && counts["hint"] > 1000 && counts["nv"] > 300);
}
