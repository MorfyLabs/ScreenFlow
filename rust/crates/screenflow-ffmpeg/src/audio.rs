//! Opus pelo FFmpeg (libopus) e a reamostragem (swresample), como em `AudioPipeline.cs` e `VoiceMedia.cs`: um quadro
//! entra, um pacote sai, sem fila.

use crate::sys::{self, AVChannelLayout, AVRational, Api, Ptr, off};
use crate::{c_string, check, ensure_loaded};
use screenflow_media::audio::{self as media_audio, AudioProfile};
use screenflow_room::log;
use std::ffi::c_int;
use std::ptr::null_mut;

/// O formato da voz da rede: 48 kHz, mono, quadros de 20 ms (`VoiceFormat`).
pub mod voice_format {
    pub const SAMPLE_RATE: i32 = 48_000;
    pub const FRAME_MS: i32 = 20;
    pub const FRAME_SAMPLES: i32 = SAMPLE_RATE * FRAME_MS / 1000;
    pub const BITRATE_KBPS: i32 = 32;
}

/// Um encoder Opus (libopus) de amostras float intercaladas.
pub struct OpusEncoder {
    api: &'static Api,
    context: Ptr,
    frame: Ptr,
    packet: Ptr,
    pts: i64,
    channels: i32,
    frame_samples: i32,
}

unsafe impl Send for OpusEncoder {}

impl OpusEncoder {
    /// O Opus da transmissão (tela, câmera e festa de música): 48 kHz estéreo, com o perfil escolhido.
    pub fn for_stream(profile: &AudioProfile) -> Result<OpusEncoder, String> {
        let vbr = if profile.music { "constrained" } else { "off" };
        let options = [("application", profile.opus_application().to_string()), ("frame_duration", profile.frame_ms.to_string()), ("vbr", vbr.into())];
        Self::open(media_audio::SAMPLE_RATE, media_audio::CHANNELS, profile.bitrate_kbps, &options, profile.frame_samples(), false, "audio", "libopus")
    }

    /// O Opus da voz: 48 kHz mono, 20 ms. `packet_loss_percent`: a perda que o Opus espera (0 numa mensagem gravada);
    /// `application`: "voip" para fala, "audio" para música e efeitos.
    pub fn for_voice(bitrate_kbps: i32, packet_loss_percent: i32, application: &str) -> Result<OpusEncoder, String> {
        let options = [
            ("application", application.to_string()),
            ("frame_duration", voice_format::FRAME_MS.to_string()),
            ("vbr", "on".into()),
            ("packet_loss", packet_loss_percent.clamp(0, 100).to_string()),
        ];
        // A voz usa sempre quadros de 20 ms, mesmo que o libopus diga outro tamanho.
        Self::open(voice_format::SAMPLE_RATE, 1, bitrate_kbps, &options, voice_format::FRAME_SAMPLES, true, "voz", "libopus voz")
    }

    #[allow(clippy::too_many_arguments)]
    fn open(
        sample_rate: i32,
        channels: i32,
        bitrate_kbps: i32,
        options: &[(&str, String)],
        fallback_frame_samples: i32,
        fixed_frame: bool,
        what: &str,
        open_name: &str,
    ) -> Result<OpusEncoder, String> {
        let api = ensure_loaded()?;
        unsafe {
            let codec = (api.avcodec_find_encoder_by_name)(c_string("libopus").as_ptr());
            if codec.is_null() {
                return Err("Encoder Opus (libopus) não está nesta build do FFmpeg.".into());
            }
            let context = (api.avcodec_alloc_context3)(codec);
            let mut encoder = OpusEncoder { api, context, frame: null_mut(), packet: null_mut(), pts: 0, channels, frame_samples: 0 };
            use off::codec_context as c;
            sys::set(context, c::SAMPLE_RATE, sample_rate);
            sys::set(context, c::SAMPLE_FMT, sys::AV_SAMPLE_FMT_FLT);
            sys::set(context, c::BIT_RATE, bitrate_kbps as i64 * 1000);
            sys::set(context, c::TIME_BASE, AVRational { num: 1, den: sample_rate });
            (api.av_channel_layout_default)(sys::field(context, c::CH_LAYOUT) as *mut AVChannelLayout, channels);
            let private: Ptr = sys::get(context, c::PRIV_DATA);
            for (key, value) in options {
                if (api.av_opt_set)(private, c_string(key).as_ptr(), c_string(value).as_ptr(), 0) < 0 {
                    log::debug(&format!("libopus ({what}) não aceitou {key}={value}"));
                }
            }
            check(api, (api.avcodec_open2)(context, codec, null_mut()), &format!("avcodec_open2({open_name})"))?;
            let reported: c_int = sys::get(context, c::FRAME_SIZE);
            encoder.frame_samples = if reported > 0 && !fixed_frame { reported } else { fallback_frame_samples };
            let frame = (api.av_frame_alloc)();
            encoder.frame = frame;
            use off::frame as f;
            sys::set(frame, f::NB_SAMPLES, encoder.frame_samples);
            sys::set(frame, f::FORMAT, sys::AV_SAMPLE_FMT_FLT);
            sys::set(frame, f::SAMPLE_RATE, sample_rate);
            (api.av_channel_layout_default)(sys::field(frame, f::CH_LAYOUT) as *mut AVChannelLayout, channels);
            check(api, (api.av_frame_get_buffer)(frame, 0), &format!("av_frame_get_buffer({what})"))?;
            encoder.packet = (api.av_packet_alloc)();
            Ok(encoder)
        }
    }

