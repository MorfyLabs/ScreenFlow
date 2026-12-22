//! Os números do player, escritos como a versão em C# escreve em português.

use screenflow_control::gate::RemoteControlScope;
use screenflow_protocol::control::StreamMode;
use screenflow_session::viewer::ViewerStatistics;

/// "1.234.567".
pub fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if value < 0 {
        text.push('-');
    }
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

/// "12,3", com `places` casas.
pub fn decimal(value: f64, places: usize) -> String {
    format!("{value:.places$}").replace('.', ",")
}

/// "12,5" ou "12" (o "0.#" do C#).
pub fn short(value: f64) -> String {
    decimal(value, 1).trim_end_matches('0').trim_end_matches(',').to_owned()
}

fn percent(value: f64, places: usize) -> String {
    format!("{}%", decimal(value * 100.0, places))
}

/// Só o som, sem imagem.
pub fn is_party(s: &ViewerStatistics) -> bool {
    s.mode == StreamMode::AudioOnly || s.width == 0
}

/// A etiqueta da qualidade e a da velocidade do quadro da chamada.
pub fn tile_labels(s: &ViewerStatistics) -> (Option<String>, Option<String>) {
    if is_party(s) {
        let quality = (s.audio_kbps > 0.0).then(|| format!("Festa de música · {:.0} kbps", s.audio_kbps / 2.0));
        return (quality, None);
    }
    (Some(format!("{}p · {:.0} FPS", s.height, s.fps)), (s.bitrate_mbps > 0.0).then(|| format!("{} Mbps", short(s.bitrate_mbps))))
}

/// O painel das estatísticas (F3).
pub fn panel(s: &ViewerStatistics, shown_fps: f64, camera_expected: bool) -> String {
    let whole = |value: f64| format!("{value:>6.0}");
    if is_party(s) {
        return format!(
            "Modo          festa de música (só áudio)\nRecebendo     {} kbps (com cópia de segurança)\nBuffer        {} ms\nPing (RTT)    {} ms\nPerda         {:>6}\nRecuperados   {:>6} pacotes",
            whole(s.audio_kbps),
            whole(s.audio_buffer_ms),
            whole(s.round_trip_ms),
            percent(s.loss_rate, 1),
            thousands(s.audio_recovered)
        );
    }
    let latency = if s.latency_ms > 0.0 { format!("{} ms", whole(s.latency_ms)) } else { "     —".into() };
    let camera = if s.camera_fps > 0.0 {
        format!("Câmera        {}×{} · {:.0} FPS\n", s.camera_width, s.camera_height, s.camera_fps)
    } else if camera_expected {
        "Câmera        esperando a câmera de quem transmite\n".into()
    } else {
        String::new()
    };
    format!(
        "FPS           {}\nBitrate       {:>6} Mbps\nLatência      {latency}\nPing (RTT)    {} ms\nPerda         {:>6} agora · {} desde que entrou\nCodec         {} · {}×{}\nDecoder       {}\nDesenho       tela {shown_fps:.0} FPS\nÁudio         buffer {:.0} ms\n{camera}Recuperados   {} pelo FEC · {} reenviados\nPerdidos      {}\nQualidade     {}",
        whole(s.fps),
        decimal(s.bitrate_mbps, 1),
        whole(s.round_trip_ms),
        percent(s.loss_rate, 1),
        percent(s.total_loss_rate, 2),
        s.codec,
        s.width,
        s.height,
        s.decoder,
        s.audio_buffer_ms,
        thousands(s.fec_recovered),
        thousands(s.nack_recovered),
        lost_frames(s),
        s.quality_reason
    )
}

/// "0 frames", ou "12 frames (9 incompletos · 3 não chegaram)", e o que o decoder deixou para trás.
fn lost_frames(s: &ViewerStatistics) -> String {
    let parts: Vec<String> = [(s.frames_expired, "incompletos"), (s.frames_missing, "não chegaram"), (s.frames_superseded, "pulados por um keyframe")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{} {what}", thousands(count)))
        .collect();
    let mut text = format!("{} frames", thousands(s.frames_dropped));
    if !parts.is_empty() && s.frames_dropped > 0 {
        text += &format!(" ({})", parts.join(" · "));
    }
    if s.decoder_late > 0 {
        text += &format!(" · decoder atrasou {}", thousands(s.decoder_late));
    }
    text
}

/// "mouse, teclado".
pub fn scope(scope: RemoteControlScope) -> String {
    let names = [(RemoteControlScope::MOUSE, "mouse"), (RemoteControlScope::KEYBOARD, "teclado"), (RemoteControlScope::GAMEPAD, "controle de jogo")];
    names.iter().filter(|(flag, _)| scope.has(*flag)).map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
}
