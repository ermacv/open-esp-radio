//! What the MAC is told about Triggers, and what it says of them.

use oer_portable_machine_model::Read;
use oer_portable_machine_model::offset;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{MacHeTbStatistics, MacHeTid};
use crate::mac::tests::{Registers, read_answered, same, stored};
use crate::registers::{
    dictionaries::TriggerBasedTid,
    disable_bitmap,
    ersu_and_vht_control::TbCareCcaAndNav,
    he_default_control::{UlMuDataDisable, UlMuDisable},
    he_obss_narrow_band_ru_control::GlobalDisable,
    rx_trigger, tb_transmission, timing,
};

#[test]
fn the_uplink_s_two_flags_are_two_edges() {
    for uplink in [UlMuDisable::Enabled, UlMuDisable::Disabled] {
        for data in [UlMuDataDisable::Enabled, UlMuDataDisable::Disabled] {
            same(
                |mac| mac.set_he_uplink_multi_user_disable(uplink, data),
                |mac| {
                    let init = &mut mac.he_init_suffix;
                    init.modify_he_default_control(|w| {
                        w.set_ul_mu_disable(uplink);
                    });
                    init.modify_he_default_control(|w| {
                        w.set_ul_mu_data_disable(data);
                    });
                },
            );
        }
    }
}

/// Bits 16 to 23 are the eight identifiers' in their order: over zeros, one
/// store of the identifier's own bit; over ones, of every other.
#[test]
fn each_traffic_identifier_has_its_own_bit() {
    let first = stored(0, |mac| {
        mac.set_he_trigger_based_tid(Index::constant::<0>(), TriggerBasedTid::Enabled);
    });
    let [lowest] = first[..] else {
        panic!("one store");
    };
    assert_eq!(lowest.count_ones(), 1);
    for tid in MacHeTid::every() {
        let bit = lowest << tid.get();
        assert_eq!(
            stored(0, |mac| {
                mac.set_he_trigger_based_tid(tid, TriggerBasedTid::Enabled);
            }),
            [bit]
        );
        assert_eq!(
            stored(u32::MAX, |mac| {
                mac.set_he_trigger_based_tid(tid, TriggerBasedTid::Disabled);
            }),
            [!bit]
        );
    }
}

/// The vendor takes the bits from one read and the rest of the word from
/// another.
#[test]
fn an_identifier_s_change_reads_its_word_twice() {
    same(
        |mac| mac.set_he_trigger_based_tid(Index::constant::<3>(), TriggerBasedTid::Enabled),
        |mac| {
            let status = &mut mac.he_buffer_status;
            status.read_he_buffer_status_control();
            status.modify_he_buffer_status_control(|w| {
                w.set_trigger_based_tid_3_enabled(TriggerBasedTid::Enabled);
            });
        },
    );
}

#[test]
fn the_care_of_the_channel_and_of_the_nav_is_one_edge() {
    for care in [TbCareCcaAndNav::Disabled, TbCareCcaAndNav::Enabled] {
        same(
            |mac| mac.set_he_trigger_based_cca_and_nav_care(care),
            |mac| {
                mac.he_init_suffix.modify_ersu_and_vht_control(|w| {
                    w.set_tb_care_cca_and_nav(care);
                });
            },
        );
    }
}

/// The bitmap is stored whole, its twenty-four bits and the zeros above them;
/// the classes and the whole's own bit are changed one after the other.
#[test]
fn a_narrow_resource_unit_is_refused_and_allowed_by_three_stores() {
    for (state, bitmap, classes) in [
        (
            GlobalDisable::Disabled,
            U32::constant::<0x00ff_ffff>(),
            U32::constant::<0x1f>(),
        ),
        (GlobalDisable::Enabled, U32::ZERO, U32::ZERO),
    ] {
        same(
            |mac| mac.set_he_obss_narrow_band_ru(state),
            |mac| {
                let words = &mut mac.he_obss_narrow_band_ru;
                words.store_disable_bitmap(disable_bitmap::Whole {
                    value: bitmap,
                    bits_24_31_opaque: 0,
                });
                words.modify_he_obss_narrow_band_ru_control(|w| {
                    w.set_class_disable(classes);
                });
                words.modify_he_obss_narrow_band_ru_control(|w| {
                    w.set_global_disable(state);
                });
            },
        );
    }
}

/// Each word answers its own number.
fn numbered(read: &Read) -> u32 {
    if read.offset == offset!(rx_trigger::OFFSET) {
        0x1111
    } else if read.offset == offset!(tb_transmission::OFFSET) {
        0x3333_2222
    } else {
        read.offset
            .get()
            .wrapping_sub(offset!(timing::OFFSET).get())
    }
}

#[test]
fn the_counters_are_read_from_their_words() {
    let counted = read_answered(numbered, |mac| mac.he_trigger_based_statistics());
    let words = read_answered(numbered, |mac| {
        let word = mac.he_tb_statistics.read_tb_transmission();
        (word.count(), word.qos_null_count())
    });
    assert_ne!(words.0, words.1);
    assert_eq!(
        counted,
        MacHeTbStatistics {
            rx_trigger_count: 0x1111,
            transmission_count: words.0,
            qos_null_count: words.1,
        }
    );
}

#[test]
fn the_last_answer_s_four_words_are_read_each_from_its_own() {
    let read = read_answered(numbered, |mac| mac.he_trigger_based_tx_diagnostics());
    let words = read_answered(numbered, |mac: &mut Registers<'_>| {
        let words = &mac.he_tb_diagnostics;
        (
            words.read_timing(),
            words.read_psdu(),
            words.read_he_tb_diagnostics_trigger(),
            words.read_user(),
        )
    });
    assert_eq!((read.timing, read.psdu, read.trigger, read.user), words);
    // Zero, four, eight and twelve octets past the first word.
    assert_eq!(read.timing.tx_time(), 0);
    assert_eq!(read.psdu.psdu_length().get(), 4);
    assert_eq!(read.trigger.tx_20_packet_count().get(), 8);
    assert_eq!(read.user.association_id().get(), 12);
}
