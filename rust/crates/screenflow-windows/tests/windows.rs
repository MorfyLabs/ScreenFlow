//! O modo de desempenho no Windows de verdade: a prioridade do processo sobe para "acima do normal" e volta.
#![cfg(windows)]

use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS,
    SetPriorityClass,
};

fn priority() -> u32 {
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

fn set(class: u32) {
    unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_CREATION_FLAGS(class)) }.unwrap();
}

#[test]
fn the_performance_mode_raises_the_priority_and_puts_it_back() {
    // O runner do CI abre os processos "abaixo do normal": o teste parte do normal, como o app aberto pelo Windows.
    let original = priority();
    eprintln!("prioridade inicial: {original:#x}");
    set(NORMAL_PRIORITY_CLASS.0);
    let first = screenflow_windows::backend::performance();
    assert_eq!(priority(), ABOVE_NORMAL_PRIORITY_CLASS.0);
    let second = screenflow_windows::backend::performance();
    drop(first);
    assert_eq!(priority(), ABOVE_NORMAL_PRIORITY_CLASS.0, "ainda há um pedido");
    drop(second);
    assert_eq!(priority(), NORMAL_PRIORITY_CLASS.0);

    // Quem já está numa prioridade escolhida (aqui, abaixo do normal) fica nela, como na 1.8.5.
    set(BELOW_NORMAL_PRIORITY_CLASS.0);
    let request = screenflow_windows::backend::performance();
    assert_eq!(priority(), BELOW_NORMAL_PRIORITY_CLASS.0);
    drop(request);
    assert_eq!(priority(), BELOW_NORMAL_PRIORITY_CLASS.0);
    set(original);
}
