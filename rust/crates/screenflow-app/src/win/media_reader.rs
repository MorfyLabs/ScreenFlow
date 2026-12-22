//! Vídeo e som de um arquivo, pelo Media Foundation do Windows (`StickerMedia.cs`): os quadros e o som de um trecho, para
//! virar figurinha.

use crate::sticker_source::{Cut, MediaReader, Stop, VideoInfo};
use screenflow_ffmpeg::audio::Resampler;
use screenflow_ffmpeg::audio::SampleFormat;
use screenflow_media::sticker::MIN_DELAY_MS;
use screenflow_media::sticker_pixels::{self as pixels, BgraFrame};
use screenflow_media::voice_note::SAMPLE_RATE;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, HSTRING, Result};

const MAX_SOURCE_PIXELS: i64 = 4096 * 4096;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
const END: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;

pub const READER: MediaReader = MediaReader {
    probe: |path| {
        with_media(|| unsafe {
            let reader = open_video(path)?;
            let (width, height, _) = configure_video(&reader)?;
            Ok(VideoInfo { duration_ms: duration(&reader), width, height, has_audio: reader.GetNativeMediaType(AUDIO, 0).is_ok() })
        })
    },
    frames: |path, cut, stop| with_media(|| unsafe { frames(path, cut, stop) }),
    sound_ms: |path| {
        with_media(|| unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
            configure_audio(&reader)?;
            Ok(duration(&reader))
        })
    },
    sound: |path, start_ms, ms, stop| {
        let (rate, channels, raw) = with_media(|| unsafe { sound(path, start_ms, ms, stop) })?;
        let mut resampler = Resampler::new(rate, channels, SampleFormat::F32, SAMPLE_RATE, 1)?;
        let mut samples = resampler.convert(&raw);
        samples.truncate((ms as i64 * SAMPLE_RATE as i64 / 1000) as usize);
        Ok(samples)
    },
};

/// Liga o COM e o Media Foundation nesta thread enquanto `work` roda.
fn with_media<T>(work: impl FnOnce() -> Result<T>) -> std::result::Result<T, String> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = MFStartup(MF_VERSION, MFSTARTUP_LITE).and_then(|()| {
            let result = work();
            let _ = MFShutdown();
            result
        });
        if com {
            CoUninitialize();
        }
        result.map_err(|error| error.to_string())
    }
}

unsafe fn open_video(path: &Path) -> Result<IMFSourceReader> {
    unsafe {
        let path = HSTRING::from(path.as_os_str());
        let open = |key: &GUID| {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            if let Some(attributes) = &attributes {
                attributes.SetUINT32(key, 1)?;
            }
            MFCreateSourceReaderFromURL(&path, attributes.as_ref())
        };
        // Sem o processamento avançado (Windows antigo ou sem o conversor), o simples também entrega RGB32.
        open(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING).or_else(|_| open(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING))
    }
}

/// Pede RGB32. Devolve a largura, a altura e o passo de uma linha (negativo: de baixo para cima).
unsafe fn configure_video(reader: &IMFSourceReader) -> Result<(i32, i32, i32)> {
    unsafe {
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
        let current = reader.GetCurrentMediaType(VIDEO)?;
        let size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (width, height) = ((size >> 32) as i32, size as u32 as i32);
        if width <= 0 || height <= 0 || width as i64 * height as i64 > MAX_SOURCE_PIXELS {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        let stride = current.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(0, |value| value as i32);
        Ok((width, height, if stride == 0 { width * 4 } else { stride }))
    }
}

unsafe fn configure_audio(reader: &IMFSourceReader) -> Result<(i32, i32)> {
    unsafe {
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(AUDIO, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        reader.SetCurrentMediaType(AUDIO, None, &wanted)?;
        let current = reader.GetCurrentMediaType(AUDIO)?;
        Ok((current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? as i32, current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as i32))
    }
}

unsafe fn duration(reader: &IMFSourceReader) -> i32 {
    let value = unsafe { reader.GetPresentationAttribute(SOURCE, &MF_PD_DURATION) };
    let ticks = value.ok().and_then(|value| u64::try_from(&value).ok()).unwrap_or(0);
    (ticks / 10_000).min(i32::MAX as u64) as i32
}

unsafe fn seek(reader: &IMFSourceReader, start_ms: i32) -> Result<()> {
    if start_ms <= 0 {
        return Ok(());
    }
    let position = PROPVARIANT::from(start_ms as i64 * 10_000);
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position) }
}

