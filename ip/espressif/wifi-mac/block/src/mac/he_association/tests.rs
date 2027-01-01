//! The HE20 association's connection, installation and removal.

use crate::receive::tests::Unit;
use core::cell::RefCell;
use std::collections::BTreeMap;

use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Unmarked, Write, offset};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{
    MacAssociationId, MacBssidSet, MacHeAssociation, MacHeDefaultPacketExtension, MacHeNetwork,
    MacHePacketPadding, MacHePacketPaddings, MacHePeerConfig, MacMinimumMpduStartSpacing,
};
use crate::mac::tests::{Registers, same};
use crate::mac::{Mac, MacBeamformingReportRate, MacHeBssColor};
use crate::registers::{
    bf_report_rate, broadcast_ru_high, broadcast_ru_low, bssid_high,
    dictionaries::{BfReportSignalMode, ErsuAckRate, TriggerBasedTid},
    ersu_ack_rate, ersu_and_vht_control,
    ersu_and_vht_control::AutoAckAllowErsu,
    he_buffer_status_control, he_default_control, he_packet_padding, he_rts_control,
    multi_bssid_control::{self, BssColorEnable, PartialBssColorEnable},
    multi_bssid_high, qos_null_translation_control, queue_control, rx_field_control,
    rx_power_save_control,
};

const COLOR: U32<6> = U32::constant::<0x2a>();
const ASSOCIATION: U32<11> = U32::constant::<0x123>();
const SPACING: U32<3> = U32::constant::<5>();

fn association() -> MacHeAssociation {
    MacHeAssociation {
        peer: MacHePeerConfig {
            packet_padding: MacHePacketPaddings::all(MacHePacketPadding::Us16),
            default_packet_extension: MacHeDefaultPacketExtension::Us16,
            bss_color: MacHeBssColor::from_bits(COLOR),
            bss_color_enabled: BssColorEnable::Enabled,
            partial_bss_color: PartialBssColorEnable::Enabled,
            extended_range_single_user: AutoAckAllowErsu::Allowed,
        },
        network: MacHeNetwork::Outside(None),
        association_id: MacAssociationId::at(Index::<2007>::constant::<0x122>()),
        minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(SPACING),
    }
}

/// Whether the BSS's color holds, then the color, then whether it is partial.
fn colored(
    mac: &mut Registers<'_>,
    enabled: BssColorEnable,
    color: U32<6>,
    partial: PartialBssColorEnable,
) {
    mac.words.modify_multi_bssid_control(|w| {
        w.set_bss_color_enable(enabled);
    });
    mac.words.modify_multi_bssid_control(|w| {
        w.set_bss_color(color);
    });
    mac.words.modify_multi_bssid_control(|w| {
        w.set_partial_bss_color_enable(partial);
    });
}

fn bitmap_cleared(mac: &mut Registers<'_>) {
    mac.words.modify_rx_field_control(|w| {
        w.set_color_bitmap_clear();
    });
}

/// The five constellations' padding, the lowest first.
fn padded(mac: &mut Registers<'_>, micros: U32<5>) {
    mac.words.modify_he_packet_padding(|w| {
        w.set_bpsk_duration(micros);
    });
    mac.words.modify_he_packet_padding(|w| {
        w.set_qpsk_duration(micros);
    });
    mac.words.modify_he_packet_padding(|w| {
        w.set_qam16_duration(micros);
    });
    mac.words.modify_he_packet_padding(|w| {
        w.set_qam64_duration(micros);
    });
    mac.words.modify_he_packet_padding(|w| {
        w.set_qam256_duration(micros);
    });
}

