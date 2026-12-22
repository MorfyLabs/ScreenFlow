//! Uma cópia só do ScreenFlow: abrir de novo (atalho, menu Iniciar) traz de volta a que está aberta, até a da bandeja.
//! Os nomes são os da 1.8.5: as duas versões também não abrem juntas (usam as mesmas portas e as mesmas configurações).

use screenflow_room::log;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, INFINITE, ReleaseMutex, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::w;

/// Enquanto existir, esta é a cópia aberta.
pub struct Instance {
    mutex: HANDLE,
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.mutex);
            let _ = CloseHandle(self.mutex);
        }
    }
}

struct Event(HANDLE);
// SAFETY: um evento do Windows pode ser usado de qualquer thread.
unsafe impl Send for Event {}

/// Vira a cópia aberta, ou pede para a outra aparecer e devolve `None`.
pub fn acquire() -> Option<Instance> {
    let mutex = match unsafe { CreateMutexW(None, true, w!(r"Local\ScreenFlow.Instancia")) } {
        Ok(mutex) => mutex,
        Err(error) => {
            log::warn(&format!("Não deu para conferir se já existe outra cópia aberta: {error}"));
            return Some(Instance { mutex: HANDLE::default() });
        }
    };
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // A cópia anterior fechou sem soltar: agora é desta.
    let ours = !exists || matches!(unsafe { WaitForSingleObject(mutex, 0) }, WAIT_OBJECT_0 | WAIT_ABANDONED);
    if ours {
        return Some(Instance { mutex });
    }
    unsafe {
        // Cria ou abre o mesmo evento: se a outra cópia ainda está abrindo, ela recebe o pedido assim que começar a ouvir.
        if let Ok(event) = CreateEventW(None, false, false, w!(r"Local\ScreenFlow.Mostrar")) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
        let _ = CloseHandle(mutex);
    }
    None
}

/// Ouve os pedidos das outras cópias até o programa fechar.
pub fn listen(show: impl Fn() + Send + 'static) {
    let event = match unsafe { CreateEventW(None, false, false, w!(r"Local\ScreenFlow.Mostrar")) } {
        Ok(event) => Event(event),
        Err(error) => return log::warn(&format!("Abrir o ScreenFlow de novo não vai trazer esta janela: {error}")),
    };
    let spawned = std::thread::Builder::new().name("ScreenFlow outra cópia".into()).spawn(move || {
        let event = event;
        while unsafe { WaitForSingleObject(event.0, INFINITE) } == WAIT_OBJECT_0 {
            show();
        }
    });
    if let Err(error) = spawned {
        log::warn(&format!("Abrir o ScreenFlow de novo não vai trazer esta janela: {error}"));
    }
}
