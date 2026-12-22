//! Abrir um programa pelo Windows como o `Process.Start` com `UseShellExecute = true` (o instalador pede permissão de
//! administrador pelo próprio manifesto).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

/// Abre o arquivo com os argumentos. `Err` com o código do Windows (1223: o pedido de permissão foi recusado).
pub fn open(path: &Path, arguments: &str) -> Result<(), u32> {
    let file = wide(path.as_os_str());
    let parameters = wide(std::ffi::OsStr::new(arguments));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(unsafe { GetLastError() });
    }
    if info.hProcess.is_null() {
        // O Windows não abriu o processo (o C# trata como "O Windows não abriu o instalador").
        return Err(0);
    }
    unsafe { CloseHandle(info.hProcess) };
    let _ = null_mut::<()>();
    Ok(())
}

/// Por que o programa como administrador não rodou até o fim.
pub enum RunError {
    /// O pedido de permissão do Windows foi recusado (1223).
    Refused,
    /// Quem usa o app desistiu de esperar (o instalador continua sozinho).
    Cancelled,
    /// Outro erro do Windows.
    Windows(u32),
}

/// Roda como administrador (o Windows pede permissão), na pasta do arquivo, e espera terminar: o código de saída.
pub fn run_as_admin_and_wait(path: &Path, arguments: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<u32, RunError> {
    run_elevated(path, arguments, SW_SHOWNORMAL, cancel)
}

/// O mesmo, sem mostrar a janela do programa.
pub fn run_hidden_as_admin(path: &Path, arguments: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<u32, RunError> {
    run_elevated(path, arguments, SW_HIDE, cancel)
}

fn run_elevated(path: &Path, arguments: &str, show: i32, cancel: &std::sync::atomic::AtomicBool) -> Result<u32, RunError> {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    let file = wide(path.as_os_str());
    let parameters = wide(std::ffi::OsStr::new(arguments));
    let verb = wide(std::ffi::OsStr::new("runas"));
    let folder = wide(path.parent().map(|p| p.as_os_str()).unwrap_or_default());
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.lpDirectory = folder.as_ptr();
    info.nShow = show;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let code = unsafe { GetLastError() };
        return Err(if code == 1223 { RunError::Refused } else { RunError::Windows(code) });
    }
    if info.hProcess.is_null() {
        return Err(RunError::Windows(0));
    }
    let result = loop {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            break Err(RunError::Cancelled);
        }
        if unsafe { WaitForSingleObject(info.hProcess, 200) } != WAIT_TIMEOUT {
            let mut code = 0u32;
            break if unsafe { GetExitCodeProcess(info.hProcess, &mut code) } != 0 { Ok(code) } else { Err(RunError::Windows(unsafe { GetLastError() })) };
        }
    };
    unsafe { CloseHandle(info.hProcess) };
    result
}
