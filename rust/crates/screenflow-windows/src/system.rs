//! Os ajustes do Windows no modo de desempenho, como na 1.8.5: o relógio do Windows em 1 ms (sem ele as esperas curtas
//! arredondam para 15,6 ms e os pacotes saem em rajadas), sem o modo de economia do Windows 11 (EcoQoS) e a prioridade
//! "acima do normal". Cada ajuste é independente: se um falhar, os outros continuam. (A coleta de lixo do .NET não existe
//! em Rust.)

use crate::performance::PerformanceSystem;
use screenflow_room::log;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
    SetPriorityClass, SetProcessInformation,
};

#[derive(Default)]
pub struct WindowsPerformance {
    raised_priority: AtomicBool,
}

fn set_power_throttling(control: u32, state: u32) -> bool {
    let info = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: control, StateMask: state };
    // SAFETY: a estrutura vive durante a chamada e tem o tamanho informado.
    unsafe {
        SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &info as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32)
    }
    .is_ok()
}

impl PerformanceSystem for WindowsPerformance {
    fn apply(&self) {
        // SAFETY: chamadas sem ponteiros.
        unsafe {
            if timeBeginPeriod(1) != 0 {
                log::warn("Relógio de 1 ms indisponível.");
            }
        }
        // O Windows 11 entende os dois; o Windows 10 só o primeiro (o segundo é recusado, então tenta de novo sem ele).
        let both = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
        if !set_power_throttling(both, 0) && !set_power_throttling(PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0) {
            log::debug(&format!("Modo de economia do Windows não mudou (erro {}).", std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
        }
        // SAFETY: o pseudo-handle do próprio processo.
        unsafe {
            let process = GetCurrentProcess();
            if GetPriorityClass(process) == NORMAL_PRIORITY_CLASS.0 {
                match SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS) {
                    Ok(()) => self.raised_priority.store(true, Ordering::SeqCst),
                    Err(error) => log::debug(&format!("Prioridade do processo não mudou: {}", error.message())),
                }
            }
        }
    }

    fn restore(&self) {
        // SAFETY: chamadas sem ponteiros (o pseudo-handle do próprio processo).
        unsafe {
            let _ = timeEndPeriod(1);
        }
        // Máscaras zeradas: o Windows volta a decidir sozinho.
        set_power_throttling(0, 0);
        if self.raised_priority.swap(false, Ordering::SeqCst) {
            // SAFETY: como acima.
            unsafe {
                let process = GetCurrentProcess();
                if GetPriorityClass(process) == ABOVE_NORMAL_PRIORITY_CLASS.0 {
                    let _ = SetPriorityClass(process, NORMAL_PRIORITY_CLASS);
                }
            }
        }
    }
}