/// What an installation does after the co-hosted BSS; `first` and `second` are the
/// identifiers whose resource units it takes beside its own.
fn installed_after_the_co_hosted_bss(
    mac: &mut Registers<'_>,
    extended_range: AutoAckAllowErsu,
    (first, second): (U32<11>, U32<11>),
) {
    mac.disable_he_rts_threshold();
    match extended_range {
        AutoAckAllowErsu::Allowed => mac.set_extended_range_single_user(extended_range),
        // The answers' four rates stay.
        AutoAckAllowErsu::Disallowed => {
            mac.words.modify_ersu_and_vht_control(|w| {
                w.set_auto_ack_allow_ersu(AutoAckAllowErsu::Disallowed);
            });
        }
    }
    mac.words.modify_bssid_high(Index::constant::<0>(), |w| {
        w.set_minimum_mpdu_start_spacing(SPACING);
    });
    mac.words.modify_bssid_high(Index::constant::<0>(), |w| {
        w.set_association_id(ASSOCIATION);
    });
    mac.words.modify_broadcast_ru_low(|w| {
        w.set_association_id(ASSOCIATION);
    });
    mac.words.modify_broadcast_ru_low(|w| {
        w.set_enable();
    });
    mac.words.modify_broadcast_ru_low(|w| {
        w.set_value(first);
    });
    mac.words.modify_broadcast_ru_high(|w| {
        w.set_low_enable();
    });
    mac.words.modify_broadcast_ru_high(|w| {
        w.set_low_value(second);
    });
    mac.words.modify_broadcast_ru_high(|w| {
        w.set_high_enable();
    });
    mac.words.modify_broadcast_ru_high(|w| {
        w.set_high_value(U32::ZERO);
    });
    padded(mac, U32::constant::<16>());
    mac.init_buffer_status_report();
}

fn installed_before_the_co_hosted_bss(
    mac: &mut Registers<'_>,
    (enabled, color, partial): (BssColorEnable, U32<6>, PartialBssColorEnable),
) {
    padded(mac, U32::constant::<16>());
    colored(mac, enabled, color, partial);
    mac.words.modify_he_default_control(|w| {
        w.set_default_pe_duration(U32::constant::<4>());
    });
}

/// A color that does not hold is written as zero.
#[test]
fn a_connection_matches_the_bssid_and_takes_the_scan_s_color() {
    for (enabled, color) in [
        (BssColorEnable::Enabled, COLOR),
        (BssColorEnable::Disabled, U32::ZERO),
    ] {
        same(
            |mac| {
                mac.connect_he_bss(
                    MacHeBssColor::from_bits(COLOR),
                    enabled,
                    PartialBssColorEnable::Enabled,
                );
            },
            |mac| {
                mac.words.modify_multi_bssid_control(|w| {
                    w.set_he_bssid_enable();
                });
                mac.words.modify_multi_bssid_control(|w| {
                    w.set_bssid_select(U32::ZERO);
                });
                mac.words.modify_rx_power_save_control(|w| {
                    w.set_intra_ppdu_ps_enable();
                });
                mac.words.modify_rx_power_save_control(|w| {
                    w.set_intra_ps_check_bss_color_enable();
                });
                bitmap_cleared(mac);
                colored(mac, enabled, color, PartialBssColorEnable::Enabled);
            },
        );
    }
}

/// The color of a standing association, and nothing beside it.
#[test]
fn another_color_writes_the_color_s_three_fields_alone() {
    for (enabled, color) in [
        (BssColorEnable::Enabled, COLOR),
        (BssColorEnable::Disabled, U32::ZERO),
    ] {
        same(
            |mac| {
                mac.set_he_bss_color(
                    enabled,
                    MacHeBssColor::from_bits(COLOR),
                    PartialBssColorEnable::Enabled,
                );
            },
            |mac| colored(mac, enabled, color, PartialBssColorEnable::Enabled),
        );
    }
}

/// A color that holds and is partial.
const COLORED: (BssColorEnable, U32<6>, PartialBssColorEnable) = (
    BssColorEnable::Enabled,
    COLOR,
    PartialBssColorEnable::Enabled,
);

