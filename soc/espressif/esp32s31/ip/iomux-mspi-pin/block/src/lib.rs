#![no_std]
#![forbid(unsafe_code)]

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
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_pac::{
    instances,
    iomux_mspi_pin::{IomuxMspiPsramPins, psram_dqs_0_pin0::RegPsramDqs0Phase},
};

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

/// The drive strength that the chip's reset leaves every pad at, by the register model's reset words.
const RESET_DRIVE: U32<3> = U32::constant::<4>();

/// Whether the pads keep their level or follow the controllers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadHold {
    Held,
    Following,
}

/// The power of the data strobe's pad.
#[derive(Clone, Copy, Eq, PartialEq)]
enum StrobePad {
    Powered,
    Unpowered,
}

/// The points of the walk ([`ReadPoint`]).
pub const READ_POINTS: usize = 31;

/// Where in the die's data the port reads: a point of the vendor's walk over
/// the pads' delays. Below [`Self::UNDELAYED`] the read strobe is delayed, by
/// a step a point; above it every other pad is, the clock's and the chip
/// select's too. Never both.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_PSRAM_READ_POINT.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ReadPoint(Index<READ_POINTS>);

impl ReadPoint {
    /// The most steps a pad is delayed by.
    const MOST: u32 = 15;

    /// No pad delayed: the middle of the walk.
    pub const UNDELAYED: Self = Self(Index::constant::<15>());

    pub const fn new(number: Index<READ_POINTS>) -> Self {
        Self(number)
    }

    /// The point's number in the walk.
    pub const fn number(self) -> Index<READ_POINTS> {
        self.0
    }

    /// Every point, from the strobe delayed the most to the data.
    pub fn walk() -> impl Iterator<Item = Self> {
        Index::every().map(Self)
    }

    /// The steps the strobe is delayed by.
    const fn strobe(self) -> U32<4> {
        U32::field::<0>(Self::MOST.saturating_sub(self.0.to_u32()))
    }

