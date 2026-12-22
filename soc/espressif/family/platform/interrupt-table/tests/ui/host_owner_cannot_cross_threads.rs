use oer_soc_espressif_family_platform_interrupt_table::signal::host;

pub fn check() {
    let (signal, raiser) = host::signal();
    #[cfg(ui_reject)]
    let _worker = std::thread::spawn(move || { // ui-error: E0277
        let _ = signal.take();
        signal.service();
        signal.raise(1);
    });
    #[cfg(not(ui_reject))]
    let _worker = std::thread::spawn(move || { raiser.raise(1); });
    #[cfg(not(ui_reject))]
    let _ = signal.take();
}
