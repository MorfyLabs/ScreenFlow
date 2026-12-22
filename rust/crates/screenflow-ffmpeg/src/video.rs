//! Vídeo pelo FFmpeg (`VideoEncoder.cs` e `VideoDecoder.cs`): encoder por hardware (NVENC, AMF, Quick Sync) com preset
//! de baixa latência, sem B-frames e com intra-refresh, ou por software; decoder com D3D11VA quando há, e software como
//! reserva. NVENC e AMF recebem a textura NV12 direto da GPU (sem cópia); os outros recebem o quadro pela CPU.

use crate::sys::{self, AVRational, Api, GetFormat, Ptr, off};
use crate::{c_string, check, ensure_loaded};
use screenflow_media::quality::{self, VideoCodec};
use screenflow_room::log;
use std::ffi::c_int;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderSettings {
    pub encoder_name: String,
    pub codec: VideoCodec,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub bitrate_kbps: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedPacket {
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub timestamp_us: i64,
}

/// O formato de entrada pela CPU: NV12 para quase todos; I420 para os que não aceitam NV12.
pub fn cpu_pixel_format(encoder_name: &str) -> c_int {
    if matches!(encoder_name, "libopenh264" | "libsvtav1") { sys::AV_PIX_FMT_YUV420P } else { sys::AV_PIX_FMT_NV12 }
}

/// `IUnknown::AddRef` de um objeto COM (o FFmpeg solta essa referência ao fechar).
///
/// # Safety
/// `object` é um ponteiro COM válido.
unsafe fn com_add_ref(object: Ptr) {
    unsafe {
        let vtable = *(object as *const *const usize);
        let add_ref: unsafe extern "system" fn(Ptr) -> u32 = std::mem::transmute(*vtable.add(1));
        add_ref(object);
    }
}

/// Um `AVBufferRef` de dispositivo D3D11VA em volta de um `ID3D11Device*` que já existe.
///
/// # Safety
/// `device` é um `ID3D11Device*` válido.
unsafe fn wrap_d3d11_device(api: &Api, device: Ptr) -> Result<Ptr, String> {
    unsafe {
        let mut buffer = (api.av_hwdevice_ctx_alloc)(sys::AV_HWDEVICE_TYPE_D3D11VA);
        if buffer.is_null() {
            return Err("av_hwdevice_ctx_alloc: D3D11VA não está nesta build do FFmpeg".into());
        }
        let device_context: Ptr = sys::get(buffer, off::buffer_ref::DATA);
        let d3d: Ptr = sys::get(device_context, off::hw_device_context::HWCTX);
        com_add_ref(device);
        // AVD3D11VADeviceContext.device é o primeiro campo.
        sys::set(d3d, 0, device);
        let result = (api.av_hwdevice_ctx_init)(buffer);
        if result < 0 {
            (api.av_buffer_unref)(&mut buffer);
            return Err(format!("av_hwdevice_ctx_init: {}", crate::error_text(api, result)));
        }
        Ok(buffer)
    }
}

pub struct VideoEncoder {
    api: &'static Api,
    settings: EncoderSettings,
    zero_copy: bool,
    context: Ptr,
    hw_device: Ptr,
    hw_frames: Ptr,
    packet: Ptr,
    cpu_frame: Ptr,
    force_keyframe: bool,
}

unsafe impl Send for VideoEncoder {}

impl VideoEncoder {
    /// Abre o encoder. `d3d11_device`: o `ID3D11Device*` da captura; com ele, NVENC e AMF recebem a textura direto (e, se
    /// isso falhar, voltam para a cópia pela CPU). Sem ele (ou nos outros encoders), o quadro vem pela CPU.
    pub fn open(settings: EncoderSettings, d3d11_device: Option<Ptr>) -> Result<VideoEncoder, String> {
        let api = ensure_loaded()?;
        let codec = unsafe { (api.avcodec_find_encoder_by_name)(c_string(&settings.encoder_name).as_ptr()) };
        if codec.is_null() {
            return Err(format!("Encoder {} não existe nesta build do FFmpeg.", settings.encoder_name));
        }
        let gpu_capable = settings.encoder_name.ends_with("_nvenc") || settings.encoder_name.ends_with("_amf");
        let mut encoder = VideoEncoder {
            api,
            zero_copy: gpu_capable && d3d11_device.is_some(),
            settings,
            context: null_mut(),
            hw_device: null_mut(),
            hw_frames: null_mut(),
            packet: null_mut(),
            cpu_frame: null_mut(),
            force_keyframe: true,
        };
        match d3d11_device.filter(|_| encoder.zero_copy) {
            Some(device) => {
                if let Err(error) = encoder.open_with(codec, Some(device)) {
                    log::warn(&format!("Entrada D3D11 direta falhou em {} ({error}). Usando cópia de staging.", encoder.settings.encoder_name));
                    encoder.release();
                    encoder.zero_copy = false;
                    encoder.open_with(codec, None)?;
                }
            }
            None => encoder.open_with(codec, None)?,
        }
        encoder.packet = unsafe { (api.av_packet_alloc)() };
        let s = &encoder.settings;
        log::info(&format!(
            "Encoder {} aberto: {}x{} {} FPS {} kbps, zero-copy={}",
            s.encoder_name,
            s.width,
            s.height,
            s.fps,
            s.bitrate_kbps,
            if encoder.zero_copy { "True" } else { "False" }
        ));
        Ok(encoder)
    }

    pub fn settings(&self) -> &EncoderSettings {
        &self.settings
    }

    /// O quadro vai direto da textura da GPU (sem cópia pela CPU).
    pub fn zero_copy(&self) -> bool {
        self.zero_copy
    }

    pub fn is_hardware(&self) -> bool {
        !self.settings.encoder_name.starts_with("lib")
    }

    /// O formato do quadro pela CPU (NV12 ou I420).
    pub fn cpu_format(&self) -> c_int {
        cpu_pixel_format(&self.settings.encoder_name)
    }

    fn open_with(&mut self, codec: Ptr, gpu: Option<Ptr>) -> Result<(), String> {
        let api = self.api;
        let s = self.settings.clone();
        use off::codec_context as c;
        unsafe {
            self.context = (api.avcodec_alloc_context3)(codec);
            let ctx = self.context;
            sys::set(ctx, c::WIDTH, s.width);
            sys::set(ctx, c::HEIGHT, s.height);
            sys::set(ctx, c::TIME_BASE, AVRational { num: 1, den: 1_000_000 });
            sys::set(ctx, c::FRAMERATE, AVRational { num: s.fps, den: 1 });
            self.set_bitrate(s.bitrate_kbps);
            sys::set(ctx, c::MAX_B_FRAMES, 0 as c_int);
            // NVENC: o período do intra-refresh.
            sys::set(ctx, c::GOP_SIZE, if s.encoder_name.ends_with("_nvenc") { s.fps } else { s.fps.wrapping_mul(4) });
            let flags: c_int = sys::get(ctx, c::FLAGS);
            sys::set(ctx, c::FLAGS, flags | sys::AV_CODEC_FLAG_LOW_DELAY);
            sys::set(ctx, c::COLORSPACE, sys::AVCOL_SPC_BT709);
            sys::set(ctx, c::COLOR_PRIMARIES, sys::AVCOL_PRI_BT709);
            sys::set(ctx, c::COLOR_TRC, sys::AVCOL_TRC_BT709);
            sys::set(ctx, c::COLOR_RANGE, sys::AVCOL_RANGE_MPEG);
            sys::set(ctx, c::PIX_FMT, sys::AV_PIX_FMT_NV12);

            match gpu {
                Some(device) => {
                    self.hw_device = wrap_d3d11_device(api, device)?;
                    self.hw_frames = (api.av_hwframe_ctx_alloc)(self.hw_device);
                    let frames: Ptr = sys::get(self.hw_frames, off::buffer_ref::DATA);
                    use off::hw_frames_context as f;
                    sys::set(frames, f::FORMAT, sys::AV_PIX_FMT_D3D11);
                    sys::set(frames, f::SW_FORMAT, sys::AV_PIX_FMT_NV12);
                    sys::set(frames, f::WIDTH, s.width);
                    sys::set(frames, f::HEIGHT, s.height);
                    // Folga para o encoder segurar quadros em voo sem esgotar o pool.
                    sys::set(frames, f::INITIAL_POOL_SIZE, 6 as c_int);
                    check(api, (api.av_hwframe_ctx_init)(self.hw_frames), "av_hwframe_ctx_init")?;
                    sys::set(ctx, c::PIX_FMT, sys::AV_PIX_FMT_D3D11);
                    sys::set(ctx, c::HW_FRAMES_CTX, (api.av_buffer_ref)(self.hw_frames));
                }
                None => {
                    let threads = if s.encoder_name.starts_with("lib") {
                        std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) as c_int
                    } else {
                        1
                    };
                    sys::set(ctx, c::THREAD_COUNT, threads);
                    let format = cpu_pixel_format(&s.encoder_name);
                    sys::set(ctx, c::PIX_FMT, format);
                    self.cpu_frame = (api.av_frame_alloc)();
                    sys::set(self.cpu_frame, off::frame::FORMAT, format);
                    sys::set(self.cpu_frame, off::frame::WIDTH, s.width);
                    sys::set(self.cpu_frame, off::frame::HEIGHT, s.height);
                    check(api, (api.av_frame_get_buffer)(self.cpu_frame, 32), "av_frame_get_buffer")?;
                }
            }
            self.apply_low_latency_options();
            check(api, (api.avcodec_open2)(ctx, codec, null_mut()), &format!("avcodec_open2({})", s.encoder_name))
        }
    }

    fn set_bitrate(&mut self, kbps: i32) {
        use off::codec_context as c;
        let bit_rate = kbps as i64 * 1000;
        unsafe {
            sys::set(self.context, c::BIT_RATE, bit_rate);
            sys::set(self.context, c::RC_MAX_RATE, bit_rate);
            // VBV de ~2 quadros.
            let buffer = (bit_rate / self.settings.fps.max(1) as i64 * 2).min(i32::MAX as i64) as c_int;
            sys::set(self.context, c::RC_BUFFER_SIZE, buffer);
        }
    }

    fn apply_low_latency_options(&mut self) {
        let s = self.settings.clone();
        let name = s.encoder_name.as_str();
        if name.ends_with("_nvenc") {
            let heavy = s.width as i64 * s.height as i64 * s.fps as i64 > 2560 * 1440 * 144;
            self.option("preset", if heavy { "p1" } else { "p3" });
            for (key, value) in [
                ("tune", "ull"),
                ("rc", "cbr"),
                ("zerolatency", "1"),
                ("delay", "0"),
                ("intra-refresh", "1"),
                ("forced-idr", "1"),
                ("multipass", "disabled"),
                ("b_ref_mode", "disabled"),
            ] {
                self.option(key, value);
            }
        } else if name.ends_with("_amf") {
            for (key, value) in [
                ("usage", "ultralowlatency"),
                ("quality", "speed"),
                ("rc", "cbr"),
                ("enforce_hrd", "1"),
                ("header_insertion_mode", "idr"),
                ("latency", "1"),
            ] {
                self.option(key, value);
            }
        } else if name.ends_with("_qsv") {
            for (key, value) in [("preset", "veryfast"), ("low_power", "1"), ("async_depth", "1"), ("look_ahead", "0"), ("int_ref_type", "vertical")] {
                self.option(key, value);
            }
            self.option("int_ref_cycle_size", &(s.fps / 4).max(2).to_string());
            self.option("forced_idr", "1");
        } else if name == "libopenh264" {
            self.option("allow_skip_frames", "0");
            self.option("rc_mode", "bitrate");
        } else if name == "libx264" {
            self.option("preset", "ultrafast");
            self.option("tune", "zerolatency");
            self.option("intra-refresh", "1");
        }
    }

    fn option(&self, key: &str, value: &str) {
        // Opções que a versão ou o driver não conhecem são ignoradas.
        let private: Ptr = unsafe { sys::get(self.context, off::codec_context::PRIV_DATA) };
        if unsafe { (self.api.av_opt_set)(private, c_string(key).as_ptr(), c_string(value).as_ptr(), 0) } < 0 {
            log::debug(&format!("Opção {key}={value} não suportada por {}", self.settings.encoder_name));
        }
    }

    pub fn request_keyframe(&mut self) {
        self.force_keyframe = true;
    }

    /// Ajusta o bitrate sem reabrir o encoder (só o NVENC reconfigura em tempo real).
    pub fn try_update_bitrate(&mut self, kbps: i32) -> bool {
        if !self.settings.encoder_name.ends_with("_nvenc") {
            return false;
        }
        self.set_bitrate(kbps);
        self.settings.bitrate_kbps = kbps;
        true
    }

    /// Codifica um quadro NV12 que veio pela CPU (a cópia de staging da textura). `y` tem `y_pitch` bytes por linha
    /// e `height` linhas; `uv`, `uv_pitch` bytes por linha e `height / 2` linhas.
    pub fn encode_nv12(&mut self, y: &[u8], y_pitch: usize, uv: &[u8], uv_pitch: usize, timestamp_us: i64) -> Result<Vec<EncodedPacket>, String> {
        if self.cpu_frame.is_null() {
            return Err("O encoder recebe a textura da GPU (zero-copy).".into());
        }
        let (width, height) = (self.settings.width.max(0) as usize, self.settings.height.max(0) as usize);
        if y.len() < y_pitch * height.saturating_sub(1) + width || uv.len() < uv_pitch * (height / 2).saturating_sub(1) + width {
            return Err("Quadro NV12 menor que o tamanho do encoder.".into());
        }
        let frame = self.cpu_frame;
        unsafe {
            (self.api.av_frame_make_writable)(frame);
            let plane = |i: usize| -> (*mut u8, usize) {
                let data: *mut u8 = sys::get(frame, off::frame::DATA + i * 8);
                let line: c_int = sys::get(frame, off::frame::LINESIZE + i * 4);
                (data, line.max(0) as usize)
            };
            let (d0, l0) = plane(0);
            for row in 0..height {
                std::ptr::copy_nonoverlapping(y.as_ptr().add(row * y_pitch), d0.add(row * l0), width.min(l0));
            }
            let format: c_int = sys::get(frame, off::frame::FORMAT);
            if format == sys::AV_PIX_FMT_NV12 {
                let (d1, l1) = plane(1);
                for row in 0..height / 2 {
                    std::ptr::copy_nonoverlapping(uv.as_ptr().add(row * uv_pitch), d1.add(row * l1), width.min(l1));
                }
            } else {
                // NV12 → I420: separa U e V intercalados.
                let ((du, lu), (dv, lv)) = (plane(1), plane(2));
                for row in 0..height / 2 {
                    let source = &uv[row * uv_pitch..];
                    for x in 0..width / 2 {
                        *du.add(row * lu + x) = source[x * 2];
                        *dv.add(row * lv + x) = source[x * 2 + 1];
                    }
                }
            }
            self.send(frame, timestamp_us, false)
        }
    }

    /// Codifica a textura NV12 da GPU (zero-copy): `copy` recebe a textura do encoder (`ID3D11Texture2D*`) e a fatia, e
    /// copia o quadro para lá (`CopySubresourceRegion`).
    pub fn encode_texture(&mut self, timestamp_us: i64, copy: impl FnOnce(Ptr, u32) -> Result<(), String>) -> Result<Vec<EncodedPacket>, String> {
        if !self.zero_copy {
            return Err("O encoder recebe o quadro pela CPU.".into());
        }
        let api = self.api;
        unsafe {
            let mut frame = (api.av_frame_alloc)();
            let got = (api.av_hwframe_get_buffer)(self.hw_frames, frame, 0);
            if got < 0 {
                (api.av_frame_free)(&mut frame);
                return Err(format!("av_hwframe_get_buffer: {}", crate::error_text(api, got)));
            }
            let target: Ptr = sys::get(frame, off::frame::DATA);
            let index: usize = sys::get(frame, off::frame::DATA + 8);
            if let Err(error) = copy(target, index as u32) {
                (api.av_frame_free)(&mut frame);
                return Err(error);
            }
            self.send(frame, timestamp_us, true)
        }
    }

    /// # Safety
    /// `frame` é um `AVFrame*` pronto; com `owned`, ele é solto aqui.
    unsafe fn send(&mut self, frame: Ptr, timestamp_us: i64, owned: bool) -> Result<Vec<EncodedPacket>, String> {
        let api = self.api;
        unsafe {
            sys::set(frame, off::frame::PTS, timestamp_us);
            let flags: c_int = sys::get(frame, off::frame::FLAGS);
            if self.force_keyframe {
                sys::set(frame, off::frame::PICT_TYPE, sys::AV_PICTURE_TYPE_I);
                sys::set(frame, off::frame::FLAGS, flags | sys::AV_FRAME_FLAG_KEY);
                self.force_keyframe = false;
            } else {
                sys::set(frame, off::frame::PICT_TYPE, sys::AV_PICTURE_TYPE_NONE);
                sys::set(frame, off::frame::FLAGS, flags & !sys::AV_FRAME_FLAG_KEY);
            }
            let sent = (api.avcodec_send_frame)(self.context, frame);
            if owned {
                let mut frame = frame;
                (api.av_frame_free)(&mut frame);
            }
            check(api, sent, "avcodec_send_frame")?;
            let mut output = Vec::new();
            self.drain(&mut output)?;
            Ok(output)
        }
    }

    fn drain(&mut self, output: &mut Vec<EncodedPacket>) -> Result<(), String> {
        let api = self.api;
        loop {
            unsafe {
                let result = (api.avcodec_receive_packet)(self.context, self.packet);
                if result == sys::AVERROR_EAGAIN || result == sys::AVERROR_EOF {
                    return Ok(());
                }
                check(api, result, "avcodec_receive_packet")?;
                let flags: c_int = sys::get(self.packet, off::packet::FLAGS);
                let pts: i64 = sys::get(self.packet, off::packet::PTS);
                output.push(EncodedPacket { data: crate::audio::packet_bytes(self.packet), keyframe: flags & sys::AV_PKT_FLAG_KEY != 0, timestamp_us: pts });
                (api.av_packet_unref)(self.packet);
            }
        }
    }

    fn release(&mut self) {
        let api = self.api;
        unsafe {
            if !self.context.is_null() {
                (api.avcodec_free_context)(&mut self.context);
            }
            if !self.hw_frames.is_null() {
                (api.av_buffer_unref)(&mut self.hw_frames);
            }
            if !self.hw_device.is_null() {
                (api.av_buffer_unref)(&mut self.hw_device);
            }
            if !self.cpu_frame.is_null() {
                (api.av_frame_free)(&mut self.cpu_frame);
            }
        }
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        if !self.context.is_null() && !self.packet.is_null() {
            unsafe { (self.api.avcodec_send_frame)(self.context, null_mut()) };
            let mut discard = Vec::new();
            let _ = self.drain(&mut discard);
        }
        self.release();
        if !self.packet.is_null() {
            unsafe { (self.api.av_packet_free)(&mut self.packet) };
        }
    }
}

