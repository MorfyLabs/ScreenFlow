//! (1.5.0) WebP estático (ou um quadro separado de um animado) pelo FFmpeg, para BGRA (`WebPImage.Decode` de
//! `StickerMedia.cs`). Os quadros do animado são separados e montados em `screenflow_media`.

use crate::sys::{self, Ptr, off};
use crate::ensure_loaded;
use screenflow_media::sticker_pixels::BgraFrame;
use std::ffi::c_int;
use std::ptr::{null, null_mut};

/// A maior tela de WebP que abrimos (uma figurinha nunca precisa mais que isso).
pub const MAX_CANVAS_PIXELS: i64 = 2048 * 2048;

/// Abre um WebP estático inteiro. `None` se não abrir.
pub fn decode_webp(file: &[u8]) -> Option<BgraFrame> {
    let api = ensure_loaded().ok()?;
    unsafe {
        let codec = (api.avcodec_find_decoder)(sys::AV_CODEC_ID_WEBP);
        if codec.is_null() {
            return None;
        }
        let mut context = (api.avcodec_alloc_context3)(codec);
        let mut packet = (api.av_packet_alloc)();
        let mut frame = (api.av_frame_alloc)();
        let mut scaler: Ptr = null_mut();
        let result = (|| {
            sys::set(context, off::codec_context::THREAD_COUNT, 1 as c_int);
            if (api.avcodec_open2)(context, codec, null_mut()) < 0 {
                return None;
            }
            sys::set(packet, off::packet::DATA, file.as_ptr());
            sys::set(packet, off::packet::SIZE, file.len() as c_int);
            let sent = (api.avcodec_send_packet)(context, packet);
            sys::set(packet, off::packet::DATA, null::<u8>());
            sys::set(packet, off::packet::SIZE, 0 as c_int);
            if sent < 0 {
                return None;
            }
            (api.avcodec_send_packet)(context, null_mut());
            if (api.avcodec_receive_frame)(context, frame) < 0 {
                return None;
            }
            let width: c_int = sys::get(frame, off::frame::WIDTH);
            let height: c_int = sys::get(frame, off::frame::HEIGHT);
            if width <= 0 || height <= 0 || width as i64 * height as i64 > MAX_CANVAS_PIXELS {
                return None;
            }
            let format: c_int = sys::get(frame, off::frame::FORMAT);
            scaler = (api.sws_getContext)(width, height, format, width, height, sys::AV_PIX_FMT_BGRA, sys::SWS_BICUBIC, null_mut(), null_mut(), null());
            if scaler.is_null() {
                return None;
            }
            let mut result = BgraFrame::new(width, height, 0)?;
            let planes: [*mut u8; 4] = [result.pixels.as_mut_ptr(), null_mut(), null_mut(), null_mut()];
            let strides: [c_int; 4] = [width * 4, 0, 0, 0];
            (api.sws_scale)(
                scaler,
                sys::field(frame, off::frame::DATA) as *const *const u8,
                sys::field(frame, off::frame::LINESIZE) as *const c_int,
                0,
                height,
                planes.as_ptr(),
                strides.as_ptr(),
            );
            // Sem canal de transparência na origem, o swscale deixa o alfa em 255.
            Some(result)
        })();
        if !scaler.is_null() {
            (api.sws_freeContext)(scaler);
        }
        (api.av_frame_free)(&mut frame);
        (api.av_packet_free)(&mut packet);
        (api.avcodec_free_context)(&mut context);
        result
    }
}
