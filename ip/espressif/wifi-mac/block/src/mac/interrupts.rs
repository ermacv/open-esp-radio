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
    /// Those that the MAC's handler serves: a chain's completion and its timeout, a receive with
    /// its two auxiliaries, and the fatal assertion.
    Served,
}

/// Every field of the first bank's enable, in one read-modify-write.
fn enable<P: Placement>(bank: &mut MacWords<P>, causes: Causes) {
    let (served, auxiliary_5, success, auxiliary_24) = match causes {
        Causes::None => (
            false,
            RxAssociatedAuxiliary5::Disabled,
            RxSuccess::Disabled,
            RxAssociatedAuxiliary24::Disabled,
        ),
        Causes::Served => (
            true,
            RxAssociatedAuxiliary5::Enabled,
            RxSuccess::Enabled,
            RxAssociatedAuxiliary24::Enabled,
        ),
    };
    bank.modify_enable(|w| {
        w.set_bits_0_4_opaque(U32::constant::<0>())
            .set_rx_associated_auxiliary_5(auxiliary_5)
            .clear_bit_6_opaque()
            .assign_tx_complete(served)
            .assign_tx_queue_collision(served)
            .set_bits_9_10_opaque(U32::constant::<0>())
            .clear_watchdog()
            .clear_bit_12_opaque()
            .clear_bit_13_opaque()
            .set_rx_success(success)
            .clear_sta_beacon_filter()
            .set_bits_16_18_opaque(U32::constant::<0>())
            .assign_tx_timeout(served)
            .clear_bit_20_opaque()
            .assign_fatal_assertion(served)
            .clear_bit_22_opaque()
            .clear_bit_23_opaque()
            .set_rx_associated_auxiliary_24(auxiliary_24)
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
    pub fn open_interrupts(&mut self) {
        self.close_interrupts();
        enable(&mut self.words, Causes::Served);
        self.words.order(Fence::All);
    }

    /// A measure: which of the raw bits 2, 3, 4 and 9 stand, in bits 0 to 3; they alone are cleared.
    /// Their causes stay closed.
    pub fn take_reception_ends(&mut self) -> u32 {
        let raw = self
            .interrupt_events
            .sample_mac_interrupt_raw()
            .drop_bits_0_1_opaque()
            .drop_bits_5_8_opaque()
            .drop_bits_10_20_opaque()
            .drop_fatal_assertion()
            .drop_bits_22_31_opaque();
        let of = |stands: bool, place: u32| u32::from(stands) << place;
        let ends = of(raw.bit_2_opaque(), 0)
            | of(raw.bit_3_opaque(), 1)
            | of(raw.bit_4_opaque(), 2)
            | of(raw.bit_9_opaque(), 3);
        if ends != 0 {
            self.interrupt_events.acknowledge_mac_interrupt_raw(raw);
        }
        ends
    }

    /// A measure: the two auxiliaries of a receive alone, closed or open, the others as they are.
    pub fn close_auxiliary_causes(&mut self, closed: bool) {
        self.words.modify_enable(|w| {
            w.set_rx_associated_auxiliary_5(if closed {
                RxAssociatedAuxiliary5::Disabled
            } else {
                RxAssociatedAuxiliary5::Enabled
            })
            .set_rx_associated_auxiliary_24(if closed {
                RxAssociatedAuxiliary24::Disabled
            } else {
                RxAssociatedAuxiliary24::Enabled
            });
        });
        self.words.order(Fence::All);
    }

    /// A measure: the cause of a receive alone, closed or open, the others as they are.
    pub fn close_receive_cause(&mut self, closed: bool) {
        self.words.modify_enable(|w| {
            w.set_rx_success(if closed {
                RxSuccess::Disabled
            } else {
                RxSuccess::Enabled
            });
        });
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