/// Um quadro decodificado em BGRA, pronto para a tela. O buffer é reaproveitado entre quadros (três em rodízio, para
/// a tela poder copiar um enquanto o próximo é escrito).
#[derive(Clone, Debug, Default)]
pub struct DecodedFrame {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub pixels: Vec<u8>,
    pub timestamp_us: i64,
}

pub type SharedFrame = Arc<Mutex<DecodedFrame>>;

#[derive(Clone, Debug)]
pub enum DecodeOutcome {
    None,
    Cpu(SharedFrame),
    /// O quadro ficou na GPU e foi mostrado por quem chamou.
    Gpu,
}

/// Recebe um quadro que ainda está na GPU (`ID3D11Texture2D*` de um array NV12, a fatia, largura e altura). `true` se
/// mostrou; `false` para o decoder converter pela CPU.
pub type GpuFrameHandler<'a> = &'a mut dyn FnMut(Ptr, i32, i32, i32) -> bool;

pub struct VideoDecoder {
    api: &'static Api,
    codec: VideoCodec,
    hardware: bool,
    shared_device: Ptr,
    context: Ptr,
    hw_device: Ptr,
    packet: Ptr,
    frame: Ptr,
    transfer: Ptr,
    scaler: Ptr,
    scaler_key: (c_int, c_int, c_int),
    buffers: [Option<SharedFrame>; 3],
    buffer_index: usize,
}