    /// Amostras (por canal) de cada quadro.
    pub fn frame_samples(&self) -> i32 {
        self.frame_samples
    }

    /// Codifica exatamente [`Self::frame_samples`] amostras por canal, intercaladas. `None` com menos que isso ou se o
    /// encoder não devolveu pacote.
    pub fn encode(&mut self, interleaved: &[f32]) -> Option<Vec<u8>> {
        let count = (self.frame_samples * self.channels) as usize;
        if interleaved.len() < count {
            return None;
        }
        let api = self.api;
        unsafe {
            (api.av_frame_make_writable)(self.frame);
            let data: *mut f32 = sys::get(self.frame, off::frame::DATA);
            std::ptr::copy_nonoverlapping(interleaved.as_ptr(), data, count);
            sys::set(self.frame, off::frame::PTS, self.pts);
            self.pts += self.frame_samples as i64;
            if (api.avcodec_send_frame)(self.context, self.frame) < 0 {
                return None;
            }
            let mut result = None;
            while (api.avcodec_receive_packet)(self.context, self.packet) >= 0 {
                result = Some(packet_bytes(self.packet));
                (api.av_packet_unref)(self.packet);
            }
            result
        }
    }
}

impl Drop for OpusEncoder {
    fn drop(&mut self) {
        unsafe {
            (self.api.avcodec_free_context)(&mut self.context);
            (self.api.av_frame_free)(&mut self.frame);
            (self.api.av_packet_free)(&mut self.packet);
        }
    }
}

/// Os bytes de um pacote.
///
/// # Safety
/// `packet` é um `AVPacket*` válido.
pub(crate) unsafe fn packet_bytes(packet: Ptr) -> Vec<u8> {
    unsafe {
        let data: *const u8 = sys::get(packet, off::packet::DATA);
        let size: c_int = sys::get(packet, off::packet::SIZE);
        if data.is_null() || size <= 0 { Vec::new() } else { std::slice::from_raw_parts(data, size as usize).to_vec() }
    }
}

/// Um decoder Opus. Entrega estéreo intercalado.
pub struct OpusDecoder {
    api: &'static Api,
    context: Ptr,
    packet: Ptr,
    frame: Ptr,
}

unsafe impl Send for OpusDecoder {}

impl OpusDecoder {
    /// `channels`: 2 na transmissão, 1 na voz.
    pub fn new(channels: i32, open_name: &str) -> Result<OpusDecoder, String> {
        let api = ensure_loaded()?;
        unsafe {
            let codec = (api.avcodec_find_decoder)(sys::AV_CODEC_ID_OPUS);
            if codec.is_null() {
                return Err("Decoder Opus não está nesta build do FFmpeg.".into());
            }
            let context = (api.avcodec_alloc_context3)(codec);
            let mut decoder = OpusDecoder { api, context, packet: null_mut(), frame: null_mut() };
            sys::set(context, off::codec_context::SAMPLE_RATE, media_audio::SAMPLE_RATE);
            (api.av_channel_layout_default)(sys::field(context, off::codec_context::CH_LAYOUT) as *mut AVChannelLayout, channels);
            check(api, (api.avcodec_open2)(context, codec, null_mut()), &format!("avcodec_open2({open_name})"))?;
            decoder.packet = (api.av_packet_alloc)();
            decoder.frame = (api.av_frame_alloc)();
            Ok(decoder)
        }
    }

    /// Esquece o estado do Opus (o áudio recomeçou do zero do outro lado).
    pub fn reset(&mut self) {
        unsafe { (self.api.avcodec_flush_buffers)(self.context) };
    }

    /// Decodifica um pacote e chama `each` com cada quadro: (amostras, canais, planar, plano 0, plano 1).
    fn decode_with(&mut self, data: &[u8], mut each: impl FnMut(usize, usize, bool, *const f32, *const f32)) {
        if data.is_empty() {
            return;
        }
        let api = self.api;
        unsafe {
            sys::set(self.packet, off::packet::DATA, data.as_ptr());
            sys::set(self.packet, off::packet::SIZE, data.len() as c_int);
            let sent = (api.avcodec_send_packet)(self.context, self.packet);
            sys::set(self.packet, off::packet::DATA, std::ptr::null::<u8>());
            sys::set(self.packet, off::packet::SIZE, 0 as c_int);
            if sent < 0 {
                return;
            }
            while (api.avcodec_receive_frame)(self.context, self.frame) >= 0 {
                let samples: c_int = sys::get(self.frame, off::frame::NB_SAMPLES);
                let layout: AVChannelLayout = sys::get(self.frame, off::frame::CH_LAYOUT);
                let format: c_int = sys::get(self.frame, off::frame::FORMAT);
                let data0: *const f32 = sys::get(self.frame, off::frame::DATA);
                let data1: *const f32 = sys::get(self.frame, off::frame::DATA + 8);
                each(samples.max(0) as usize, layout.nb_channels.max(1) as usize, format == sys::AV_SAMPLE_FMT_FLTP, data0, data1);
                (api.av_frame_unref)(self.frame);
            }
        }
    }