    /// The steps every other pad is delayed by.
    const fn others(self) -> U32<4> {
        U32::field::<0>(self.0.to_u32().saturating_sub(Self::MOST))
    }
}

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
        self.drive(PAD_DRIVE, StrobePad::Powered);
    }

    /// The pads as the chip's reset leaves them: no delay, the reset's drive, the strobe's pad without
    /// power. The PSRAM and its controller are at rest.
    pub fn rest(&mut self) {
        self.read_at(ReadPoint::UNDELAYED);
        self.drive(RESET_DRIVE, StrobePad::Unpowered);
    }

    /// MEASURE: how many pads are held, how many have the reset's drive and no delay, and whether the strobe has
    /// its power, read back.
    pub fn stand(&self) -> (u32, u32, bool) {
        macro_rules! count {
            ($($read:ident $hold:ident $drive:ident $delay:ident;)+) => {{
                let mut count = (0_u32, 0_u32);
                $(
                    let pad = self.words.$read();
                    count.0 = count.0.saturating_add(u32::from(pad.$hold()));
                    let reset = pad.$drive().get() == RESET_DRIVE.get() && pad.$delay().get() == 0;
                    count.1 = count.1.saturating_add(u32::from(reset));
                )+
                count
            }};
        }
        let (held, reset) = count! {
            read_psram_d_pin0 reg_psram_d_hold reg_psram_d_drv reg_psram_d_dlc;
            read_psram_q_pin0 reg_psram_q_hold reg_psram_q_drv reg_psram_q_dlc;
            read_psram_wp_pin0 reg_psram_wp_hold reg_psram_wp_drv reg_psram_wp_dlc;
            read_psram_hold_pin0 reg_psram_hold_hold reg_psram_hold_drv reg_psram_hold_dlc;
            read_psram_dq4_pin0 reg_psram_dq4_hold reg_psram_dq4_drv reg_psram_dq4_dlc;
            read_psram_dq5_pin0 reg_psram_dq5_hold reg_psram_dq5_drv reg_psram_dq5_dlc;
            read_psram_dq6_pin0 reg_psram_dq6_hold reg_psram_dq6_drv reg_psram_dq6_dlc;
            read_psram_dq7_pin0 reg_psram_dq7_hold reg_psram_dq7_drv reg_psram_dq7_dlc;
            read_psram_dqs_0_pin0 reg_psram_dqs_hold reg_psram_dqs_0_drv reg_psram_dqs_0_delay_90;
            read_psram_ck_pin0 reg_psram_ck_hold reg_psram_ck_drv reg_psram_ck_dlc;
            read_psram_cs_pin0 reg_psram_cs_hold reg_psram_cs_drv reg_psram_cs_dlc;
        };
        (
            held,
            reset,
            self.words.read_psram_dqs_0_pin0().reg_psram_dqs_0_xpd(),
        )
    }

    /// Hold every pad at what it drives now, whatever the controllers do, or let it follow them again.
    ///
    /// SOURCE: ESP-IDF v6.1 `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:313-345`
    /// (`mspi_ll_psram_hold_all_pins`, `mspi_ll_psram_unhold_all_pins`: the same bits in the same order).
    pub fn hold(&mut self, hold: PadHold) {
        let held = hold == PadHold::Held;
        let pins = &mut self.words;
        pins.modify_psram_d_pin0(|w| {
            w.assign_reg_psram_d_hold(held);
        });
        pins.modify_psram_q_pin0(|w| {
            w.assign_reg_psram_q_hold(held);
        });
        pins.modify_psram_wp_pin0(|w| {
            w.assign_reg_psram_wp_hold(held);
        });
        pins.modify_psram_hold_pin0(|w| {
            w.assign_reg_psram_hold_hold(held);
        });
        pins.modify_psram_dq4_pin0(|w| {
            w.assign_reg_psram_dq4_hold(held);
        });
        pins.modify_psram_dq5_pin0(|w| {
            w.assign_reg_psram_dq5_hold(held);
        });
        pins.modify_psram_dq6_pin0(|w| {
            w.assign_reg_psram_dq6_hold(held);
        });
        pins.modify_psram_dq7_pin0(|w| {
            w.assign_reg_psram_dq7_hold(held);
        });
        pins.modify_psram_dqs_0_pin0(|w| {
            w.assign_reg_psram_dqs_hold(held);
        });
        pins.modify_psram_ck_pin0(|w| {
            w.assign_reg_psram_ck_hold(held);
        });
        pins.modify_psram_cs_pin0(|w| {
            w.assign_reg_psram_cs_hold(held);
        });
    }

    fn drive(&mut self, drive: U32<3>, strobe: StrobePad) {
        let pins = &mut self.words;
        pins.modify_psram_d_pin0(|w| {
            w.set_reg_psram_d_drv(drive);
        });
        pins.modify_psram_q_pin0(|w| {
            w.set_reg_psram_q_drv(drive);
        });
        pins.modify_psram_wp_pin0(|w| {
            w.set_reg_psram_wp_drv(drive);
        });
        pins.modify_psram_hold_pin0(|w| {
            w.set_reg_psram_hold_drv(drive);
        });
        pins.modify_psram_dq4_pin0(|w| {
            w.set_reg_psram_dq4_drv(drive);
        });
        pins.modify_psram_dq5_pin0(|w| {
            w.set_reg_psram_dq5_drv(drive);
        });
        pins.modify_psram_dq6_pin0(|w| {
            w.set_reg_psram_dq6_drv(drive);
        });
        pins.modify_psram_dq7_pin0(|w| {
            w.set_reg_psram_dq7_drv(drive);
        });
        pins.modify_psram_dqs_0_pin0(|w| {
            w.set_reg_psram_dqs_0_drv(drive)
                .assign_reg_psram_dqs_0_xpd(strobe == StrobePad::Powered);
        });
        pins.modify_psram_ck_pin0(|w| {
            w.set_reg_psram_ck_drv(drive);
        });
        pins.modify_psram_cs_pin0(|w| {
            w.set_reg_psram_cs_drv(drive);
        });
    }

    /// Read at `point`, the strobe at its phase of 67.5 degrees, which is the
    /// one the vendor's search keeps where the point without a delay reads
    /// right. Nothing reads or writes the PSRAM meanwhile, and the first read behind it may
    /// be wrong: who calls this makes one for nothing
    /// (HW_S31_PSRAM_READ_BEHIND_A_CHANGE_20261227).
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_PSRAM_READ_POINT;
    /// HW_S31_PSRAM_READ_WINDOW_20261225 (another phase only moves the run of
    /// the points that read right).
    pub fn read_at(&mut self, point: ReadPoint) {
        let (strobe, others) = (point.strobe(), point.others());
        let pins = &mut self.words;
        pins.modify_psram_dqs_0_pin0(|w| {
            w.set_reg_psram_dqs_0_phase(RegPsramDqs0Phase::Deg67)
                .set_reg_psram_dqs_0_delay_90(strobe)
                .set_reg_psram_dqs_0_delay_270(strobe);
        });
        pins.modify_psram_d_pin0(|w| {
            w.set_reg_psram_d_dlc(others);
        });
        pins.modify_psram_q_pin0(|w| {
            w.set_reg_psram_q_dlc(others);
        });
        pins.modify_psram_wp_pin0(|w| {
            w.set_reg_psram_wp_dlc(others);
        });
        pins.modify_psram_hold_pin0(|w| {
            w.set_reg_psram_hold_dlc(others);
        });
        pins.modify_psram_dq4_pin0(|w| {
            w.set_reg_psram_dq4_dlc(others);
        });
        pins.modify_psram_dq5_pin0(|w| {
            w.set_reg_psram_dq5_dlc(others);
        });
        pins.modify_psram_dq6_pin0(|w| {
            w.set_reg_psram_dq6_dlc(others);
        });
        pins.modify_psram_dq7_pin0(|w| {
            w.set_reg_psram_dq7_dlc(others);
        });
        pins.modify_psram_ck_pin0(|w| {
            w.set_reg_psram_ck_dlc(others);
        });
        pins.modify_psram_cs_pin0(|w| {
            w.set_reg_psram_cs_dlc(others);
        });
    }
}