unsafe impl Send for VideoDecoder {}

unsafe extern "C" fn choose_format(_context: Ptr, formats: *const c_int) -> c_int {
    unsafe {
        let mut p = formats;
        while *p != sys::AV_PIX_FMT_NONE {
            if *p == sys::AV_PIX_FMT_D3D11 {
                return *p;
            }
            p = p.add(1);
        }
        log::warn("D3D11VA não oferecido para este stream; decodificando por software.");
        *formats
    }
}

impl VideoDecoder {
    /// `shared_device`: o `ID3D11Device*` do player na GPU (nulo: device próprio e cópia para a CPU).
    pub fn new(codec: VideoCodec, shared_device: Ptr) -> Result<VideoDecoder, String> {
        let api = ensure_loaded()?;
        let id = match codec {
            VideoCodec::Av1 => sys::AV_CODEC_ID_AV1,
            VideoCodec::Hevc => sys::AV_CODEC_ID_HEVC,
            VideoCodec::H264 => sys::AV_CODEC_ID_H264,
        };
        let mut decoder = VideoDecoder {
            api,
            codec,
            hardware: false,
            shared_device,
            context: null_mut(),
            hw_device: null_mut(),
            packet: null_mut(),
            frame: null_mut(),
            transfer: null_mut(),
            scaler: null_mut(),
            scaler_key: (0, 0, sys::AV_PIX_FMT_NONE),
            buffers: [None, None, None],
            buffer_index: 0,
        };
        // O decoder "av1" nativo do FFmpeg só funciona com hwaccel; libdav1d é a reserva por software.
        let mut found = unsafe { (api.avcodec_find_decoder)(id) };
        if decoder.try_open(found, true) {
            return Ok(decoder);
        }
        if codec == VideoCodec::Av1 {
            let dav1d = unsafe { (api.avcodec_find_decoder_by_name)(c_string("libdav1d").as_ptr()) };
            if !dav1d.is_null() {
                found = dav1d;
            }
        }
        if !decoder.try_open(found, false) {
            return Err(format!("Não foi possível abrir o decoder {}.", quality::codec_label(codec)));
        }
        Ok(decoder)
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub fn hardware(&self) -> bool {
        self.hardware
    }

    pub fn shares_presenter_device(&self) -> bool {
        self.hardware && !self.shared_device.is_null()
    }

    pub fn description(&self) -> String {
        format!("{} · {}", quality::codec_label(self.codec), if self.hardware { "D3D11VA (GPU)" } else { "software" })
    }

    fn try_open(&mut self, decoder: Ptr, hardware: bool) -> bool {
        if decoder.is_null() {
            return false;
        }
        let api = self.api;
        use off::codec_context as c;
        unsafe {
            self.context = (api.avcodec_alloc_context3)(decoder);
            let ctx = self.context;
            let flags: c_int = sys::get(ctx, c::FLAGS);
            sys::set(ctx, c::FLAGS, flags | sys::AV_CODEC_FLAG_LOW_DELAY);
            let flags2: c_int = sys::get(ctx, c::FLAGS2);
            sys::set(ctx, c::FLAGS2, flags2 | sys::AV_CODEC_FLAG2_FAST);
            if hardware {
                let device = if self.shared_device.is_null() {
                    let mut device: Ptr = null_mut();
                    if (api.av_hwdevice_ctx_create)(&mut device, sys::AV_HWDEVICE_TYPE_D3D11VA, null(), null_mut(), 0) < 0 { None } else { Some(device) }
                } else {
                    wrap_d3d11_device(api, self.shared_device).ok()
                };
                let Some(device) = device else {
                    self.free();
                    return false;
                };
                self.hw_device = device;
                sys::set(ctx, c::HW_DEVICE_CTX, (api.av_buffer_ref)(device));
                sys::set(ctx, c::GET_FORMAT, Some(choose_format as GetFormat));
                sys::set(ctx, c::THREAD_COUNT, 1 as c_int);
            } else {
                let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) as c_int;
                sys::set(ctx, c::THREAD_COUNT, threads);
                sys::set(ctx, c::THREAD_TYPE, sys::FF_THREAD_SLICE);
            }
            if (api.avcodec_open2)(ctx, decoder, null_mut()) < 0 {
                self.free();
                return false;
            }
            self.hardware = hardware;
            self.packet = (api.av_packet_alloc)();
            self.frame = (api.av_frame_alloc)();
            self.transfer = (api.av_frame_alloc)();
        }
        log::info(&format!("Decoder aberto: {}", self.description()));
        true
    }