/// The co-hosted set's mask leaves out the bits that its members differ in.
#[test]
fn an_installation_goes_in_the_vendor_s_order_with_the_co_hosted_set_s_mask() {
    for (indicator, mask) in [
        (None, 0xff),
        (Some(Index::constant::<0>()), 0xff),
        (Some(Index::constant::<3>()), 0xf8),
        (Some(Index::constant::<8>()), 0),
    ] {
        same(
            |mac| {
                let mut association = association();
                association.network = MacHeNetwork::Outside(indicator);
                mac.install_he_association(association);
            },
            |mac| {
                installed_before_the_co_hosted_bss(mac, COLORED);
                mac.words.modify_multi_bssid_control(|w| {
                    w.assign_co_hosted_enable(indicator.is_some());
                });
                mac.words.modify_multi_bssid_control(|w| {
                    w.set_multi_bssid_mask(mask);
                });
                installed_after_the_co_hosted_bss(
                    mac,
                    AutoAckAllowErsu::Allowed,
                    (U32::ZERO, U32::ZERO),
                );
            },
        );
    }
}

/// The color of a BSS that has none is written as zero, and the rates of the
/// extended-range answers are left where the BSS forbids such answers.
#[test]
fn a_bss_without_a_color_or_the_extended_range_is_installed_without_them() {
    for extended_range in [AutoAckAllowErsu::Allowed, AutoAckAllowErsu::Disallowed] {
        same(
            |mac| {
                let mut association = association();
                association.peer.bss_color_enabled = BssColorEnable::Disabled;
                association.peer.partial_bss_color = PartialBssColorEnable::Disabled;
                association.peer.extended_range_single_user = extended_range;
                mac.install_he_association(association);
            },
            |mac| {
                installed_before_the_co_hosted_bss(
                    mac,
                    (
                        BssColorEnable::Disabled,
                        U32::ZERO,
                        PartialBssColorEnable::Disabled,
                    ),
                );
                mac.words.modify_multi_bssid_control(|w| {
                    w.clear_co_hosted_enable();
                });
                mac.words.modify_multi_bssid_control(|w| {
                    w.set_multi_bssid_mask(0xff);
                });
                installed_after_the_co_hosted_bss(mac, extended_range, (U32::ZERO, U32::ZERO));
            },
        );
    }
}

/// The set of eight BSSIDs of which the station's network is number five.
fn set() -> MacBssidSet {
    MacBssidSet::new(Index::constant::<2>(), 0x6d, 0x68)
}

/// The index is counted around within the bits that the set differs in, from the one that sends the beacon.
#[test]
fn a_network_s_index_follows_from_the_two_octets() {
    let index =
        |indicator, network, transmitted| MacBssidSet::new(indicator, network, transmitted).index;
    for indicator in Index::<8>::every() {
        let members = 2_u32 << indicator.to_u32();
        for network in 0..=u8::MAX {
            assert!(u32::from(index(indicator, network, 0x6b)) < members);
        }
        assert_eq!(index(indicator, 0x6b, 0x6b), 0);
    }
    let four = Index::constant::<1>();
    assert_eq!(
        [0x68, 0x69, 0x6a].map(|network| index(four, network, 0x6b)),
        [1, 2, 3]
    );
}

/// A network of a set has the units of its index and of the whole set, and the mask that the set wrote
/// stays.
#[test]
fn an_association_within_a_set_takes_its_units_and_leaves_the_mask() {
    same(
        |mac| {
            let mut association = association();
            association.network = MacHeNetwork::Within(set());
            mac.install_he_association(association);
        },
        |mac| {
            installed_before_the_co_hosted_bss(mac, COLORED);
            installed_after_the_co_hosted_bss(
                mac,
                AutoAckAllowErsu::Allowed,
                (U32::constant::<5>(), U32::constant::<2047>()),
            );
        },
    );
}

/// The four rates of an answer in the extended-range format, each the ordinary one.
const ORDINARY_ANSWERS: u32 = u32::from_le_bytes([ErsuAckRate::Ordinary as u8; 4]);

