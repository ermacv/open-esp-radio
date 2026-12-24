//! The HE initialization's suffix and the two leaves beside it: every edge, one
//! after another.

use oer_portable_machine_model::{Read, offset};
use oer_portable_values_bounded::{Index, bits::U32};

use super::{MINIMUM_TX_POWER_DBM, MINIMUM_TX_POWER_HIGH, MINIMUM_TX_POWER_LOW};
use crate::mac::tests::{Registers, same, same_answered, stored};
use crate::registers::{
    self,
    dictionaries::ErsuAckRate,
    ersu_and_vht_control::{AutoAckAllowErsu, BsrAciHighComparisonMethod},
    multi_bssid_control,
    protection::SoftwareCts,
};

/// What the word of the multiple BSSIDs reads at the suffix's two questions.
#[derive(Clone, Copy)]
struct Guards {
    co_hosted: bool,
    multi_bssid: bool,
}

/// The suffix, its two questions answered by `guards`.
fn suffix(mac: &mut Registers<'_>, guards: Guards) {
    let init = &mut mac.he_init_suffix;
    init.modify_ersu_and_vht_control(|w| {
        w.set_auto_ack_allow_ersu(AutoAckAllowErsu::Allowed);
    });
    init.modify_ersu_ack_rate(|w| {
        w.set_rate_0(ErsuAckRate::Ordinary.into());
    });
    init.modify_ersu_ack_rate(|w| {
        w.set_rate_1(ErsuAckRate::Ordinary.into());
    });
    init.modify_ersu_ack_rate(|w| {
        w.set_rate_2(ErsuAckRate::Ordinary.into());
    });
    init.modify_ersu_ack_rate(|w| {
        w.set_rate_3(ErsuAckRate::Ordinary.into());
    });
    init.modify_he_default_control(|w| {
        w.set_mpdu_length_offset(U32::constant::<0x17c>());
    });
    init.clear_he_mpdu_length_links();
    // Physical protection words are traversed high-to-low.
    for physical in [
        Index::<4>::constant::<3>(),
        Index::constant::<2>(),
        Index::constant::<1>(),
        Index::constant::<0>(),
    ] {
        mac.tx_queue_control.modify_protection(physical, |w| {
            w.set_software_cts(SoftwareCts::None);
        });
    }
    mac.txrx_prefix.modify_mode_control(|w| {
        w.set_bit_2_opaque();
    });
    let init = &mut mac.he_init_suffix;
    init.modify_he_init_suffix_shared_enable_control(|w| {
        w.set_bit_31_opaque();
    });
    init.modify_he_init_suffix_feature_edges(|w| {
        w.set_enable_1();
    });
    init.modify_he_init_suffix_feature_edges(|w| {
        w.set_enable_0();
    });
    init.modify_tx_mode_control(|w| {
        w.set_beacon_filter_frame_crc_state(U32::constant::<1>());
    });
    init.modify_broadcast_ru_low(|w| {
        w.set_enable();
    });
    init.modify_broadcast_ru_low(|w| {
        w.set_value(U32::constant::<0x7fd>());
    });
    init.modify_broadcast_ru_high(|w| {
        w.set_low_enable();
    });
    init.modify_broadcast_ru_high(|w| {
        w.set_low_value(U32::constant::<0>());
    });
    init.modify_broadcast_ru_high(|w| {
        w.set_high_enable();
    });
    init.modify_broadcast_ru_high(|w| {
        w.set_high_value(U32::constant::<0>());
    });
    init.modify_uora_control(|w| {
        w.set_low_window(U32::constant::<7>());
    });
    init.modify_uora_control(|w| {
        w.set_high_window(U32::constant::<31>());
    });
    init.modify_dump_complete_hesigb(|w| {
        w.clear_enable();
    });
    init.modify_ersu_and_vht_control(|w| {
        w.clear_vht_bw_signaling_rts();
    });
    init.modify_multi_bssid_control(|w| {
        w.clear_multi_bssid_enable();
    });
    init.modify_multi_bssid_control(|w| {
        w.clear_co_hosted_enable();
    });
    let read = init.read_multi_bssid_control();
    assert_eq!(read.co_hosted_enable(), guards.co_hosted);
    if !guards.co_hosted {
        init.modify_multi_bssid_control(|w| {
            w.clear_multi_bssid_enable();
        });
        init.modify_multi_bssid_control(|w| {
            w.set_multi_bssid_mask(0xff);
        });
        init.modify_multi_bssid_control(|w| {
            w.set_bssid_byte_5(0);
        });
        init.modify_multi_bssid_high(|w| {
            w.set_bssid_index(0);
        });
        for physical in [
            Index::<8>::constant::<7>(),
            Index::constant::<6>(),
            Index::constant::<5>(),
            Index::constant::<4>(),
            Index::constant::<3>(),
            Index::constant::<2>(),
            Index::constant::<1>(),
            Index::constant::<0>(),
        ] {
            init.modify_queue_control(physical, |w| {
                w.clear_qos_null_to_translated_bss();
            });
        }
    }
    let read = init.read_multi_bssid_control();
    assert_eq!(read.multi_bssid_enable(), guards.multi_bssid);
    if !guards.multi_bssid {
        init.modify_multi_bssid_control(|w| {
            w.clear_co_hosted_enable();
        });
        init.modify_multi_bssid_control(|w| {
            w.set_multi_bssid_mask(0xff);
        });
    }
}

