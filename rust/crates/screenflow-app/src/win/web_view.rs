//! O WebView2 num pedaço de uma janela do app. A página é sempre um arquivo que o próprio app escreveu: a de um link vai
//! por um site virtual (o YouTube recusa o player sem um site de origem) e só pode mostrar o endereço oficial de
//! incorporar; a de um vídeo é local. Nenhuma outra página abre aqui, e câmera, microfone, localização e downloads são
//! negados. Tudo na thread da janela: as respostas do WebView2 chegam pelas mensagens dela.

use super::window::Handle;
use crate::web_player::{self, HOST_NAME, WebContent, WebEvent, WebParent, WebState, WebView};
use screenflow_room::log;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GW_CHILD, GetWindow, GetWindowTextW};
use windows::core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, PWSTR};

/// O WebView2 não está instalado (`ERROR_FILE_NOT_FOUND`).
const NOT_INSTALLED: HRESULT = HRESULT(0x8007_0002_u32 as i32);

struct Inner {
    controller: Option<ICoreWebView2Controller>,
    place: Option<[i32; 4]>,
    state: WebState,
    events: Vec<WebEvent>,
    /// Já fechou: o que ainda chegar é descartado.
    closed: bool,
    page: PathBuf,
    wake: Box<dyn Fn()>,
}

type Shared = Rc<RefCell<Inner>>;

struct View {
    inner: Shared,
}

/// Abre uma página dentro de `parent`. Nada: a janela ainda não existe.
pub fn open(app: Option<Handle>, parent: &WebParent, content: &WebContent, wake: Box<dyn Fn()>) -> Option<Box<dyn WebView>> {
    let window = match parent {
        WebParent::App => app?.hwnd(),
        WebParent::Titled(title) => find_window(title)?,
    };
    let inner = Rc::new(RefCell::new(Inner { controller: None, place: None, state: WebState::Opening, events: Vec::new(), closed: false, page: PathBuf::new(), wake }));
    if let Err(error) = start(&inner, window, content) {
        fail(&inner, &error);
    }
    Some(Box::new(View { inner }))
}