    /// Decodifica um quadro completo. Os quadros na GPU vão para `gpu` (se houver e se aceitar); os demais são
    /// convertidos para BGRA.
    pub fn decode(&mut self, data: &[u8], timestamp_us: i64, mut gpu: Option<GpuFrameHandler>) -> DecodeOutcome {
        let api = self.api;
        let mut outcome = DecodeOutcome::None;
        unsafe {
            sys::set(self.packet, off::packet::DATA, data.as_ptr());
            sys::set(self.packet, off::packet::SIZE, data.len() as c_int);
            sys::set(self.packet, off::packet::PTS, timestamp_us);
            let sent = (api.avcodec_send_packet)(self.context, self.packet);
            sys::set(self.packet, off::packet::DATA, null::<u8>());
            sys::set(self.packet, off::packet::SIZE, 0 as c_int);
            if sent < 0 && sent != sys::AVERROR_EAGAIN {
                log::debug(&format!("send_packet: {}", crate::error_text(api, sent)));
                return DecodeOutcome::None;
            }
            loop {
                let received = (api.avcodec_receive_frame)(self.context, self.frame);
                if received == sys::AVERROR_EAGAIN || received == sys::AVERROR_EOF {
                    break;
                }
                if received < 0 {
                    log::debug(&format!("receive_frame: {}", crate::error_text(api, received)));
                    break;
                }
                let format: c_int = sys::get(self.frame, off::frame::FORMAT);
                let on_gpu = format == sys::AV_PIX_FMT_D3D11
                    && gpu.as_mut().is_some_and(|handler| {
                        let texture: Ptr = sys::get(self.frame, off::frame::DATA);
                        let slice: usize = sys::get(self.frame, off::frame::DATA + 8);
                        handler(texture, slice as i32, sys::get(self.frame, off::frame::WIDTH), sys::get(self.frame, off::frame::HEIGHT))
                    });
                if on_gpu {
                    outcome = DecodeOutcome::Gpu;
                } else if let Some(converted) = self.convert(timestamp_us) {
                    outcome = DecodeOutcome::Cpu(converted);
                }
                (api.av_frame_unref)(self.frame);
            }
        }
        outcome
    }