/// A próxima amostra e a hora dela. Nada: acabou.
unsafe fn next(reader: &IMFSourceReader, stream: u32) -> Result<Option<(i64, IMFSample)>> {
    loop {
        let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
        unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
        if let Some(sample) = sample {
            return Ok(Some((time, sample)));
        }
        if flags & END != 0 {
            return Ok(None);
        }
    }
}

/// Os bytes de uma amostra, enquanto `use_them` roda.
unsafe fn bytes<T>(sample: &IMFSample, use_them: impl FnOnce(&[u8]) -> T) -> Result<T> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let result = use_them(if data.is_null() { &[] } else { std::slice::from_raw_parts(data, length as usize) });
        buffer.Unlock()?;
        Ok(result)
    }
}

unsafe fn frames(path: &Path, cut: Cut, stop: Stop) -> Result<Vec<BgraFrame>> {
    unsafe {
        let reader = open_video(path)?;
        let (width, height, stride) = configure_video(&reader)?;
        let total = duration(&reader) as i64 * 10_000;
        seek(&reader, cut.start_ms)?;
        let (out_w, out_h) = pixels::fit(width as f64, height as f64, cut.max_side.min(width.max(height)));
        let step = (10_000_000.0 / cut.fps.clamp(1.0, 30.0)) as i64;
        let start = cut.start_ms as i64 * 10_000;
        let end = start + cut.duration_ms.max(1) as i64 * 10_000;
        let (mut wanted, mut last) = (start, -1i64);
        let mut result: Vec<BgraFrame> = Vec::new();
        while let Some((time, sample)) = next(&reader, VIDEO)? {
            if stop() || (time >= end && !result.is_empty()) {
                break;
            }
            if time + step / 2 < wanted {
                continue;
            }
            let Some(frame) = bytes(&sample, |data| copy(data, width, height, stride))? else { continue };
            let mut frame = if (out_w, out_h) == (width, height) { frame } else { pixels::resample(&frame, 0.0, 0.0, width as f64, height as f64, out_w, out_h).unwrap_or(frame) };
            let at = time.max(start);
            if let Some(previous) = result.last_mut() {
                previous.delay_ms = (((at - last) / 10_000) as i32).max(MIN_DELAY_MS);
            }
            frame.delay_ms = (step / 10_000) as i32;
            result.push(frame);
            last = at;
            wanted = (wanted + step).max(time + step / 2);
        }
        if let Some(frame) = result.last_mut() {
            // O último fica até o fim do trecho (ou o tempo de um quadro).
            let rest = (end.min(total.max(last + step)) - last) / 10_000;
            frame.delay_ms = (rest as i32).min((step / 10_000) as i32).max(MIN_DELAY_MS);
        }
        Ok(result)
    }
}

fn copy(data: &[u8], width: i32, height: i32, stride: i32) -> Option<BgraFrame> {
    let (row, pitch, height_px) = (width as usize * 4, stride.unsigned_abs() as usize, height as usize);
    if pitch < row || data.len() < pitch * (height_px - 1) + row {
        return None;
    }
    let mut result = Vec::with_capacity(row * height_px);
    for y in 0..height_px {
        let from = if stride > 0 { y } else { height_px - 1 - y } * pitch;
        result.extend_from_slice(&data[from..from + row]);
    }
    // RGB32 não tem transparência: o quarto byte vem com lixo.
    result.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
    BgraFrame::with_pixels(width, height, result, 0)
}

/// O som do trecho como o arquivo entrega (32 bits por amostra): a taxa, os canais e os bytes.
unsafe fn sound(path: &Path, start_ms: i32, ms: i32, stop: Stop) -> Result<(i32, i32, Vec<u8>)> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        let (rate, channels) = configure_audio(&reader)?;
        seek(&reader, start_ms)?;
        let block = channels as usize * 4;
        let mut skip: Option<usize> = None;
        // Um pouco a mais: a troca de taxa segura as últimas amostras.
        let wanted = (ms as i64 + 100) as usize * rate as usize / 1000 * block;
        let mut result = Vec::new();
        while result.len() < wanted && !stop() {
            let Some((time, sample)) = next(&reader, AUDIO)? else { break };
            // O arquivo pode voltar um pouco antes do ponto pedido.
            let left = skip.get_or_insert_with(|| ((start_ms as i64 * 10_000 - time).max(0) as f64 / 10_000_000.0 * rate as f64) as usize * block);
            bytes(&sample, |data| {
                let cut = (*left).min(data.len());
                *left -= cut;
                result.extend_from_slice(&data[cut..]);
            })?;
        }
        Ok((rate, channels, result))
    }
}