/// The rate of a sounding's report at the lowest index of mode one, of each modulation.
const LOWEST_REPORT: u32 = {
    let octet = (BfReportSignalMode::Mode1 as u32) << 5;
    octet << 18 | octet << 9 | octet
};

/// The words that a station's HE changes, as the MAC's start left them on a board, by their offsets; the
/// first with a BSSID and its check. The last reads as it was written.
///
/// SOURCE(esp32s31): `HW_WIFIMAC_HE_WORDS_OF_THE_START_20261227`; the answers' four rates, the
/// report's and the color bitmap were not read there: the start writes the first two
/// ([`crate::Mac::init_he_suffix`], [`crate::Mac::init_he_prefix`]), and a store alone changes the last.
/// Nor were those of a set of BSSIDs: the start clears the index and the bit of the eight queues, and the
/// three words behind them have it clear here, for a set only clears it.
const STARTED: [(Offset, u32); 28] = [
    (offset!(bssid_high::OFFSET), 0x8000_9c79),
    (offset!(multi_bssid_control::OFFSET), 0x1801_fe00),
    (offset!(multi_bssid_high::OFFSET), 0),
    (offset!(broadcast_ru_low::OFFSET), 0x007f_e800),
    (offset!(broadcast_ru_high::OFFSET), 0x0080_0800),
    (offset!(rx_power_save_control::OFFSET), 0x3a06_4000),
    (offset!(ersu_and_vht_control::OFFSET), 0x1082_3c00),
    (offset!(he_default_control::OFFSET), 0x3801_0be0),
    (offset!(he_packet_padding::OFFSET), 0),
    (offset!(he_buffer_status_control::OFFSET), 0),
    (
        offset!(he_rts_control::OFFSET + 4 * he_rts_control::STRIDE),
        0x0002_0000,
    ),
    (
        offset!(he_rts_control::OFFSET + 5 * he_rts_control::STRIDE),
        0x0002_0000,
    ),
    (
        offset!(he_rts_control::OFFSET + 6 * he_rts_control::STRIDE),
        0x0002_0000,
    ),
    (
        offset!(he_rts_control::OFFSET + 7 * he_rts_control::STRIDE),
        0x0002_0000,
    ),
    (offset!(queue_control::OFFSET), 0),
    (offset!(queue_control::OFFSET + queue_control::STRIDE), 0),
    (
        offset!(queue_control::OFFSET + 2 * queue_control::STRIDE),
        0,
    ),
    (
        offset!(queue_control::OFFSET + 3 * queue_control::STRIDE),
        0,
    ),
    (
        offset!(queue_control::OFFSET + 4 * queue_control::STRIDE),
        0,
    ),
    (
        offset!(queue_control::OFFSET + 5 * queue_control::STRIDE),
        0,
    ),
    (
        offset!(queue_control::OFFSET + 6 * queue_control::STRIDE),
        0,
    ),
    (
        offset!(queue_control::OFFSET + 7 * queue_control::STRIDE),
        0,
    ),
    (offset!(qos_null_translation_control::OFFSET), 0),
    (
        offset!(qos_null_translation_control::OFFSET + qos_null_translation_control::STRIDE),
        0,
    ),
    (
        offset!(qos_null_translation_control::OFFSET + 2 * qos_null_translation_control::STRIDE),
        0,
    ),
    (offset!(ersu_ack_rate::OFFSET), ORDINARY_ANSWERS),
    (offset!(bf_report_rate::OFFSET), LOWEST_REPORT),
    (
        offset!(rx_field_control::OFFSET),
        rx_field_control::COLOR_BITMAP_CLEAR_MASK,
    ),
];

/// A MAC whose words are [`STARTED`]'s until they are written: what each holds now.
struct Left(RefCell<BTreeMap<Offset, u32>>);

impl Answers for Left {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::WIFI_MAC)
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        self.0.borrow_mut().insert(write.offset, write.word);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        let words = self.0.borrow();
        let word = words
            .get(&read.offset)
            .expect("a word that the start is known to leave");
        block.set(read.offset, *word);
    }
}