/// The edges before the questions cleared both bits: a word that keeps what is
/// written answers no.
#[test]
fn the_suffix_makes_every_edge_and_asks_twice() {
    let neither = Guards {
        co_hosted: false,
        multi_bssid: false,
    };
    same(|mac| mac.init_he_suffix(), |mac| suffix(mac, neither));
}

fn is_multi_bssid(read: &Read) -> bool {
    read.offset == offset!(multi_bssid_control::OFFSET)
}

/// A MAC that holds either bit against the clear is not told the rest of that
/// leaf.
#[test]
fn a_bit_that_stays_leaves_its_leaf_out() {
    let (co_hosted, multi_bssid) = (
        |read: &Read| {
            let set = if is_multi_bssid(read) {
                multi_bssid_control::CO_HOSTED_ENABLE_MASK
            } else {
                0
            };
            read.written() | set
        },
        |read: &Read| {
            let set = if is_multi_bssid(read) {
                multi_bssid_control::MULTI_BSSID_ENABLE_MASK
            } else {
                0
            };
            read.written() | set
        },
    );
    same_answered(
        co_hosted,
        |mac| mac.init_he_suffix(),
        |mac| {
            let guards = Guards {
                co_hosted: true,
                multi_bssid: false,
            };
            suffix(mac, guards);
        },
    );
    same_answered(
        multi_bssid,
        |mac| mac.init_he_suffix(),
        |mac| {
            let guards = Guards {
                co_hosted: false,
                multi_bssid: true,
            };
            suffix(mac, guards);
        },
    );
}

/// Each link word is stored whole, the bits no field names with it.
#[test]
fn every_link_word_is_stored_as_zero() {
    let links = registers::he_scratch::COUNT;
    let stored = stored(u32::MAX, |mac| {
        mac.he_init_suffix.clear_he_mpdu_length_links()
    });
    assert_eq!(stored, std::vec![0; links]);
}

#[test]
fn the_buffer_status_report_s_leaf_makes_its_eight_edges() {
    same(
        |mac| mac.init_buffer_status_report(),
        |mac| {
            let init = &mut mac.he_init_suffix;
            init.modify_ersu_and_vht_control(|w| {
                w.set_bsr_enable();
            });
            init.modify_he_default_control(|w| {
                w.set_bsr_update_enable();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.set_ignore_valid_edca();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.set_ignore_valid_tb();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.set_qos_data_update_bsr();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.clear_preac_no_resource_enable_bsr();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.clear_ac_empty_single_bsr();
            });
            init.modify_ersu_and_vht_control(|w| {
                w.set_bsr_aci_high_comparison_method(BsrAciHighComparisonMethod::Method1.into());
            });
        },
    );
}

/// Allowed, it takes its four rates by four edges, each an octet of `0x80`.
#[test]
fn the_extended_range_allowed_takes_its_rates_again_and_refused_none() {
    same(
        |mac| mac.set_extended_range_single_user(AutoAckAllowErsu::Allowed),
        |mac| {
            let init = &mut mac.he_init_suffix;
            init.modify_ersu_and_vht_control(|w| {
                w.set_auto_ack_allow_ersu(AutoAckAllowErsu::Allowed);
            });
            init.modify_ersu_ack_rate(|w| {
                w.set_rate_0(0x80);
            });
            init.modify_ersu_ack_rate(|w| {
                w.set_rate_1(0x80);
            });
            init.modify_ersu_ack_rate(|w| {
                w.set_rate_2(0x80);
            });
            init.modify_ersu_ack_rate(|w| {
                w.set_rate_3(0x80);
            });
        },
    );
    same(
        |mac| mac.set_extended_range_single_user(AutoAckAllowErsu::Disallowed),
        |mac| {
            mac.he_init_suffix.modify_ersu_and_vht_control(|w| {
                w.set_auto_ack_allow_ersu(AutoAckAllowErsu::Disallowed);
            });
        },
    );
}

/// Six bits of minus eleven: 0b11_0101.
#[test]
fn the_least_power_is_its_six_bits() {
    assert_eq!(MINIMUM_TX_POWER_DBM, -11);
    assert_eq!(MINIMUM_TX_POWER_LOW.get(), 0b0101);
    assert_eq!(MINIMUM_TX_POWER_HIGH.get(), 0b11);
}
