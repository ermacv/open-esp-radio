#![expect(
    clippy::fn_params_excessive_bools,
    reason = "generated: a field setter's one bool parameter is the bit's value"
)]
//! The ESP32-S31 PAC: the exact hardware model generated from the chip's
//! register model (`chips/esp32s31/registers/`) by `cargo registers
//! generate`, and the root that takes every claimed part once.
//!
//! The generated module holds the typed register blocks with their field
//! accessors by class, value domains, typed DMA pointers, the interrupt
//! sources, the instances' bases, the ownership parts and partitions, the
//! memory layouts and the analog-I2C dictionary. It has no logic: every
//! sequence, poll and policy over it is the HAL's.
//!
//! The field values are `oer_portable_bounded::bits` numbers;
//! `oer-portable-mmio` has no value type of its own:
//!
//! ```compile_fail,E0412
//! let field: oer_portable_mmio::Bits<4>;
//! ```
//!
//! T0's movable program part cannot acknowledge the permanent IRQ owner's cause:
//!
//! ```compile_fail,E0599
//! # use oer_chips_esp32s31_pac::timg::Timg0Timer0;
//! fn clear(mut timer: Timg0Timer0) {
//!     timer.trigger_int_clr_timers_t0_int_clr();
//! }
//! ```
//!
//! The timer partition cannot reset the group and re-enable its watchdog:
//!
//! ```compile_fail,E0609
//! # use oer_chips_esp32s31_pac::ownership::TimerGroup0Peripherals;
//! fn reset(mut timer: TimerGroup0Peripherals) {
//!     timer.hp_sys_clkrst_timg0.modify_timergrp0_ctrl0(|w| {
//!         w.set_reg_timergrp0_rst_en(true);
//!     });
//! }
//! ```
//!
//! The permanent IRQ part cannot change the movable program owner's enable:
//!
//! ```compile_fail,E0599
//! # use oer_chips_esp32s31_pac::timg::Timg0InterruptBank;
//! fn enable(mut irq: Timg0InterruptBank) {
//!     irq.modify_int_ena_timers(|w| { w.set_t0_int_ena(true); });
//! }
//! ```
//!
//! The split CLR word exposes only T0's strobe:
//!
//! ```compile_fail,E0599
//! # use oer_chips_esp32s31_pac::timg::Timg0InterruptBank;
//! fn clear_watchdog(mut bank: Timg0InterruptBank) {
//!     bank.trigger_int_clr_timers_wdt_int_clr();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! # use oer_chips_esp32s31_pac::timg::Timg0InterruptBank;
//! fn clear_timer1(mut bank: Timg0InterruptBank) {
//!     bank.trigger_int_clr_timers_t1_int_clr();
//! }
//! ```
//!
//! PMU wake observations grant no enable writes or pending acknowledgement.
//! The radio clock/power owner has no access to these wake words.
//!
//! ```
//! fn observe(wake: &oer_chips_esp32s31_pac::pmu::PmuWakeStatus) -> bool {
//!     wake.read_hp_int_ena().soc_wakeup_int_ena()
//! }
//! ```
//!
//! ```compile_fail
//! fn change(wake: &mut oer_chips_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_hp_int_ena(|_| {});
//! }
//! ```
//!
//! ```compile_fail
//! fn change(wake: &mut oer_chips_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_lp_int_ena(|_| {});
//! }
//! ```
//!
//! ```compile_fail
//! fn acknowledge(
//!     wake: &mut oer_chips_esp32s31_pac::pmu::PmuWakeStatus,
//!     sample: oer_chips_esp32s31_pac::pmu::int_raw::Snapshot,
//! ) {
//!     wake.acknowledge_int_raw(sample);
//! }
//! ```
//!
//! ```compile_fail
//! fn acknowledge(
//!     wake: &mut oer_chips_esp32s31_pac::pmu::PmuWakeStatus,
//!     sample: oer_chips_esp32s31_pac::pmu::lp_int_raw::Snapshot,
//! ) {
//!     wake.acknowledge_lp_int_raw(sample);
//! }
//! ```
//!
//! ```compile_fail
//! fn observe(radio: &oer_chips_esp32s31_pac::pmu::PmuRadio) {
//!     let _ = radio.read_hp_int_ena();
//! }
//! ```
//!
//! Modem wake-route observation is independent of clock configuration and
//! grants no write to the inherited wake enables.
//!
//! ```
//! fn observe(wake: &oer_chips_esp32s31_pac::modem_lpcon::ModemWakeStatus) -> bool {
//!     wake.read_modem_intr_wakeup_conf().lp_timer_intr_wakeup_en()
//! }
//! ```
//!
//! ```compile_fail,E0599
//! fn change(wake: &mut oer_chips_esp32s31_pac::modem_lpcon::ModemWakeStatus) {
//!     wake.modify_modem_intr_wakeup_conf(|_| {});
//! }
//! ```
//!
//! ```compile_fail,E0599
//! fn change(wake: &mut oer_chips_esp32s31_pac::pmu::PmuWakeStatus) {
//!     wake.modify_slp_wakeup_cntl2(|_| {});
//! }
//! ```

#![no_std]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

#[cfg(test)]
extern crate std;

mod generated;

/// The word of a memory layout's image, as the hardware reads it: read by
/// probes and tests alone, which allow it at their sites; the root
/// `clippy.toml` bans the method for the product, which reads an image by
/// its fields. No image is made from a word outside this crate, neither by
/// its constructor:
///
/// ```compile_fail,E0423
/// use oer_chips_esp32s31_pac::layouts::WifiRxDmaDescriptorControl;
/// let _made = WifiRxDmaDescriptorControl(0);
/// ```
///
/// nor by a conversion:
///
/// ```compile_fail,E0599
/// use oer_chips_esp32s31_pac::layouts::WifiRxDmaDescriptorControl;
/// let _made = WifiRxDmaDescriptorControl::from_bits(0);
/// ```
pub trait LayoutWord {
    /// The image's raw word.
    type Word;

    /// The word.
    fn word(self) -> Self::Word;
}

pub use generated::*;

use core::sync::atomic::{AtomicBool, Ordering};

/// Whether the root's one claim was taken.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Every partition of the claimed register blocks, the first time it is
/// called; `None` after.
///
/// The PAC is the only code that constructs these blocks: no other crate
/// of an image reaches the claimed words.
pub fn take() -> Option<ownership::Partitions> {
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
    // code of an image accesses a claimed word (the PAC is the only
    // constructor of a block). A hart-local word is listed once per hart:
    // element `h` of a hart-local part is accessed only on hart `h`, which
    // the HAL's per-hart grant enforces.
    let claims = unsafe { oer_portable_mmio::assume_owned::<ownership::Claims>() };
    Some(ownership::partition(claims))
}