/// Whatever of an association the MAC was told, the removal leaves each word as the start did: one that
/// is not among them fails by its first read.
#[test]
fn a_removal_leaves_what_the_start_left() {
    let connected = |mac: &mut Mac<Hooked<'_, JournalLog<Left, Unmarked>, Unit>>| {
        mac.connect_he_bss(
            MacHeBssColor::from_bits(COLOR),
            BssColorEnable::Enabled,
            PartialBssColorEnable::Disabled,
        );
    };
    let several = MacHeAssociation {
        peer: MacHePeerConfig {
            extended_range_single_user: AutoAckAllowErsu::Disallowed,
            ..association().peer
        },
        network: MacHeNetwork::Outside(Some(Index::constant::<3>())),
        ..association()
    };
    let within = MacHeAssociation {
        network: MacHeNetwork::Within(set()),
        ..association()
    };
    let none: Option<MacHeAssociation> = None;
    for installed in [none, Some(association()), Some(several), Some(within)] {
        let started = BTreeMap::from(STARTED);
        let log = JournalLog::new(Left(RefCell::new(started.clone())));
        let mut mac = Mac::hooked(&log);
        connected(&mut mac);
        if let Some(association) = installed {
            if let MacHeNetwork::Within(set) = association.network {
                mac.join_bssid_set(set);
            }
            mac.install_he_association(association);
            mac.set_beamforming_report_rate(MacBeamformingReportRate::DcmExtendedRange);
            for tid in Index::every() {
                mac.set_he_trigger_based_tid(tid, TriggerBasedTid::Enabled);
            }
        }
        assert_ne!(*log.answers().0.borrow(), started, "{installed:?}");
        mac.clear_he_association();
        assert_eq!(*log.answers().0.borrow(), started, "{installed:?}");
    }
}

/// Each constellation has its own, the lowest first.
#[test]
fn each_constellation_s_padding_goes_into_its_field() {
    same(
        |mac| {
            mac.set_he_packet_padding(MacHePacketPaddings {
                bpsk: MacHePacketPadding::None,
                qpsk: MacHePacketPadding::Us8,
                qam16: MacHePacketPadding::Us16,
                qam64: MacHePacketPadding::Us8,
                qam256: MacHePacketPadding::None,
            });
        },
        |mac| {
            mac.words.modify_he_packet_padding(|w| {
                w.set_bpsk_duration(U32::ZERO);
            });
            mac.words.modify_he_packet_padding(|w| {
                w.set_qpsk_duration(U32::constant::<8>());
            });
            mac.words.modify_he_packet_padding(|w| {
                w.set_qam16_duration(U32::constant::<16>());
            });
            mac.words.modify_he_packet_padding(|w| {
                w.set_qam64_duration(U32::constant::<8>());
            });
            mac.words.modify_he_packet_padding(|w| {
                w.set_qam256_duration(U32::ZERO);
            });
        },
    );
}

/// The one counts steps of four microseconds, the other microseconds.
#[test]
fn a_duration_is_its_register_s_count() {
    use MacHeDefaultPacketExtension as Extension;
    for (extension, steps) in [
        (Extension::None, 0),
        (Extension::Us4, 1),
        (Extension::Us8, 2),
        (Extension::Us12, 3),
        (Extension::Us16, 4),
    ] {
        assert_eq!(extension.field().get(), steps);
    }
    for (padding, micros) in [
        (MacHePacketPadding::None, 0),
        (MacHePacketPadding::Us8, 8),
        (MacHePacketPadding::Us16, 16),
    ] {
        assert_eq!(padding.field().get(), micros);
    }
}

/// The identifiers begin at one, and the last of them is the field's largest at the most.
#[test]
fn an_identifier_is_its_place_and_one() {
    let first = MacAssociationId::at(Index::<2047>::FIRST);
    let last = MacAssociationId::at(Index::<2047>::constant::<2046>());
    assert_eq!((first.0.get(), last.0.get()), (1, 0x7ff));
}
