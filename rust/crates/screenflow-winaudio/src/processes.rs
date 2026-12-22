//! A tabela de processos do Windows (Toolhelp): id, pai, executável e hora de início (o `ProcessTable` da 1.8.5), e a
//! versão do Windows para o loopback de processo.

use screenflow_media::app_audio::ProcessEntry;
use std::collections::HashMap;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::PWSTR;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: handle aberto por esta tabela e fechado uma vez.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Todos os processos agora. O executável vem em minúsculas, como na versão em C#.
pub fn snapshot() -> Result<HashMap<i32, ProcessEntry>, String> {
    let mut table = HashMap::new();
    // SAFETY: a entrada tem o tamanho certo em `dwSize`; o snapshot é fechado ao sair.
    unsafe {
        let snapshot = Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| e.message())?);
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snapshot.0, &mut entry).is_err() {
            return Ok(table);
        }
        loop {
            let id = entry.th32ProcessID as i32;
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase();
            table.insert(id, ProcessEntry { id, parent_id: entry.th32ParentProcessID as i32, exe, started_at: start_time(id) });
            if Process32NextW(snapshot.0, &mut entry).is_err() {
                break;
            }
        }
    }
    Ok(table)
}

fn open(process_id: i32) -> Option<Handle> {
    // SAFETY: só consulta; o handle é fechado ao sair.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id as u32) }.ok().map(Handle)
}

/// Quando o processo começou (FILETIME); 0 se o Windows não deixar ler.
fn start_time(process_id: i32) -> i64 {
    if process_id <= 4 {
        return 0;
    }
    let Some(handle) = open(process_id) else { return 0 };
    let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: handle válido e ponteiros locais.
    match unsafe { GetProcessTimes(handle.0, &mut created, &mut exit, &mut kernel, &mut user) } {
        Ok(()) => ((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64) as i64,
        Err(_) => 0,
    }
}

/// O caminho completo do executável (nada se o Windows não deixar ler).
pub fn image_path(process_id: i32) -> Option<String> {
    let handle = open(process_id)?;
    let mut buffer = vec![0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: o buffer tem `size` caracteres.
    unsafe { QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut size) }.ok()?;
    Some(String::from_utf16_lossy(&buffer[..size as usize]))
}

/// O Windows tem o loopback de processo (Windows 10 2004, build 19041, ou mais novo). Lido pelo `RtlGetVersion`: o
/// `GetVersionEx` responde 6.2 a um programa sem manifesto.
pub fn process_loopback_supported() -> bool {
    let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: a estrutura tem o tamanho certo.
    if unsafe { RtlGetVersion(&mut version) }.is_err() {
        return false;
    }
    (version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber) >= (10, 0, 19041)
}
