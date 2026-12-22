//! Uma conexão de controle TCP (do servidor e de quem transmite). As mensagens saem por uma fila e uma thread de escrita (como o `SendAsync`
//! do C#, que nunca trava quem manda): uma pessoa com a rede parada não segura a thread de quem transmite nem as
//! outras pessoas. Quem para de ler por tempo demais (fila cheia ou escrita parada) é desconectado.

use std::io::{self, Read};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use screenflow_protocol::control::{framing, ControlMessage, FramingError, Received};

/// Mensagens esperando para sair. Mais que isso: a pessoa parou de ler e é desconectada.
const QUEUE: usize = 1024;
/// Uma escrita parada por mais que isso derruba a conexão.
const WRITE_TIMEOUT: Duration = Duration::from_secs(20);
/// Quanto o fechamento espera a outra ponta fechar também, escoando o que ela ainda mandou.
const LINGER: Duration = Duration::from_secs(1);

/// Fecha com calma: manda o fim (FIN) depois da última mensagem e escoa o que a outra ponta ainda mandou. Fechar com dados
/// sem ler (o Hello de quem foi recusado logo de cara) faz o Windows mandar RST, e o RST apaga a recusa antes de a outra
/// ponta ler.
fn linger(stream: &mut TcpStream) {
    if stream.shutdown(Shutdown::Write).is_err() {
        return;
    }
    let until = Instant::now() + LINGER;
    let mut sink = [0u8; 4096];
    while let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        if stream.set_read_timeout(Some(left.min(Duration::from_millis(100)))).is_err() {
            return;
        }
        match stream.read(&mut sink) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => return,
        }
    }
}

enum Outgoing {
    Frame(Vec<u8>),
    /// Fecha depois do que está na fila; `linger`: escoa a entrada antes (só quando ninguém mais lê a conexão).
    Close { linger: bool },
}

pub struct Conn {
    stream: TcpStream,
    queue: Mutex<Option<SyncSender<Outgoing>>>,
    closed: Arc<AtomicBool>,
}

impl Conn {
    pub fn new(stream: TcpStream) -> io::Result<Arc<Self>> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let mut writer = stream.try_clone()?;
        let (sender, receiver) = mpsc::sync_channel::<Outgoing>(QUEUE);
        let conn = Arc::new(Self { stream, queue: Mutex::new(Some(sender)), closed: Arc::new(AtomicBool::new(false)) });
        let weak = Arc::downgrade(&conn);
        std::thread::Builder::new().name("ScreenFlow controle: envio".into()).spawn(move || {
            use std::io::Write;
            for outgoing in receiver {
                match outgoing {
                    Outgoing::Frame(frame) => {
                        if writer.write_all(&frame).and_then(|_| writer.flush()).is_err() {
                            break;
                        }
                    }
                    Outgoing::Close { linger: drain } => {
                        if drain {
                            linger(&mut writer);
                        }
                        break;
                    }
                }
            }
            let _ = writer.shutdown(Shutdown::Both);
            if let Some(conn) = weak.upgrade() {
                conn.closed.store(true, Ordering::SeqCst);
            }
        })?;
        Ok(conn)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Põe a mensagem na fila. Falso se a conexão já fechou (ou acabou de fechar por estar parada).
    pub fn send(&self, message: &ControlMessage) -> bool {
        self.push(Outgoing::Frame(framing::serialize(message)))
    }

    /// Manda a mensagem e fecha depois dela.
    pub fn send_then_close(&self, message: &ControlMessage) {
        self.send(message);
        self.close_after_pending();
    }

    /// Fecha depois de mandar o que já está na fila.
    pub fn close_after_pending(&self) {
        self.close_queued(false);
    }

    /// Fecha depois de mandar o que já está na fila, com calma: o fim (FIN) e o que a outra ponta ainda mandou escoado
    /// (veja `linger`). Só quando nenhuma outra thread lê esta conexão: o escoamento consome a entrada.
    pub fn close_after_pending_lingering(&self) {
        self.close_queued(true);
    }

    fn close_queued(&self, linger: bool) {
        if let Some(queue) = self.queue.lock().unwrap().take() {
            // Fila cheia: fecha na hora (quem não lê não vai receber o resto).
            if queue.try_send(Outgoing::Close { linger }).is_err() {
                self.close_now();
            }
        }
    }

    /// Fecha agora, sem despedida (quem assiste reconecta sozinho). A leitura em andamento termina com erro.
    pub fn close_now(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.queue.lock().unwrap().take();
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    fn push(&self, outgoing: Outgoing) -> bool {
        if self.is_closed() {
            return false;
        }
        let guard = self.queue.lock().unwrap();
        let Some(queue) = guard.as_ref() else { return false };
        match queue.try_send(outgoing) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                drop(guard);
                self.close_now();
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Uma cópia para ler (uma só thread lê de cada conexão).
    pub fn reader(&self) -> io::Result<Reader> {
        Ok(Reader { stream: self.stream.try_clone()?, deadline: None, closed: self.closed.clone() })
    }
}

/// Lê as mensagens de uma conexão. Com prazo (o handshake inteiro), cada leitura espera só o que falta dele.
pub struct Reader {
    stream: TcpStream,
    deadline: Option<Instant>,
    closed: Arc<AtomicBool>,
}

/// De quanto em quanto tempo a leitura confere se a conexão foi fechada por outra thread. No Windows, `shutdown` por
/// outra thread não solta um `recv` parado: sem isto, quem foi removido continuaria esperando a próxima mensagem.
const CLOSE_CHECK: Duration = Duration::from_millis(250);

impl Reader {
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    pub fn read(&mut self, maximum_bytes: usize) -> Result<Received, FramingError> {
        framing::read(self, maximum_bytes)
    }
}

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let wait = match self.deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    left.clamp(Duration::from_millis(1), CLOSE_CHECK)
                }
                None => CLOSE_CHECK,
            };
            self.stream.set_read_timeout(Some(wait))?;
            match self.stream.read(buffer) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                result => return result,
            }
        }
    }
}
