//! A escolha do formato da câmera sem o Windows.

use screenflow_wincapture::camera_format::{FrameFormat, choose};

fn format(width: u32, height: u32, fps: u32, subtype: &str) -> FrameFormat {
    FrameFormat { width, height, rate_numerator: fps * 1000, rate_denominator: 1000, subtype: subtype.into() }
}

#[test]
fn picks_the_closest_size_then_fps_then_uncompressed() {
    let formats = [
        format(1920, 1080, 30, "MJPG"),
        format(1280, 720, 15, "YUY2"),
        format(1280, 720, 30, "MJPG"),
        format(1280, 720, 30, "NV12"),
        format(640, 480, 30, "YUY2"),
        format(0, 0, 30, "NV12"),
    ];
    assert_eq!(choose(&formats, 1280, 720, 30), Some(3), "o NV12 ganha do MJPG no mesmo tamanho e FPS");
    assert_eq!(choose(&formats, 1280, 720, 15), Some(1));
    assert_eq!(choose(&formats, 1920, 1080, 60), Some(0));
    assert_eq!(choose(&formats, 320, 240, 30), Some(4));
    // Empate total: o primeiro da lista.
    assert_eq!(choose(&[format(640, 480, 30, "YUY2"), format(640, 480, 30, "NV12")], 640, 480, 30), Some(0));
    assert_eq!(choose(&[format(0, 480, 30, "NV12")], 640, 480, 30), None);
    assert_eq!(choose(&[], 640, 480, 30), None);
}

#[test]
fn describes_like_the_csharp_version() {
    assert_eq!(format(1280, 720, 30, "MJPG").describe(), "1280×720 30 FPS MJPG");
    let ntsc = FrameFormat { width: 640, height: 480, rate_numerator: 30000, rate_denominator: 1001, subtype: "NV12".into() };
    assert_eq!(ntsc.describe(), "640×480 30 FPS NV12");
    let unknown = FrameFormat { width: 640, height: 480, rate_numerator: 0, rate_denominator: 0, subtype: "YUY2".into() };
    assert_eq!(unknown.rate(), 30.0);
    // 12,5 FPS: o .NET arredonda para 13 (o arredondamento "par" daria 12).
    let half = FrameFormat { width: 320, height: 240, rate_numerator: 25, rate_denominator: 2, subtype: "YUY2".into() };
    assert_eq!(half.describe(), "320×240 13 FPS YUY2");
}
