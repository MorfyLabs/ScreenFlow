//! A atualização pelo próprio app (`UpdateService` da versão em C#): procura ao abrir e a cada 6 horas, baixa e confere o
//! instalador, tudo em threads, e deixa os avisos numa fila para a janela (que guarda a hora, avisa no sininho e, com o
//! instalador pronto, fecha o que estiver aberto e o executa).

use screenflow_room::log;
use screenflow_update::release::{ReleaseInfo, Version};
use screenflow_update::updater::{UpdateError, Updater};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// De quanto em quanto tempo procura sozinho.
pub const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// A versão deste programa ("2.0.0").
pub fn current_version() -> Version {
    Version::from_tag(Some(env!("CARGO_PKG_VERSION"))).unwrap_or_default()
}

/// De onde vêm as versões: o GitHub ou, nos testes, um servidor de mentira.
pub trait Source: Send + Sync + 'static {
    fn check(&self) -> Result<Option<ReleaseInfo>, UpdateError>;
    fn download(&self, release: &ReleaseInfo, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, UpdateError>;
    /// O release da versão instalada (para reparar).
    fn installed_release(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
        Ok(None)
    }
}

impl Source for Updater {
    fn check(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
        Updater::check(self)
    }

    fn download(&self, release: &ReleaseInfo, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, UpdateError> {
        Updater::download(self, release, progress, cancel)
    }

    fn installed_release(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
        Updater::installed_release(self)
    }
}

/// O que a tela mostra.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateState {
    pub available: Option<ReleaseInfo>,
    pub checking: bool,
    pub installing: bool,
    /// (2.1.1) Conferindo ou reinstalando a versão atual.
    pub repairing: bool,
    /// Dá para cancelar enquanto o instalador está sendo baixado e conferido (depois disso ele já abriu).
    pub can_cancel: bool,
    /// De 0 a 1.
    pub progress: f64,
    pub error: Option<String>,
}

/// O que aconteceu numa thread, para a janela tratar.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateEvent {
    /// O GitHub respondeu: a hora desta verificação vai para as configurações. `manual`: a pessoa clicou em procurar.
    Checked { release: Option<ReleaseInfo>, manual: bool },
    /// O instalador está baixado e conferido.
    Ready(PathBuf),
    /// Todos os arquivos do programa conferidos, sem nada errado.
    FilesOk(usize),
}

struct Inner {
    source: Box<dyn Source>,
    /// Pede para a janela desenhar de novo (qualquer thread).
    wake: Box<dyn Fn() + Send + Sync>,
    state: Mutex<UpdateState>,
    events: Mutex<Vec<UpdateEvent>>,
    cancel: AtomicBool,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, UpdateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut UpdateState)) {
        change(&mut self.state());
        (self.wake)();
    }

    fn push(&self, event: UpdateEvent) {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).push(event);
        (self.wake)();
    }
}

/// O serviço (as cópias falam com o mesmo).
#[derive(Clone)]
pub struct UpdateService {
    inner: Arc<Inner>,
}

impl UpdateService {
    pub fn new(source: Box<dyn Source>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        UpdateService {
            inner: Arc::new(Inner {
                source,
                wake: Box::new(wake),
                state: Mutex::default(),
                events: Mutex::default(),
                cancel: AtomicBool::new(false),
            }),
        }
    }

    pub fn state(&self) -> UpdateState {
        self.inner.state().clone()
    }

