//! The MAC's two interrupt banks, as its owner opens and closes them.
//!
//! Each enable is one constant from a start to a stop, and zero outside. Alone they let
//! nobody in: the way to a handler is the enable byte of its line, which is another's. The
//! first bank's raw, status and clear words are its handler's too.

use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_values_bounded::bits::U32;

use super::Mac;
use crate::registers::{
    MacWords,
    enable::{RxAssociatedAuxiliary5, RxAssociatedAuxiliary24, RxSuccess},
};

/// What the first bank's enable holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Causes {
    /// None.
    None,
    /// Those that the MAC's handler serves: a chain's completion and its timeout, a receive, and the
    /// fatal assertion.
    Served,
}

/// Every field of the first bank's enable, in one read-modify-write.
fn enable<P: Placement>(bank: &mut MacWords<P>, causes: Causes) {
    let (served, last, counted) = match causes {
        Causes::None => (
            false,
            RxAssociatedAuxiliary5::Disabled,
            RxAssociatedAuxiliary24::Disabled,
        ),
        Causes::Served => (
            true,
            RxAssociatedAuxiliary5::Enabled,
            RxAssociatedAuxiliary24::Enabled,
        ),
    };
    bank.modify_enable(|w| {
        w.set_bits_0_4_opaque(U32::constant::<0>())
            .set_rx_associated_auxiliary_5(last)
            .clear_bit_6_opaque()
            .assign_tx_complete(served)
            .assign_tx_queue_collision(served)
            .set_bits_9_10_opaque(U32::constant::<0>())
            .clear_watchdog()
            .clear_bit_12_opaque()
            .clear_bit_13_opaque()
            .set_rx_success(RxSuccess::Disabled)
            .clear_sta_beacon_filter()
            .set_bits_16_18_opaque(U32::constant::<0>())
            .assign_tx_timeout(served)
            .clear_bit_20_opaque()
            .assign_fatal_assertion(served)
            .clear_bit_22_opaque()
            .clear_bit_23_opaque()
            .set_rx_associated_auxiliary_24(counted)
            .set_bits_25_26_opaque(U32::constant::<0>())
            .clear_wdev_timer_0()
            .clear_wdev_timer_1()
            .set_bits_29_31_opaque(U32::constant::<0>());
    });
}

impl<P: Placement> Mac<P> {
    /// Open the first bank for the causes that its handler serves, both banks closed and cleared
    /// before it ([`Self::close_interrupts`]). The second bank stays closed.
    ///
    /// A departure from the vendor, by decision: a start opens no cause that nobody serves. The
    /// vendor's `hal_init` opens bits 6, 11, 23, 27 and 28 of the first bank besides
    /// (`BLOB_LIBPP_HAL_INIT_MASK_20261224`), and its `hal_he_init` the BSS color's collision in the
    /// second (`BLOB_LIBPP_HAL_HE_INIT_PREFIX`), which raises the first bank's source
    /// (`HW_WIFIMAC_SECOND_BANK_RAISES_THE_FIRST_S_SOURCE_20261225`).
    ///
    /// DEPARTURE: the vendor's handler (`wDev_ProcessFiq`) serves a receive by its success, bit 14, and
    /// clears 5 and 24 for nobody. Ours has 5 and 24 open and 14 closed. 24 rises at each so many units
    /// of a PPDU (`RX_CSI_CONTROL.RX_UNITS_PER_INTERRUPT`) and at the end of an A-MPDU with units that no
    /// rise told of, also where its last one was lost; 5 rises at the last unit of every PPDU that came
    /// whole to its end. 14 rises with them and **once more behind the BlockAck**, where nothing is left:
    /// a pass of the level for nothing for each PPDU. By the owner's word, 2026-12-29.
    /// Of HE SU 24 tells alone, at the end of a PPDU of one frame too.
    /// SOURCE: `HW_WIFIMAC_RECEIVE_BY_5_AND_24_20261229`, `HW_WIFIMAC_HE_RECEIVE_BY_24_20261230`.
    pub fn open_interrupts(&mut self) {
        self.close_interrupts();
        enable(&mut self.words, Causes::Served);
        self.words.order(Fence::All);
    }

    /// Close both banks and clear what stands in them: both enables zero, then one sample of the
    /// first bank's RAW, which no enable hides anything of, stored into its clear word, and the
    /// second bank's one cause cleared by a store of its bit alone. What rises behind the sample
    /// stays in RAW, closed.
    ///
    /// SOURCE(esp32s31): `BLOB_LIBPP_HAL_DISABLE_MAC` for the zero;
    /// `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225` for the clears.
    pub fn close_interrupts(&mut self) {
        enable(&mut self.words, Causes::None);
        self.words.modify_interrupt_1_enable(|w| {
            w.clear_bss_color_collision_enable();
        });
        self.words.order(Fence::All);
        let standing = self.interrupt_events.sample_mac_interrupt_raw();
        self.interrupt_events
            .acknowledge_mac_interrupt_raw(standing);
        self.second_interrupt_events
            .trigger_interrupt_1_clear_bss_color();
        self.interrupt_events.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