    unsafe fn convert(&mut self, timestamp_us: i64) -> Option<SharedFrame> {
        let api = self.api;
        unsafe {
            let mut source = self.frame;
            let format: c_int = sys::get(source, off::frame::FORMAT);
            if format == sys::AV_PIX_FMT_D3D11 {
                (api.av_frame_unref)(self.transfer);
                if (api.av_hwframe_transfer_data)(self.transfer, self.frame, 0) < 0 {
                    return None;
                }
                source = self.transfer;
            }
            let width: c_int = sys::get(source, off::frame::WIDTH);
            let height: c_int = sys::get(source, off::frame::HEIGHT);
            let format: c_int = sys::get(source, off::frame::FORMAT);
            if self.scaler.is_null() || self.scaler_key != (width, height, format) {
                (api.sws_freeContext)(self.scaler);
                self.scaler = (api.sws_getContext)(width, height, format, width, height, sys::AV_PIX_FMT_BGRA, sys::SWS_POINT, null_mut(), null_mut(), null());
                if self.scaler.is_null() {
                    return None;
                }
                let raw = (api.sws_getCoefficients)(sys::SWS_CS_ITU709);
                let coefficients: [c_int; 4] = [*raw, *raw.add(1), *raw.add(2), *raw.add(3)];
                (api.sws_setColorspaceDetails)(self.scaler, coefficients.as_ptr(), 0, coefficients.as_ptr(), 1, 0, 1 << 16, 1 << 16);
                self.scaler_key = (width, height, format);
            }
            let stride = width * 4;
            self.buffer_index = (self.buffer_index + 1) % self.buffers.len();
            let slot = &mut self.buffers[self.buffer_index];
            let fits = slot.as_ref().is_some_and(|b| {
                let b = b.lock().unwrap_or_else(|e| e.into_inner());
                b.width == width && b.height == height
            });
            if !fits {
                *slot = Some(Arc::new(Mutex::new(DecodedFrame {
                    width,
                    height,
                    stride,
                    pixels: vec![0; (stride.max(0) as usize) * (height.max(0) as usize)],
                    timestamp_us: 0,
                })));
            }
            let shared = slot.clone()?;
            {
                // A trava evita que a tela copie um buffer enquanto ele é reescrito.
                let mut buffer = shared.lock().unwrap_or_else(|e| e.into_inner());
                let planes: [*mut u8; 4] = [buffer.pixels.as_mut_ptr(), null_mut(), null_mut(), null_mut()];
                let strides: [c_int; 4] = [stride, 0, 0, 0];
                (api.sws_scale)(
                    self.scaler,
                    sys::field(source, off::frame::DATA) as *const *const u8,
                    sys::field(source, off::frame::LINESIZE) as *const c_int,
                    0,
                    height,
                    planes.as_ptr(),
                    strides.as_ptr(),
                );
                buffer.timestamp_us = timestamp_us;
            }
            Some(shared)
        }
    }

    fn free(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.api.avcodec_free_context)(&mut self.context);
            }
            if !self.hw_device.is_null() {
                (self.api.av_buffer_unref)(&mut self.hw_device);
            }
        }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.free();
        unsafe {
            (self.api.av_packet_free)(&mut self.packet);
            (self.api.av_frame_free)(&mut self.frame);
            (self.api.av_frame_free)(&mut self.transfer);
            if !self.scaler.is_null() {
                (self.api.sws_freeContext)(self.scaler);
            }
        }
    }
}

/// Os formatos de vídeo que este PC decodifica, do melhor para o mais simples (o `HardwareDetector.SupportedDecoders` do
/// C#). O AV1 só entra com um decoder de verdade na placa de vídeo. Abre cada decoder uma vez: chame fora da thread da tela.
pub fn supported_decoders() -> Vec<VideoCodec> {
    static FOUND: std::sync::OnceLock<Vec<VideoCodec>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            [VideoCodec::Av1, VideoCodec::Hevc, VideoCodec::H264]
                .into_iter()
                .filter(|&codec| VideoDecoder::new(codec, null_mut()).is_ok_and(|decoder| codec != VideoCodec::Av1 || decoder.hardware()))
                .collect()
        })
        .clone()
}
