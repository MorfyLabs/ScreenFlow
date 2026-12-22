//! O que demora (abrir o microfone, conectar, ler um arquivo, o seletor do Windows) roda numa thread, e o resultado volta
//! para a thread da tela. Só ela mexe no [`App`].

use super::App;
use crate::desk::FileDialog;
use egui::Context;
use screenflow_room::log;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// O que fazer com o app quando um trabalho termina.
type Then = Box<dyn FnOnce(&mut App, &Context) + Send>;

/// De onde qualquer thread manda algo para a da tela.
#[derive(Clone)]
pub(super) struct Post {
    sender: Sender<Then>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Post {
    pub(super) fn send(&self, then: impl FnOnce(&mut App, &Context) + Send + 'static) {
        if self.sender.send(Box::new(then)).is_ok() {
            (self.wake)();
        }
    }
}

pub(super) struct Jobs {
    post: Post,
    done: Receiver<Then>,
}

impl Jobs {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (sender, done) = channel();
        Jobs { post: Post { sender, wake }, done }
    }

    pub(super) fn post(&self) -> Post {
        self.post.clone()
    }

    /// Faz `work` numa thread; `then` recebe o resultado na thread da tela.
    pub(super) fn run<T: Send + 'static>(
        &self,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, &Context, T) + Send + 'static,
    ) {
        let post = self.post();
        let spawned = std::thread::Builder::new().name(format!("ScreenFlow {name}")).spawn(move || {
            let result = work();
            post.send(move |app, ctx| then(app, ctx, result));
        });
        if let Err(error) = spawned {
            log::error(&format!("O Windows não abriu uma thread ({name}): {error}"));
        }
    }
}

impl App {
    /// Trata o que as threads terminaram.
    pub(super) fn finish_jobs(&mut self, ctx: &Context) {
        while let Ok(then) = self.jobs.done.try_recv() {
            then(self, ctx);
        }
    }

    /// Joga fora o que as threads deixaram (o programa está fechando).
    pub(super) fn discard_jobs(&mut self) {
        while self.jobs.done.try_recv().is_ok() {}
    }

    /// Abre o seletor de arquivos do Windows; `then` só roda se algo foi escolhido.
    pub(super) fn pick(&self, dialog: FileDialog, then: impl FnOnce(&mut App, &Context, Vec<PathBuf>) + Send + 'static) {
        let post = self.jobs.post();
        self.platform.pick(
            dialog,
            Box::new(move |paths| {
                if !paths.is_empty() {
                    post.send(move |app, ctx| then(app, ctx, paths));
                }
            }),
        );
    }
}
