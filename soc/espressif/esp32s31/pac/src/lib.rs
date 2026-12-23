#![expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`, `retain_…_if`, `with_…_assigned`, `store_assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
//! The ESP32-S31 PAC: the exact hardware model generated from the chip's
//! register model (`soc/espressif/esp32s31/registers/`) by `cargo registers
//! generate`, and the root that takes every claimed part once.
//!
//! The generated module holds the typed register blocks with their field
//! accessors by class, value domains, typed DMA pointers, the interrupt
//! sources, the instances' bases, the ownership parts and partitions, the
//! memory layouts and the analog-I2C dictionary. It has no logic: every
//! sequence, poll and policy over it is the HAL's.
//!
//! The field values are `oer_portable_values_bounded::bits` numbers;
//! `oer-portable-machine-mmio` has no value type of its own:
//!
//! ```compile_fail,E0425
//! let field: oer_portable_machine_mmio::Bits<4>;
//! ```
//!
//! The timer partition cannot reset the group and re-enable its watchdog:
//!
//! ```compile_fail,E0609
//! # use oer_soc_espressif_esp32s31_pac::ownership::TimerGroup0Peripherals;
//! fn reset(mut timer: TimerGroup0Peripherals) {
//!     timer.hp_sys_clkrst_timg0.modify_timergrp0_ctrl0(|w| {
//!         w.set_reg_timergrp0_rst_en(oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Asserted);
//!     });
//! }
//! ```
//!
//! PMU wake observations grant no enable writes or pending acknowledgement.
//! The radio clock/power owner has no access to these wake words.
//!
//! ```
//! fn observe(wake: &oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus) -> bool {
//!     wake.read_hp_int_ena().soc_wakeup_int_ena()
//! }
//! ```
//!
//! ```compile_fail
//! fn change(wake: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_hp_int_ena(|_| {});
//! }
//! ```
//!
//! ```compile_fail
//! fn change(wake: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_lp_int_ena(|_| {});
//! }
//! ```
//!
//! ```compile_fail
//! fn acknowledge(
//!     wake: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus,
//!     sample: oer_soc_espressif_esp32s31_pac::pmu::int_raw::Snapshot,
//! ) {
//!     wake.acknowledge_int_raw(sample);
//! }
//! ```
//!
//! ```compile_fail
//! fn acknowledge(
//!     wake: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus,
//!     sample: oer_soc_espressif_esp32s31_pac::pmu::lp_int_raw::Snapshot,
//! ) {
//!     wake.acknowledge_lp_int_raw(sample);
//! }
//! ```
//!
//! ```compile_fail
//! fn observe(radio: &oer_soc_espressif_esp32s31_pac::pmu::PmuRadio) {
//!     let _ = radio.read_hp_int_ena();
//! }
//! ```
//!
//! Modem wake-route observation is independent of clock configuration and
//! grants no write to the inherited wake enables.
//!
//! ```
//! fn observe(wake: &oer_soc_espressif_esp32s31_pac::modem_lpcon::ModemWakeStatus) -> bool {
//!     wake.read_modem_intr_wakeup_conf().lp_timer_intr_wakeup_en()
//! }
//! ```
//!
//! ```compile_fail,E0599
//! fn change(wake: &mut oer_soc_espressif_esp32s31_pac::modem_lpcon::ModemWakeStatus) {
//!     wake.modify_modem_intr_wakeup_conf(|_| {});
//! }
//! ```
//!
//! ```compile_fail,E0599
//! fn change(wake: &mut oer_soc_espressif_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_slp_wakeup_cntl2(|_| {});
//! }
//! ```
//!
//! A memory layout's image is made in this crate alone, neither by its
//! constructor:
//!
//! ```compile_fail,E0423
//! use oer_soc_espressif_esp32s31_pac::layouts::WifiRxDmaDescriptorControl;
//! let _made = WifiRxDmaDescriptorControl(0);
//! ```
//!
//! nor by a conversion from a word; its word is read through
//! `oer_portable_machine_mmio::LayoutWord`:
//!
//! ```compile_fail,E0599
//! use oer_soc_espressif_esp32s31_pac::layouts::WifiRxDmaDescriptorControl;
//! let _made = WifiRxDmaDescriptorControl::from_bits(0);
//! ```

#![no_std]

#[cfg(test)]
extern crate std;

/// Rendered by the crate's recipe (`build.rs`).
mod generated {
    include!(concat!(env!("OUT_DIR"), "/pac.rs"));
}

pub use generated::*;

use core::sync::atomic::{AtomicBool, Ordering};

use oer_portable_memory_placement::{Program, Rights};

/// Whether the root's one claim was taken.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Every partition of the claimed register blocks, and the program's rights to its
/// places, the first time it is called; `None` after.
///
/// The PAC is the only code that constructs these blocks: no other crate
/// of an image reaches the claimed words.
pub fn take() -> Option<(ownership::Partitions, Rights<Program>)> {
    if TAKEN.swap(true, Ordering::AcqRel) {
        return None;
    }
    #[expect(
        unsafe_code,
        clippy::disallowed_methods,
        reason = "the PAC root takes its one claim"
    )]
    // SAFETY: `TAKEN` lets this run once per boot, so no other claim of
    // these blocks exists; the generated per-hart `disjoint_blocks` checks
    // prove no two blocks of one hart's context list one word, and no other
    // code of a product image accesses a claimed word (a second block comes
    // only of another `assume_owned`, which is `unsafe`: a probe that makes one
    // answers at its site for each word both reach). A hart-local word is listed once per hart:
    // element `h` of a hart-local part is accessed only on hart `h`, which
    // the HAL's per-hart grant enforces.
    let claims = unsafe { oer_portable_machine_mmio::assume_owned::<ownership::Claims>() };
    #[expect(unsafe_code, reason = "the program's rights begin with its chip")]
    // SAFETY: `TAKEN` lets this run once in the program's life, and no other code
    // begins a series.
    let rights = unsafe { Rights::begin() };
    Some((ownership::partition(claims), rights))
}
