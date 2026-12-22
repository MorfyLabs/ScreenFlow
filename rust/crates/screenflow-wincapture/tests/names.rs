//! Os nomes da lista de monitores e janelas sem o Windows.

use screenflow_wincapture::names::{ScreenInfo, WindowInfo, monitors, windows};

fn screen(name: &str, primary: bool, x: i32) -> ScreenInfo {
    ScreenInfo { device_name: name.into(), x, y: 0, width: 1920, height: 1080, is_primary: primary, refresh_rate_hz: 144, handle: x as isize + 1 }
}

#[test]
fn screens_are_numbered_in_windows_order_then_the_primary_goes_first() {
    let list = monitors(vec![screen("A", false, -1920), screen("B", false, 1920), screen("C", true, 0)]);
    let names: Vec<(&str, &str)> = list.iter().map(|m| (m.device_name.as_str(), m.friendly_name.as_str())).collect();
    assert_eq!(names, [("C", "Tela 3"), ("A", "Tela 1"), ("B", "Tela 2")]);
    assert_eq!((list[0].x, list[0].refresh_rate_hz, list[0].handle), (0, 144, 1));
}

fn window(handle: isize, title: &str, width: i32, height: i32) -> WindowInfo {
    WindowInfo { handle, title: title.encode_utf16().collect(), width, height }
}

#[test]
fn windows_are_filtered_cut_and_sorted_like_the_csharp_version() {
    let long = "ação".repeat(20); // 80 caracteres, todos de uma unidade UTF-16
    let list = windows(vec![window(1, "zebra", 800, 600), window(2, "Árvore", 800, 600), window(3, "pequena", 63, 600), window(4, &long, 640, 480), window(5, "bloco", 100, 64)]);
    let labels: Vec<&str> = list.iter().map(|w| w.label.as_str()).collect();
    let cut = format!("Janela · {}…", long.chars().take(60).collect::<String>());
    assert_eq!(labels, [cut.as_str(), "Janela · Árvore", "Janela · bloco", "Janela · zebra"]);
    assert_eq!((list[1].id.as_str(), list[1].handle, list[1].width, list[1].height, list[1].refresh_rate_hz), ("2", 2, 800, 600, 0));
    // Um emoji conta duas unidades no .NET: o corte fica na 60ª unidade, não no 60º caractere.
    let emoji = format!("{}{}", "a".repeat(59), "😀 resto");
    let cut = windows(vec![window(9, &emoji, 800, 600)]);
    assert!(!cut[0].label.contains("resto") && cut[0].label.ends_with('…'));
}
