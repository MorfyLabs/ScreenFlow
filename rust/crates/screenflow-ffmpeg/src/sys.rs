//! A parte do FFmpeg 7.1 que o ScreenFlow usa, carregada em tempo de execução (como o `DynamicallyLoadedBindings` do
//! FFmpeg.AutoGen na versão em C#). Os deslocamentos dos campos foram tirados dos headers oficiais da tag `n7.1` com
//! `offsetof` e valem para o Windows x64 e o Linux x86_64 (nenhum dos campos usados é `long`, o único tipo que muda de
//! tamanho entre os dois).

#![allow(non_camel_case_types)]

use libloading::Library;
use std::ffi::{c_char, c_int, c_void};
use std::path::Path;

pub type Ptr = *mut c_void;
pub type LogCallback = unsafe extern "C" fn(Ptr, c_int, *const c_char, Ptr);
pub type GetFormat = unsafe extern "C" fn(Ptr, *const c_int) -> c_int;

/// `AVChannelLayout` (24 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AVChannelLayout {
    pub order: c_int,
    pub nb_channels: c_int,
    pub mask: u64,
    pub opaque: Ptr2,
}

/// Um ponteiro que pode ser zero e é `Default`.
#[repr(transparent)]
#[derive(Clone, Copy, Debug)]
pub struct Ptr2(pub Ptr);

