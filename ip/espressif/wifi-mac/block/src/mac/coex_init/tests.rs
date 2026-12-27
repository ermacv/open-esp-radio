//! The cold priorities.

use oer_portable_values_bounded::bits::U32;

use super::{ColdPriorities, Priorities, Pti};
use crate::mac::tests::{read, same};

fn pti(value: u32) -> Pti {
    Pti::new(value).expect("a priority of four bits")
}

/// Every priority another number, in the order they are asked for.
fn cold() -> ColdPriorities {
    ColdPriorities {
        receive_ack: pti(1),
        default: pti(2),
        trigger_based: [3, 4, 5, 6, 7, 8, 9].map(pti),
        beamforming: [10, 11, 12].map(pti),
        multi_target: [13, 14].map(pti),
    }
}

#[test]
fn each_priority_goes_to_its_field_by_an_edge_of_its_own() {
    same(
        |mac| mac.init_priorities(cold()),
        |mac| {
            mac.words.modify_default_control(|w| {
                w.set_bit_5_opaque();
            });
            mac.words.modify_default_control(|w| {
                w.set_default_pti_enable();
            });
            mac.words.modify_rx_pti(|w| {
                w.set_rx_active(U32::constant::<0>());
            });
            mac.words.modify_rx_pti(|w| {
                w.set_rx_ack(U32::constant::<1>());
            });
            mac.words.modify_default_control(|w| {
                w.set_wifi_default_pti(U32::constant::<2>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_0(U32::constant::<3>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_1(U32::constant::<4>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_2(U32::constant::<5>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_3(U32::constant::<6>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_5(U32::constant::<8>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_6(U32::constant::<9>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_tb_4(U32::constant::<7>());
            });
            mac.words.modify_ofdma_tb_and_beamforming(|w| {
                w.set_beamforming_0(U32::constant::<10>());
            });
            mac.words.modify_beamforming(|w| {
                w.set_beamforming_1(U32::constant::<11>());
            });
            mac.words.modify_beamforming(|w| {
                w.set_beamforming_2(U32::constant::<12>());
            });
            mac.words.modify_beamforming(|w| {
                w.set_multi_target_1(U32::constant::<14>());
            });
            mac.words.modify_beamforming(|w| {
                w.set_multi_target_0(U32::constant::<13>());
            });
        },
    );
}

#[test]
fn the_three_priorities_read_as_they_were_given() {
    let given = read(u32::MAX, |mac| {
        mac.init_priorities(cold());
        mac.priorities()
    });
    let expected = Priorities {
        receive: pti(0),
        receive_ack: pti(1),
        default: pti(2),
    };
    assert_eq!(given, expected);
}

#[test]
fn a_priority_has_four_bits() {
    assert_eq!(Pti::new(15).map(Pti::get), Some(15));
    assert_eq!(Pti::new(16), None);
}
