//! The two banks' constants and the order in which they close, clear and open.

use oer_portable_machine_mmio::Fence;
use oer_portable_machine_model::Read;

use crate::mac::tests::{Registers, same, same_answered, stored};
use crate::registers::{enable, interrupt_1_clear};

/// What stands in the first bank as it closes.
const STANDING: u32 = 0x0020_401c;

/// A word answers what was written, and RAW what stands.
fn standing(read: &Read) -> u32 {
    if read.offset.get() as usize == crate::registers::raw::OFFSET {
        STANDING
    } else {
        read.written()
    }
}

fn close(mac: &mut Registers<'_>) {
    mac.interrupt_enable.modify_enable(clear_all);
    mac.second_interrupt_enable.modify_interrupt_1_enable(|w| {
        w.clear_bss_color_collision_enable();
    });
    mac.interrupt_enable.order(Fence::All);
    let standing = mac.interrupt_events.sample_mac_interrupt_raw();
    mac.interrupt_events.acknowledge_mac_interrupt_raw(standing);
    mac.second_interrupt_events
        .trigger_interrupt_1_clear_bss_color();
    mac.interrupt_events.order(Fence::All);
}

fn clear_all(w: &mut enable::W) {
    use oer_portable_values_bounded::bits::U32;
    w.set_bits_0_4_opaque(U32::constant::<0>())
        .set_rx_associated_auxiliary_5(enable::RxAssociatedAuxiliary5::Disabled)
        .clear_bit_6_opaque()
        .clear_tx_complete()
        .clear_tx_queue_collision()
        .set_bits_9_10_opaque(U32::constant::<0>())
        .clear_watchdog()
        .clear_bit_12_opaque()
        .clear_bit_13_opaque()
        .set_rx_success(enable::RxSuccess::Disabled)
        .clear_sta_beacon_filter()
        .set_bits_16_18_opaque(U32::constant::<0>())
        .clear_tx_timeout()
        .clear_bit_20_opaque()
        .clear_fatal_assertion()
        .clear_bit_22_opaque()
        .clear_bit_23_opaque()
        .set_rx_associated_auxiliary_24(enable::RxAssociatedAuxiliary24::Disabled)
        .set_bits_25_26_opaque(U32::constant::<0>())
        .clear_wdev_timer_0()
        .clear_wdev_timer_1()
        .set_bits_29_31_opaque(U32::constant::<0>());
}

/// The enables go first, then what stands is cleared by its own sample, and the second bank's
/// cause by its bit alone.
#[test]
fn a_close_masks_both_banks_and_clears_what_stands() {
    same_answered(standing, |mac| mac.close_interrupts(), close);
}

/// An opening closes both banks first; then the seven causes with a handler, and no other.
#[test]
fn an_opening_opens_the_served_causes_alone() {
    let served = |mac: &mut Registers<'_>| {
        close(mac);
        mac.interrupt_enable.modify_enable(|w| {
            clear_all(w);
            w.set_rx_associated_auxiliary_5(enable::RxAssociatedAuxiliary5::Enabled)
                .set_tx_complete()
                .set_tx_queue_collision()
                .set_rx_success(enable::RxSuccess::Enabled)
                .set_tx_timeout()
                .set_fatal_assertion()
                .set_rx_associated_auxiliary_24(enable::RxAssociatedAuxiliary24::Enabled);
        });
        mac.interrupt_enable.order(Fence::All);
    };
    same(|mac| mac.open_interrupts(), served);
    for fill in [0, u32::MAX] {
        let stored = stored(fill, |mac| mac.open_interrupts());
        let color = interrupt_1_clear::BSS_COLOR_MASK;
        assert_eq!(
            (
                stored.first(),
                stored.get(3),
                stored.last().map(|w| w.count_ones())
            ),
            (Some(&0), Some(&color), Some(7)),
            "over {fill:#x}"
        );
    }
}