    /// O que aconteceu desde a última vez.
    pub fn take_events(&self) -> Vec<UpdateEvent> {
        std::mem::take(&mut *self.inner.events.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Procura uma versão nova. Já procurando, não faz nada (a resposta que está vindo vale para os dois pedidos); no meio
    /// de uma instalação também não, para a versão que está sendo baixada não mudar embaixo do andamento.
    pub fn check(&self, manual: bool) {
        {
            let mut state = self.inner.state();
            if state.checking || state.installing {
                return;
            }
            state.checking = true;
            state.error = None;
        }
        (self.inner.wake)();
        let inner = Arc::clone(&self.inner);
        spawn("atualizacao-procura", move || match inner.source.check() {
            Ok(release) => {
                inner.change(|s| {
                    s.available = release.clone();
                    s.checking = false;
                });
                inner.push(UpdateEvent::Checked { release, manual });
            }
            Err(error) => {
                log::warn(&format!("Verificação de atualização falhou: {error}"));
                inner.change(|s| {
                    s.error = Some(format!("Não foi possível verificar: {error}"));
                    s.checking = false;
                });
            }
        });
    }

    /// Baixa e confere o instalador da versão encontrada; o fim chega em [`UpdateEvent::Ready`] ou no erro do estado.
    pub fn install(&self) {
        let release = {
            let mut state = self.inner.state();
            let Some(release) = state.available.clone().filter(|_| !state.installing) else { return };
            state.installing = true;
            state.can_cancel = true;
            state.progress = 0.0;
            state.error = None;
            release
        };
        self.inner.cancel.store(false, Ordering::SeqCst);
        (self.inner.wake)();
        let inner = Arc::clone(&self.inner);
        spawn("atualizacao-download", move || {
            let mut shown = -1;
            let mut progress = |p: f64| {
                // A tela mostra a porcentagem inteira: redesenhar a cada pedaço de 128 KB não mudaria nada.
                let percent = (p * 100.0) as i32;
                if percent != shown {
                    shown = percent;
                    inner.change(|s| s.progress = p);
                }
            };
            match inner.source.download(&release, &mut progress, &inner.cancel) {
                Ok(path) => {
                    inner.change(|s| {
                        s.can_cancel = false;
                        s.progress = 1.0;
                    });
                    inner.push(UpdateEvent::Ready(path));
                }
                Err(error) => {
                    let text = match &error {
                        UpdateError::Cancelled => {
                            log::info("Atualização cancelada por quem usa o app.");
                            error.to_string()
                        }
                        UpdateError::Failed(_) => {
                            log::warn(&format!("A atualização falhou: {error}"));
                            format!("A atualização falhou: {error}")
                        }
                    };
                    inner.change(|s| {
                        s.installing = false;
                        s.can_cancel = false;
                        s.error = Some(text);
                    });
                }
            }
        });
    }

    /// (2.1.1) Confere os arquivos de `folder`; com algum errado, baixa o instalador da mesma versão (o fim chega em
    /// [`UpdateEvent::Ready`]).
    pub fn repair(&self, folder: PathBuf) {
        {
            let mut state = self.inner.state();
            if state.checking || state.installing {
                return;
            }
            state.installing = true;
            state.repairing = true;
            state.can_cancel = true;
            state.progress = 0.0;
            state.error = None;
        }
        self.inner.cancel.store(false, Ordering::SeqCst);
        (self.inner.wake)();
        let inner = Arc::clone(&self.inner);
        spawn("reparo", move || {
            let stop = |error: Option<String>| {
                inner.change(|s| {
                    (s.installing, s.repairing, s.can_cancel) = (false, false, false);
                    s.error = error;
                });
            };
            let report = screenflow_update::repair::check(&folder);
            if report.bad.is_empty() {
                stop(None);
                return inner.push(UpdateEvent::FilesOk(report.checked));
            }
            log::warn(&format!("Arquivos com problema: {}.", report.bad.join(", ")));
            let downloaded = match inner.source.installed_release() {
                Ok(Some(release)) => {
                    let mut shown = -1;
                    inner.source.download(
                        &release,
                        &mut |p| {
                            let percent = (p * 100.0) as i32;
                            if percent != shown {
                                shown = percent;
                                inner.change(|s| s.progress = p);
                            }
                        },
                        &inner.cancel,
                    )
                }
                Ok(None) => Err(UpdateError::Failed("Não achei no GitHub o instalador desta versão. Baixe o mais novo pela página de downloads.".into())),
                Err(error) => Err(error),
            };
            match downloaded {
                Ok(path) => {
                    inner.change(|s| {
                        s.can_cancel = false;
                        s.progress = 1.0;
                    });
                    inner.push(UpdateEvent::Ready(path));
                }
                Err(error) => {
                    log::warn(&format!("O reparo falhou: {error}"));
                    stop(Some(format!("Não deu para reparar ({} arquivo(s) com problema): {error}", report.bad.len())));
                }
            }
        });
    }

    /// Cancela o download: o arquivo baixado até aqui é apagado e nada é instalado.
    pub fn cancel(&self) {
        self.inner.cancel.store(true, Ordering::SeqCst);
    }

    /// O instalador não abriu (o Windows ou um antivírus não deixou): a tela explica e volta a oferecer a atualização.
    pub fn failed_to_launch(&self, error: &UpdateError) {
        self.inner.change(|s| {
            s.installing = false;
            s.can_cancel = false;
            s.error = Some(format!("A atualização falhou: {error}"));
        });
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(body) {
        log::warn(&format!("Não deu para criar a thread {name}: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Instant;

    /// Um GitHub de mentira: responde o que o teste mandar, na hora que ele mandar.
    struct Fake {
        checks: Mutex<Receiver<Result<Option<ReleaseInfo>, UpdateError>>>,
        downloads: Mutex<Receiver<Result<PathBuf, UpdateError>>>,
    }

    impl Source for Fake {
        fn check(&self) -> Result<Option<ReleaseInfo>, UpdateError> {
            self.checks.lock().unwrap().recv().unwrap()
        }

        fn download(&self, _: &ReleaseInfo, progress: &mut dyn FnMut(f64), cancel: &AtomicBool) -> Result<PathBuf, UpdateError> {
            progress(0.25);
            let result = self.downloads.lock().unwrap().recv().unwrap();
            if cancel.load(Ordering::SeqCst) { Err(UpdateError::Cancelled) } else { result }
        }
    }

    type Answers = (Sender<Result<Option<ReleaseInfo>, UpdateError>>, Sender<Result<PathBuf, UpdateError>>);

    fn service() -> (UpdateService, Answers) {
        let (check, checks) = channel();
        let (download, downloads) = channel();
        let fake = Fake { checks: Mutex::new(checks), downloads: Mutex::new(downloads) };
        (UpdateService::new(Box::new(fake), || {}), (check, download))
    }

    fn release() -> ReleaseInfo {
        ReleaseInfo {
            version: Version::new(9, 0, 0),
            tag: "v9.0.0".into(),
            name: "ScreenFlow 9.0.0".into(),
            notes: String::new(),
            installer_url: None,
            installer_name: None,
            installer_size: 0,
            sha256_url: None,
        }
    }

    fn wait(service: &UpdateService, done: impl Fn(&UpdateState) -> bool) -> UpdateState {
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            let state = service.state();
            if done(&state) {
                return state;
            }
            assert!(Instant::now() < limit, "demorou demais: {state:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_event(service: &UpdateService) -> UpdateEvent {
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = service.take_events().pop() {
                return event;
            }
            assert!(Instant::now() < limit, "nenhum aviso");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn checking_ends_with_the_answer() {
        let (service, (check, _)) = service();
        service.check(false);
        assert!(service.state().checking);
        // Um segundo pedido enquanto procura não procura duas vezes.
        service.check(true);
        check.send(Ok(Some(release()))).unwrap();
        assert_eq!(wait_event(&service), UpdateEvent::Checked { release: Some(release()), manual: false });
        let state = service.state();
        assert!(!state.checking);
        assert_eq!(state.available, Some(release()));

        // Sem versão nova: o que estava disponível some e o botão volta.
        service.check(true);
        check.send(Ok(None)).unwrap();
        assert_eq!(wait_event(&service), UpdateEvent::Checked { release: None, manual: true });
        assert_eq!(service.state(), UpdateState::default());

        // Um erro mantém a tela com a explicação, sem aviso para a janela.
        service.check(true);
        check.send(Err(UpdateError::Failed("sem internet".into()))).unwrap();
        let state = wait(&service, |s| !s.checking);
        assert_eq!(state.error.as_deref(), Some("Não foi possível verificar: sem internet"));
        assert!(service.take_events().is_empty());
    }

    #[test]
    fn installing_downloads_and_hands_over_the_installer() {
        let (service, (check, download)) = service();
        // Sem versão encontrada não há o que instalar.
        service.install();
        assert_eq!(service.state(), UpdateState::default());
        service.check(true);
        check.send(Ok(Some(release()))).unwrap();
        wait_event(&service);

        service.install();
        let state = wait(&service, |s| s.progress > 0.0);
        assert!(state.installing && state.can_cancel);
        // O relógio das 6 horas não troca a versão no meio do download.
        service.check(false);
        assert!(!service.state().checking);
        download.send(Ok("instalador.exe".into())).unwrap();
        assert_eq!(wait_event(&service), UpdateEvent::Ready("instalador.exe".into()));
        let state = service.state();
        assert!(state.installing && !state.can_cancel, "o instalador já pode abrir: não dá mais para cancelar");
        assert_eq!(state.progress, 1.0);

        // O Windows não deixou abrir: volta a oferecer.
        service.failed_to_launch(&UpdateError::Failed("recusado".into()));
        let state = service.state();
        assert!(!state.installing);
        assert_eq!(state.error.as_deref(), Some("A atualização falhou: recusado"));

        // Cancelar no meio: nada é instalado.
        service.install();
        service.cancel();
        download.send(Ok("instalador.exe".into())).unwrap();
        let state = wait(&service, |s| !s.installing);
        assert_eq!(state.error.as_deref(), Some("Atualização cancelada. Nada foi instalado."));
        assert!(service.take_events().is_empty());
    }

    #[test]
    fn this_version_is_newer_than_the_csharp_one() {
        assert!(current_version() > Version::new(1, 8, 5), "a versão em Rust não pode oferecer a troca pela versão em C#");
    }
}
