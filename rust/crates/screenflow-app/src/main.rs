//! O executável do ScreenFlow.

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--capturas") {
        // Depois da pasta, pedaços dos nomes das cenas (sem nenhum: todas).
        let dir = args.get(i + 1).map(String::as_str).unwrap_or("capturas");
        let only: Vec<&str> = args.iter().skip(i + 2).map(String::as_str).collect();
        match screenflow_app::captures::run(std::path::Path::new(dir), &only, screenflow_app::ui::fonts::system_icons()) {
            Ok(n) => println!("{n} fotos em {dir}"),
            Err(e) => {
                eprintln!("capturas: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    run();
}

#[cfg(windows)]
fn run() {
    if let Err(e) = screenflow_app::desktop::run() {
        eprintln!("ScreenFlow: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn run() {
    eprintln!("O ScreenFlow só roda no Windows (aqui só o modo --capturas).");
}