    /// O áudio da transmissão: estéreo intercalado (o mono vai igual nos dois lados), como o `AudioPipeline`.
    pub fn decode_stereo(&mut self, data: &[u8]) -> Vec<f32> {
        let mut output = Vec::new();
        self.decode_with(data, |samples, channels, planar, left, right| unsafe {
            let right = if planar && channels > 1 { right } else { left };
            for i in 0..samples {
                if planar {
                    output.push(*left.add(i));
                    output.push(*right.add(i));
                } else {
                    output.push(*left.add(i * channels));
                    output.push(*left.add(i * channels + usize::from(channels > 1)));
                }
            }
        });
        output
    }

    /// A voz: o primeiro canal, repetido nos dois lados (estéreo intercalado), como o `VoiceDecoder`.
    pub fn decode_voice(&mut self, data: &[u8]) -> Vec<f32> {
        let mut output = Vec::new();
        self.decode_with(data, |samples, channels, planar, data0, _| unsafe {
            for i in 0..samples {
                let value = if planar { *data0.add(i) } else { *data0.add(i * channels) };
                output.push(value);
                output.push(value);
            }
        });
        output
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        unsafe {
            (self.api.avcodec_free_context)(&mut self.context);
            (self.api.av_packet_free)(&mut self.packet);
            (self.api.av_frame_free)(&mut self.frame);
        }
    }
}

/// O formato das amostras que chegam do Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    S16,
    S32,
    F32,
}

impl SampleFormat {
    fn av(self) -> c_int {
        match self {
            SampleFormat::S16 => sys::AV_SAMPLE_FMT_S16,
            SampleFormat::S32 => 2,
            SampleFormat::F32 => sys::AV_SAMPLE_FMT_FLT,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::S16 => 2,
            SampleFormat::S32 | SampleFormat::F32 => 4,
        }
    }
}

/// Converte o áudio do dispositivo (qualquer taxa, canais e formato) para float intercalado na taxa e nos canais de
/// saída (swresample).
pub struct Resampler {
    api: &'static Api,
    context: Ptr,
    source_rate: i32,
    source_channels: i32,
    source_format: SampleFormat,
    target_rate: i32,
    target_channels: i32,
}

unsafe impl Send for Resampler {}

impl Resampler {
    pub fn new(source_rate: i32, source_channels: i32, source_format: SampleFormat, target_rate: i32, target_channels: i32) -> Result<Resampler, String> {
        let api = ensure_loaded()?;
        unsafe {
            let mut input = AVChannelLayout::default();
            let mut output = AVChannelLayout::default();
            (api.av_channel_layout_default)(&mut input, source_channels);
            (api.av_channel_layout_default)(&mut output, target_channels);
            let mut context: Ptr = null_mut();
            let created = (api.swr_alloc_set_opts2)(
                &mut context,
                &output,
                sys::AV_SAMPLE_FMT_FLT,
                target_rate,
                &input,
                source_format.av(),
                source_rate,
                0,
                null_mut(),
            );
            let initialized = if created < 0 { created } else { (api.swr_init)(context) };
            (api.av_channel_layout_uninit)(&mut input);
            (api.av_channel_layout_uninit)(&mut output);
            if created < 0 {
                (api.swr_free)(&mut context);
                check(api, created, "swr_alloc_set_opts2")?;
            }
            if initialized < 0 {
                (api.swr_free)(&mut context);
                check(api, initialized, "swr_init")?;
            }
            Ok(Resampler { api, context, source_rate, source_channels, source_format, target_rate, target_channels })
        }
    }

    /// Converte os quadros inteiros de `input` (bytes no formato de origem). Devolve as amostras intercaladas.
    pub fn convert(&mut self, input: &[u8]) -> Vec<f32> {
        let frame_bytes = self.source_format.bytes() * self.source_channels.max(1) as usize;
        let frames = (input.len() / frame_bytes) as i64;
        if frames <= 0 {
            return Vec::new();
        }
        let api = self.api;
        unsafe {
            let delay = (api.swr_get_delay)(self.context, self.source_rate as i64);
            let max_out = (api.av_rescale_rnd)(delay + frames, self.target_rate as i64, self.source_rate as i64, sys::AV_ROUND_UP) as usize;
            let mut output = vec![0f32; max_out * self.target_channels as usize];
            let out_ptr = output.as_mut_ptr() as *mut u8;
            let in_ptr = input.as_ptr();
            let produced = (api.swr_convert)(self.context, &out_ptr, max_out as c_int, &in_ptr, frames as c_int);
            output.truncate(produced.max(0) as usize * self.target_channels as usize);
            output
        }
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        unsafe { (self.api.swr_free)(&mut self.context) };
    }
}
