//! Abrir o ScreenFlow como administrador. O programa continua `asInvoker` (o início com o Windows e o instalador abrem
//! normalmente) e, ao abrir, pede a permissão e se reabre. Não há tarefa agendada que pule o pedido: o programa fica numa
//! pasta que o usuário pode escrever, e qualquer outro programa poderia trocá-lo e ganhar a permissão.

/// Reabre pedindo a permissão só quando isso muda alguma coisa: ligado, e a conta é de administrador mas este processo
/// está sem a permissão. Numa conta comum o Windows abriria em OUTRA conta, sem as configurações da pessoa.
pub fn should_elevate(wanted: bool, limited_admin: bool) -> bool {
    wanted && limited_admin
}

/// Uma linha de comando que o Windows separa de volta nos mesmos argumentos.
pub fn command_line<S: AsRef<str>>(args: &[S]) -> String {
    args.iter().map(|a| quote(a.as_ref())).collect::<Vec<_>>().join(" ")
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            // As barras antes de aspas valem dobrado.
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenElevationType, TokenElevationTypeFull, TokenElevationTypeLimited};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn elevation_type() -> i32 {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `token` só é usado se abriu; o buffer tem o tamanho informado.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return 0;
            }
            let (mut kind, mut size) = (0i32, 0u32);
            let ok = GetTokenInformation(token, TokenElevationType, (&mut kind as *mut i32).cast(), size_of::<i32>() as u32, &mut size);
            CloseHandle(token);
            if ok == 0 { 0 } else { kind }
        }
    }

    /// Conta de administrador, com este processo ainda sem a permissão.
    pub fn is_limited_admin() -> bool {
        elevation_type() == TokenElevationTypeLimited
    }

    /// Este processo está rodando como administrador (por ter pedido a permissão).
    pub fn is_elevated() -> bool {
        elevation_type() == TokenElevationTypeFull
    }

    /// Abre outra cópia como administrador. `false`: a pessoa recusou (ou o Windows não deixou).
    pub fn relaunch<S: AsRef<str>>(args: &[S]) -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain(Some(0)).collect() };
        let file = wide(exe.as_os_str());
        let parameters = wide(std::ffi::OsStr::new(&super::command_line(args)));
        let verb = wide(std::ffi::OsStr::new("runas"));
        // SAFETY: a estrutura zerada é válida e os textos vivem até o fim da chamada.
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = parameters.as_ptr();
            info.nShow = SW_SHOWNORMAL;
            ShellExecuteExW(&mut info) != 0
        }
    }
}

#[cfg(windows)]
pub use windows::{is_elevated, is_limited_admin, relaunch};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_when_it_changes_something() {
        assert!(should_elevate(true, true));
        assert!(!should_elevate(false, true) && !should_elevate(true, false));
    }

    #[test]
    fn arguments_survive_the_relaunch() {
        assert_eq!(command_line(&["--bandeja"]), "--bandeja");
        assert_eq!(command_line(&["screenflow://network/join/abc"]), "screenflow://network/join/abc");
        assert_eq!(command_line(&[r"C:\Minha Pasta\", "a\"b", ""]), "\"C:\\Minha Pasta\\\\\" \"a\\\"b\" \"\"");
    }
}
