//! A escolha da captura sem o Windows (o `CaptureFactory` da 1.8.5): câmera, "Todos os monitores", o WGC primeiro e a
//! Desktop Duplication de reserva só para monitor.

use screenflow_media::app_audio::CaptureKind;
use screenflow_media::display::{ALL_ID, CaptureTarget, DisplayMonitor};
use screenflow_wincapture::plan::{CaptureOpener, open};
use std::cell::RefCell;

#[derive(Default)]
struct Opener {
    wgc: bool,
    wgc_fails: bool,
    calls: RefCell<Vec<String>>,
}

impl CaptureOpener for Opener {
    type Capture = String;

    fn open_camera(&self, target: &CaptureTarget) -> Result<String, String> {
        self.calls.borrow_mut().push(format!("câmera {}", target.id));
        Ok("câmera".into())
    }

    fn open_all_monitors(&self) -> Result<String, String> {
        self.calls.borrow_mut().push("todos".into());
        Ok("todos".into())
    }

    fn wgc_supported(&self) -> bool {
        self.wgc
    }

    fn open_wgc(&self, monitor: isize, window: isize) -> Result<String, String> {
        self.calls.borrow_mut().push(format!("wgc {monitor} {window}"));
        if self.wgc_fails { Err("sem WGC".into()) } else { Ok("wgc".into()) }
    }

    fn open_dxgi(&self, monitor: &DisplayMonitor) -> Result<String, String> {
        self.calls.borrow_mut().push(format!("dxgi {}", monitor.device_name));
        Ok("dxgi".into())
    }
}

fn monitor(name: &str, handle: isize) -> DisplayMonitor {
    DisplayMonitor { device_name: name.into(), friendly_name: "Tela 1".into(), width: 1920, height: 1080, refresh_rate_hz: 60, is_primary: true, x: 0, y: 0, handle }
}

fn target(kind: CaptureKind, handle: isize) -> CaptureTarget {
    CaptureTarget { kind, id: "alvo".into(), label: "Alvo".into(), width: 1280, height: 720, refresh_rate_hz: 30, handle }
}

#[test]
fn camera_and_all_monitors_come_first() {
    let opener = Opener { wgc: true, ..Default::default() };
    let screen = monitor(r"\\.\DISPLAY1", 7);
    assert_eq!(open(&opener, &target(CaptureKind::Camera, 0), Some(&screen)).unwrap(), "câmera");
    assert_eq!(open(&opener, &target(CaptureKind::Monitor, 0), Some(&monitor(ALL_ID, 0))).unwrap(), "todos");
    assert_eq!(*opener.calls.borrow(), ["câmera alvo", "todos"]);
}

#[test]
fn a_monitor_uses_wgc_and_falls_back_to_dxgi() {
    let screen = monitor(r"\\.\DISPLAY2", 7);
    let opener = Opener { wgc: true, ..Default::default() };
    assert_eq!(open(&opener, &target(CaptureKind::Monitor, 0), Some(&screen)).unwrap(), "wgc");
    assert_eq!(*opener.calls.borrow(), ["wgc 7 0"]);

    let opener = Opener { wgc: true, wgc_fails: true, ..Default::default() };
    assert_eq!(open(&opener, &target(CaptureKind::Monitor, 0), Some(&screen)).unwrap(), "dxgi");
    assert_eq!(*opener.calls.borrow(), ["wgc 7 0", r"dxgi \\.\DISPLAY2"]);

    let opener = Opener::default();
    assert_eq!(open(&opener, &target(CaptureKind::Monitor, 0), Some(&screen)).unwrap(), "dxgi");
    assert_eq!(*opener.calls.borrow(), [r"dxgi \\.\DISPLAY2"]);
}

#[test]
fn a_window_only_works_with_wgc() {
    let opener = Opener { wgc: true, ..Default::default() };
    assert_eq!(open(&opener, &target(CaptureKind::Window, 42), None).unwrap(), "wgc");
    assert_eq!(*opener.calls.borrow(), ["wgc 0 42"]);

    // O WGC falhou com a janela: não cai para a tela inteira.
    let opener = Opener { wgc: true, wgc_fails: true, ..Default::default() };
    assert_eq!(open(&opener, &target(CaptureKind::Window, 42), Some(&monitor(r"\\.\DISPLAY1", 7))).unwrap_err(), "sem WGC");
    assert_eq!(*opener.calls.borrow(), ["wgc 0 42"]);

    let opener = Opener::default();
    assert_eq!(open(&opener, &target(CaptureKind::Window, 42), None).unwrap_err(), "Captura de janela exige Windows 10 1903 ou mais novo.");
    assert!(opener.calls.borrow().is_empty());
}
