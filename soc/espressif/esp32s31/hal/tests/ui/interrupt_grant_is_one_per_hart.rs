use oer_soc_espressif_esp32s31_hal::{
    system::platform::{
        Hart1Controller, Hart1Grant, Hart1Routes, HartLines, InterruptController, InterruptGrant,
    },
};
use oer_soc_espressif_family_interrupt_table::{NoBindings, Router};

fn send<T: Send>() {}
fn keep(_: Hart1Grant) {}

/// A started hart's grant is not copied.
pub fn hand_over(grant: Hart1Grant) {
    keep(grant);
    #[cfg(ui_reject)]
    keep(grant); // ui-error: E0382
}

/// Only the root pairs a hart's bank with its own CLIC parts.
#[cfg(ui_reject)]
pub fn forge(
    bank: Hart1Routes,
    clic: oer_soc_espressif_esp32s31_pac::clic::Clic<1>,
    pending: HartLines<1>,
) -> Hart1Grant {
    InterruptGrant::new(bank, clic, None, pending) // ui-error: E0624
}

fn of_hart_1(_: oer_soc_espressif_esp32s31_pac::clic::Clic<1>) {}
fn levels_of_hart_1(_: oer_soc_espressif_esp32s31_pac::clic::ClicObserver<1>) {}

/// What waits for hart 1's part of the CLIC takes no part of hart 0's, though both lie at one address: a part that one
/// owner holds alone says its hart as the shared ones do.
#[cfg(ui_reject)]
pub fn of_the_other_hart(
    clic: oer_soc_espressif_esp32s31_pac::clic::Clic<0>,
    levels: oer_soc_espressif_esp32s31_pac::clic::ClicObserver<0>,
) {
    of_hart_1(clic); // ui-error: E0308
    levels_of_hart_1(levels); // ui-error: E0308
}

/// Its own it takes.
pub fn of_its_hart(
    clic: oer_soc_espressif_esp32s31_pac::clic::Clic<1>,
    levels: oer_soc_espressif_esp32s31_pac::clic::ClicObserver<1>,
) {
    of_hart_1(clic);
    levels_of_hart_1(levels);
}

/// Only hart 1's proof makes hart 1's controller.
pub fn on_its_hart(grant: Hart1Grant, hart: oer_portable_machine_riscv::OnHart<1>) -> Hart1Controller {
    grant.into_controller(hart)
}

/// Another hart's proof does not: hart 0 would reach its own CLIC through
/// hart 1's parts.
#[cfg(ui_reject)]
pub fn on_another_hart(grant: Hart1Grant, hart: oer_portable_machine_riscv::OnHart<0>) -> Hart1Controller {
    grant.into_controller(hart) // ui-error: E0308
}

/// A hart's controller, and the router over it, never leave the hart.
pub fn stays_local() {
    send::<Hart1Grant>();
    #[cfg(ui_reject)]
    send::<Hart1Controller>(); // ui-error: E0277
    #[cfg(ui_reject)]
    send::<Router<InterruptController, 0, NoBindings>>(); // ui-error: E0277
}
