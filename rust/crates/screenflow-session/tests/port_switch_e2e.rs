//! Trocar de modo abre uma transmissão nova nas mesmas portas enquanto a anterior ainda as solta.

mod support;

use screenflow_session::host::{HostOptions, HostSession};
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use support::{event_log, screen_target, software_h264, FakeBackend};

fn host(media: u16, control: u16) -> HostSession {
    let mut options = HostOptions::new("PC", Ipv4Addr::LOCALHOST.into(), screen_target(320, 192), vec![software_h264()]);
    options.broadcast_address = Ipv4Addr::LOCALHOST.into();
    (options.media_port, options.control_port, options.discovery_port) = (media, control, 0);
    options.audio_enabled = false;
    let (sink, _) = event_log();
    HostSession::new(options, Arc::new(FakeBackend::default()), sink, None, None)
}

#[test]
fn a_new_broadcast_waits_for_the_ports_of_the_old_one() {
    let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let (media, control) = (udp.local_addr().unwrap().port(), tcp.local_addr().unwrap().port());
    // As portas só ficam livres um segundo depois.
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        drop((udp, tcp));
    });
    let next = host(media, control);
    next.start().expect("começa quando as portas ficam livres");
    release.join().unwrap();
    next.stop();
}