impl Default for Ptr2 {
    fn default() -> Self {
        Ptr2(std::ptr::null_mut())
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AVRational {
    pub num: c_int,
    pub den: c_int,
}

/// Deslocamentos (bytes) dos campos usados, conferidos com `offsetof` nos headers da 7.1.
pub mod off {
    pub mod codec_context {
        pub const PRIV_DATA: usize = 32;
        pub const BIT_RATE: usize = 56;
        pub const FLAGS: usize = 64;
        pub const FLAGS2: usize = 68;
        pub const TIME_BASE: usize = 84;
        pub const FRAMERATE: usize = 100;
        pub const WIDTH: usize = 116;
        pub const HEIGHT: usize = 120;
        pub const PIX_FMT: usize = 140;
        pub const COLOR_PRIMARIES: usize = 148;
        pub const COLOR_TRC: usize = 152;
        pub const COLORSPACE: usize = 156;
        pub const COLOR_RANGE: usize = 160;
        pub const GET_FORMAT: usize = 192;
        pub const MAX_B_FRAMES: usize = 200;
        pub const GOP_SIZE: usize = 332;
        pub const SAMPLE_RATE: usize = 344;
        pub const SAMPLE_FMT: usize = 348;
        pub const CH_LAYOUT: usize = 352;
        pub const FRAME_SIZE: usize = 376;
        pub const RC_BUFFER_SIZE: usize = 448;
        pub const RC_MAX_RATE: usize = 464;
        pub const HW_FRAMES_CTX: usize = 552;
        pub const HW_DEVICE_CTX: usize = 560;
        pub const THREAD_COUNT: usize = 656;
        pub const THREAD_TYPE: usize = 660;
    }
    pub mod frame {
        pub const DATA: usize = 0;
        pub const LINESIZE: usize = 64;
        pub const WIDTH: usize = 104;
        pub const HEIGHT: usize = 108;
        pub const NB_SAMPLES: usize = 112;
        pub const FORMAT: usize = 116;
        pub const PICT_TYPE: usize = 124;
        pub const PTS: usize = 136;
        pub const SAMPLE_RATE: usize = 192;
        pub const FLAGS: usize = 292;
        pub const CH_LAYOUT: usize = 408;
    }
    pub mod packet {
        pub const PTS: usize = 8;
        pub const DATA: usize = 24;
        pub const SIZE: usize = 32;
        pub const FLAGS: usize = 40;
    }
    pub mod buffer_ref {
        pub const DATA: usize = 8;
    }
    pub mod hw_device_context {
        pub const HWCTX: usize = 16;
    }
    pub mod hw_frames_context {
        pub const INITIAL_POOL_SIZE: usize = 56;
        pub const FORMAT: usize = 60;
        pub const SW_FORMAT: usize = 64;
        pub const WIDTH: usize = 68;
        pub const HEIGHT: usize = 72;
    }
}

pub const AV_PIX_FMT_NONE: c_int = -1;
pub const AV_PIX_FMT_YUV420P: c_int = 0;
pub const AV_PIX_FMT_NV12: c_int = 23;
pub const AV_PIX_FMT_BGRA: c_int = 28;
pub const AV_PIX_FMT_D3D11: c_int = 171;
pub const AV_SAMPLE_FMT_S16: c_int = 1;
pub const AV_SAMPLE_FMT_FLT: c_int = 3;
pub const AV_SAMPLE_FMT_S16P: c_int = 6;
pub const AV_SAMPLE_FMT_FLTP: c_int = 8;
pub const AV_CODEC_ID_H264: c_int = 27;
pub const AV_CODEC_ID_WEBP: c_int = 171;
pub const AV_CODEC_ID_HEVC: c_int = 173;
pub const AV_CODEC_ID_AV1: c_int = 225;
pub const AV_CODEC_ID_OPUS: c_int = 86076;
pub const AV_HWDEVICE_TYPE_D3D11VA: c_int = 7;
pub const AV_CODEC_FLAG_LOW_DELAY: c_int = 1 << 19;
pub const AV_CODEC_FLAG2_FAST: c_int = 1;
pub const AV_FRAME_FLAG_KEY: c_int = 1 << 1;
pub const AV_PKT_FLAG_KEY: c_int = 1;
pub const FF_THREAD_SLICE: c_int = 2;
pub const SWS_BICUBIC: c_int = 4;
pub const SWS_POINT: c_int = 0x10;
pub const SWS_CS_ITU709: c_int = 1;
pub const AVCOL_PRI_BT709: c_int = 1;
pub const AVCOL_TRC_BT709: c_int = 1;
pub const AVCOL_SPC_BT709: c_int = 1;
pub const AVCOL_RANGE_MPEG: c_int = 1;
pub const AV_PICTURE_TYPE_NONE: c_int = 0;
pub const AV_PICTURE_TYPE_I: c_int = 1;
pub const AV_LOG_ERROR: c_int = 16;
pub const AV_LOG_WARNING: c_int = 24;
pub const AV_ROUND_UP: c_int = 3;
/// `AVERROR(EAGAIN)`: o EAGAIN é 11 no Windows (MSVC) e no Linux.
pub const AVERROR_EAGAIN: c_int = -11;
pub const AVERROR_EOF: c_int = -541_478_725;

/// Lê um campo de uma estrutura do FFmpeg pelo deslocamento.
///
/// # Safety
/// `base` aponta para a estrutura certa, e `T` é o tipo do campo.
pub unsafe fn get<T: Copy>(base: Ptr, offset: usize) -> T {
    unsafe { std::ptr::read_unaligned((base as *const u8).add(offset) as *const T) }
}

/// Escreve um campo de uma estrutura do FFmpeg pelo deslocamento.
///
/// # Safety
/// `base` aponta para a estrutura certa, e `T` é o tipo do campo.
pub unsafe fn set<T>(base: Ptr, offset: usize, value: T) {
    unsafe { std::ptr::write_unaligned((base as *mut u8).add(offset) as *mut T, value) }
}

/// O endereço de um campo (para as funções que recebem o campo por ponteiro, como `ch_layout`).
///
/// # Safety
/// `base` aponta para a estrutura certa.
pub unsafe fn field(base: Ptr, offset: usize) -> Ptr {
    unsafe { (base as *mut u8).add(offset) as Ptr }
}

macro_rules! api {
    ($( $lib:ident { $( fn $name:ident ( $($arg:ty),* ) $(-> $ret:ty)?; )* } )*) => {
        /// As funções do FFmpeg, uma vez carregadas (com os nomes do C).
        #[allow(non_snake_case)]
        pub struct Api {
            $($( pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*)*
            /// O `av_log_default_callback` do avutil, para voltar ao log padrão.
            pub av_log_default_callback: LogCallback,
            _libraries: Vec<Library>,
        }

        impl Api {
            /// Carrega as DLLs (ou `.so`) da pasta, na ordem das dependências.
            pub fn load(folder: &Path) -> Result<Api, String> {
                let avutil = open(folder, "avutil", 59)?;
                let swresample = open(folder, "swresample", 5)?;
                let swscale = open(folder, "swscale", 8)?;
                let avcodec = open(folder, "avcodec", 61)?;
                let library = |name: &str| match name {
                    "avutil" => &avutil,
                    "swresample" => &swresample,
                    "swscale" => &swscale,
                    _ => &avcodec,
                };
                unsafe {
                    Ok(Api {
                        $($( $name: symbol(library(stringify!($lib)), stringify!($name))?, )*)*
                        av_log_default_callback: symbol(&avutil, "av_log_default_callback")?,
                        _libraries: vec![avcodec, swscale, swresample, avutil],
                    })
                }
            }
        }
    };
}

api! {
    avutil {
        fn av_version_info() -> *const c_char;
        fn av_log_set_level(c_int);
        fn av_log_set_callback(Option<LogCallback>);
        fn av_log_format_line(Ptr, c_int, *const c_char, Ptr, *mut c_char, c_int, *mut c_int);
        fn av_strerror(c_int, *mut c_char, usize) -> c_int;
        fn av_frame_alloc() -> Ptr;
        fn av_frame_free(*mut Ptr);
        fn av_frame_unref(Ptr);
        fn av_frame_get_buffer(Ptr, c_int) -> c_int;
        fn av_frame_make_writable(Ptr) -> c_int;
        fn av_buffer_ref(Ptr) -> Ptr;
        fn av_buffer_unref(*mut Ptr);
        fn av_opt_set(Ptr, *const c_char, *const c_char, c_int) -> c_int;
        fn av_opt_get_int(Ptr, *const c_char, c_int, *mut i64) -> c_int;
        fn av_channel_layout_default(*mut AVChannelLayout, c_int);
        fn av_channel_layout_uninit(*mut AVChannelLayout);
        fn av_rescale_rnd(i64, i64, i64, c_int) -> i64;
        fn av_hwdevice_ctx_alloc(c_int) -> Ptr;
        fn av_hwdevice_ctx_init(Ptr) -> c_int;
        fn av_hwdevice_ctx_create(*mut Ptr, c_int, *const c_char, Ptr, c_int) -> c_int;
        fn av_hwframe_ctx_alloc(Ptr) -> Ptr;
        fn av_hwframe_ctx_init(Ptr) -> c_int;
        fn av_hwframe_get_buffer(Ptr, Ptr, c_int) -> c_int;
        fn av_hwframe_transfer_data(Ptr, Ptr, c_int) -> c_int;
    }
    avcodec {
        fn avcodec_find_encoder_by_name(*const c_char) -> Ptr;
        fn avcodec_find_decoder(c_int) -> Ptr;
        fn avcodec_find_decoder_by_name(*const c_char) -> Ptr;
        fn avcodec_alloc_context3(Ptr) -> Ptr;
        fn avcodec_free_context(*mut Ptr);
        fn avcodec_open2(Ptr, Ptr, *mut Ptr) -> c_int;
        fn avcodec_send_frame(Ptr, Ptr) -> c_int;
        fn avcodec_receive_packet(Ptr, Ptr) -> c_int;
        fn avcodec_send_packet(Ptr, Ptr) -> c_int;
        fn avcodec_receive_frame(Ptr, Ptr) -> c_int;
        fn avcodec_flush_buffers(Ptr);
        fn av_packet_alloc() -> Ptr;
        fn av_packet_free(*mut Ptr);
        fn av_packet_unref(Ptr);
    }
    swscale {
        fn sws_getContext(c_int, c_int, c_int, c_int, c_int, c_int, c_int, Ptr, Ptr, *const f64) -> Ptr;
        fn sws_scale(Ptr, *const *const u8, *const c_int, c_int, c_int, *const *mut u8, *const c_int) -> c_int;
        fn sws_freeContext(Ptr);
        fn sws_getCoefficients(c_int) -> *const c_int;
        fn sws_setColorspaceDetails(Ptr, *const c_int, c_int, *const c_int, c_int, c_int, c_int, c_int) -> c_int;
    }
    swresample {
        fn swr_alloc_set_opts2(*mut Ptr, *const AVChannelLayout, c_int, c_int, *const AVChannelLayout, c_int, c_int, c_int, Ptr) -> c_int;
        fn swr_init(Ptr) -> c_int;
        fn swr_free(*mut Ptr);
        fn swr_get_delay(Ptr, i64) -> i64;
        fn swr_convert(Ptr, *const *mut u8, c_int, *const *const u8, c_int) -> c_int;
    }
}

/// O nome do arquivo da biblioteca: `avcodec-61.dll` no Windows, `libavcodec.so.61` no Linux.
pub fn library_file(name: &str, major: u32) -> String {
    if cfg!(windows) { format!("{name}-{major}.dll") } else { format!("lib{name}.so.{major}") }
}

fn open(folder: &Path, name: &str, major: u32) -> Result<Library, String> {
    let path = folder.join(library_file(name, major));
    // No Windows, as dependências (avutil para o avcodec) são achadas na pasta da própria DLL.
    #[cfg(windows)]
    let library = unsafe {
        libloading::os::windows::Library::load_with_flags(&path, libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH).map(Library::from)
    };
    #[cfg(not(windows))]
    let library = unsafe { Library::new(&path) };
    library.map_err(|e| format!("{}: {e}", path.display()))
}

/// # Safety
/// O tipo `T` é o da função exportada com esse nome.
unsafe fn symbol<T: Copy>(library: &Library, name: &str) -> Result<T, String> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    unsafe { library.get::<T>(&bytes).map(|s| *s).map_err(|e| format!("{name}: {e}")) }
}
