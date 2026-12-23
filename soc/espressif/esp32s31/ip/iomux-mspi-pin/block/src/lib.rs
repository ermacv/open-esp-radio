#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The MSPI pads of the PSRAM, `IOMUX_MSPI_PIN`: the device [`PsramPads`]
//! over the PAC's `IomuxMspiPsramPins` part, the eleven pads of the
//! octal PSRAM (eight data lines, the data strobe, the clock and the chip
//! select).
//!
//! SOURCE: ESP-IDF 4d80c1b2
//! `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:157-185` (pad
//! drive and the data strobe pad); esp-hal 1f646c5
//! `esp-hal/src/psram/oct_hex.rs:258-288` (the same words).

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{instances, iomux_mspi_pin::IomuxMspiPsramPins};

/// The pads' place in the chip: its instance's base.
pub type Placed = At<instances::IomuxMspiPin>;

#[cfg(test)]
mod tests;

/// The pads' drive strength.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:430`
/// (`mspi_timing_ll_pin_drv_set(2)`).
const PAD_DRIVE: U32<3> = U32::constant::<2>();

/// The PSRAM's MSPI pads.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramPads<P: Placement = Placed> {
    words: IomuxMspiPsramPins<P>,
}

impl<P: Placement> PsramPads<P> {
    /// The device over its part, untouched.
    pub const fn new(words: IomuxMspiPsramPins<P>) -> Self {
        Self { words }
    }

    /// Set every pad's drive and power the data strobe's pad.
    pub fn configure(&mut self) {
        let pins = &mut self.words;
        pins.modify_psram_d_pin0(|w| {
            w.set_reg_psram_d_drv(PAD_DRIVE);
        });
        pins.modify_psram_q_pin0(|w| {
            w.set_reg_psram_q_drv(PAD_DRIVE);
        });
        pins.modify_psram_wp_pin0(|w| {
            w.set_reg_psram_wp_drv(PAD_DRIVE);
        });
        pins.modify_psram_hold_pin0(|w| {
            w.set_reg_psram_hold_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq4_pin0(|w| {
            w.set_reg_psram_dq4_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq5_pin0(|w| {
            w.set_reg_psram_dq5_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq6_pin0(|w| {
            w.set_reg_psram_dq6_drv(PAD_DRIVE);
        });
        pins.modify_psram_dq7_pin0(|w| {
            w.set_reg_psram_dq7_drv(PAD_DRIVE);
        });
        pins.modify_psram_dqs_0_pin0(|w| {
            w.set_reg_psram_dqs_0_drv(PAD_DRIVE)
                .set_reg_psram_dqs_0_xpd();
        });
        pins.modify_psram_ck_pin0(|w| {
            w.set_reg_psram_ck_drv(PAD_DRIVE);
        });
        pins.modify_psram_cs_pin0(|w| {
            w.set_reg_psram_cs_drv(PAD_DRIVE);
        });
    }
}