/// A janela deste programa com o título pedido e ainda sem uma página dentro.
fn find_window(title: &str) -> Option<HWND> {
    struct Search {
        title: Vec<u16>,
        found: Option<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` é a busca abaixo, viva durante a enumeração.
        let search = unsafe { &mut *(data.0 as *mut Search) };
        let mut text = [0u16; 512];
        let length = unsafe { GetWindowTextW(window, &mut text) }.max(0) as usize;
        if text[..length] == search.title && unsafe { GetWindow(window, GW_CHILD) }.is_err() {
            search.found = Some(window);
            return false.into();
        }
        true.into()
    }
    let mut search = Search { title: title.encode_utf16().take(511).collect(), found: None };
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(look), LPARAM(&raw mut search as isize)) };
    search.found
}

fn data_folder() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from).join("ScreenFlow").join("webview2")
}

fn refused(error: std::io::Error) -> windows::core::Error {
    windows::core::Error::new(windows::Win32::Foundation::E_FAIL, error.to_string())
}

fn start(inner: &Shared, window: HWND, content: &WebContent) -> windows::core::Result<()> {
    static CLEANED: std::sync::Once = std::sync::Once::new();
    let folder = data_folder();
    let host = folder.join("host");
    std::fs::create_dir_all(&host).map_err(refused)?;
    // As páginas de execuções anteriores não servem mais.
    CLEANED.call_once(|| {
        for old in std::fs::read_dir(&host).into_iter().flatten().flatten() {
            let name = old.file_name().to_string_lossy().into_owned();
            if name.starts_with("player-") && name.ends_with(".html") {
                let _ = std::fs::remove_file(old.path());
            }
        }
    });
    let name = format!("player-{}.html", uuid::Uuid::new_v4().simple());
    let page = host.join(&name);
    std::fs::write(&page, web_player::page(content)).map_err(refused)?;
    inner.borrow_mut().page = page.clone();
    let address = match content {
        WebContent::Embed(_) => format!("https://{HOST_NAME}/{name}"),
        WebContent::Video(_) => web_player::file_url(&page),
    };

    let options = CoreWebView2EnvironmentOptions::default();
    // O clique em "Assistir" foi no app, e não na página: sem isto o vídeo abriria parado.
    unsafe { options.set_additional_browser_arguments("--autoplay-policy=no-user-gesture-required".into()) };
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let shared = inner.clone();
    let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, environment| {
        let next = result.and_then(|()| environment.ok_or_else(windows::core::Error::empty)).and_then(|environment| {
            if shared.borrow().closed {
                return Ok(());
            }
            let ready = shared.clone();
            let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
                if let Err(error) = result.and_then(|()| controller.ok_or_else(windows::core::Error::empty)).and_then(|controller| prepare(&ready, controller, &host, &address)) {
                    fail(&ready, &error);
                }
                Ok(())
            }));
            unsafe { environment.CreateCoreWebView2Controller(window, &handler) }
        });
        if let Err(error) = next {
            fail(&shared, &error);
        }
        Ok(())
    }));
    unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(folder.as_path()), &options, &created) }
}

/// O navegador abriu: tranca o que a página pode fazer e vai para ela.
fn prepare(inner: &Shared, controller: ICoreWebView2Controller, host: &std::path::Path, address: &str) -> windows::core::Result<()> {
    unsafe {
        if inner.borrow().closed {
            return controller.Close();
        }
        controller.SetIsVisible(false)?;
        if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
            controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 0, G: 0, B: 0 })?;
        }
        let core = controller.CoreWebView2()?;
        // Fechado se algo daqui para baixo falhar.
        inner.borrow_mut().controller = Some(controller);
        let settings = core.Settings()?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
        }
        core.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(&HSTRING::from(HOST_NAME), &HSTRING::from(host), COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW)?;

        let mut token = 0i64;
        let own = address.to_owned();
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !uri.eq_ignore_ascii_case(&own) && !uri.starts_with("about:blank") {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        let shared = inner.clone();
        core.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if uri.to_ascii_lowercase().starts_with("https://") {
                    push(&shared, WebEvent::Open(uri));
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)))),
            &mut token,
        )?;
        core.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&DownloadStartingEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetCancel(true)))), &mut token)?;
        let shared = inner.clone();
        core.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut fine = BOOL(0);
                if let Some(args) = args {
                    args.IsSuccess(&mut fine)?;
                }
                let state = if fine.as_bool() { WebState::Ready } else { WebState::Failed("Não deu para carregar o player. Confira a internet ou abra no navegador.".into()) };
                set_state(&shared, state);
                Ok(())
            })),
            &mut token,
        )?;
        let shared = inner.clone();
        core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                set_state(&shared, WebState::Failed("O player parou de responder. Feche e abra de novo, ou abra no navegador.".into()));
                Ok(())
            })),
            &mut token,
        )?;
        let shared = inner.clone();
        core.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |core, _| {
                let mut full = BOOL(0);
                if let Some(core) = core {
                    core.ContainsFullScreenElement(&mut full)?;
                }
                push(&shared, WebEvent::FullScreen(full.as_bool()));
                Ok(())
            })),
            &mut token,
        )?;
        let shared = inner.clone();
        core.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                push(&shared, WebEvent::Close);
                Ok(())
            })),
            &mut token,
        )?;
        core.Navigate(&HSTRING::from(address))
    }
}

fn wake(inner: &Shared) {
    (inner.borrow().wake)();
}

fn push(inner: &Shared, event: WebEvent) {
    inner.borrow_mut().events.push(event);
    wake(inner);
}

fn set_state(inner: &Shared, state: WebState) {
    inner.borrow_mut().state = state;
    show(inner);
    wake(inner);
}

fn fail(inner: &Shared, error: &windows::core::Error) {
    log::warn(&format!("O player embutido não abriu: {error}"));
    let text = if error.code() == NOT_INSTALLED {
        "Para assistir aqui, o Windows precisa do Microsoft Edge WebView2, que não está instalado. Abra no navegador."
    } else {
        "Não deu para abrir o player aqui dentro. Abra no navegador."
    };
    set_state(inner, WebState::Failed(text.into()));
}

/// Põe a página no lugar pedido (só depois de carregada: antes, o que aparece é o aviso).
fn show(inner: &Shared) {
    let (controller, place) = {
        let inner = inner.borrow();
        (inner.controller.clone(), inner.place.filter(|_| inner.state == WebState::Ready))
    };
    let Some(controller) = controller else { return };
    // SAFETY: o controlador é desta thread, e nada está emprestado (o WebView2 pode chamar de volta).
    unsafe {
        if let Some([left, top, right, bottom]) = place {
            let _ = controller.SetBounds(RECT { left, top, right, bottom });
        }
        let _ = controller.SetIsVisible(place.is_some());
    }
}

impl WebView for View {
    fn place(&mut self, rect: Option<[i32; 4]>) {
        if self.inner.borrow().place != rect {
            self.inner.borrow_mut().place = rect;
            show(&self.inner);
        }
    }

    fn state(&self) -> WebState {
        self.inner.borrow().state.clone()
    }

    fn events(&mut self) -> Vec<WebEvent> {
        std::mem::take(&mut self.inner.borrow_mut().events)
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let (controller, page) = {
            let mut inner = self.inner.borrow_mut();
            inner.closed = true;
            (inner.controller.take(), inner.page.clone())
        };
        if let Some(controller) = controller {
            let _ = unsafe { controller.Close() };
        }
        let _ = std::fs::remove_file(page);
    }
}
