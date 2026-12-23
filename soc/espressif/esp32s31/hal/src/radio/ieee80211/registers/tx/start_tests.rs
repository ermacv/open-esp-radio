//! The start of a chain for each of the three PHY formats, whole: every access
//! from the timeout to ENABLE and VALID, against the generated accessors with
//! literal values, over words of zeros and of ones. Each format takes another
//! queue, so another element of the queues' arrays. The two fences about the
//! publication stand among them.

use core::num::NonZeroU16;

use oer_ip_espressif_wifi_mac_block::registers::{
    control_n, data_length, dictionaries, he_su_signal_a1, ht_signal, length_control, plcp1,
    protection, pti,
};
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_values_bounded::bits::{U8, U16, U32};
use oer_portable_values_bounded::{Index, Length};

use super::*;
use crate::layouts::DmaWindow;
use crate::radio::ieee80211::dma::transmit::{TxMic, TxPsdu};
use crate::radio::ieee80211::registers::MacKeyEntryIndex;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

type Log = JournalLog<AsWritten, Unmarked>;
type Registers<'l> = WifiRadioRegisters<JournalPlacement<'l, AsWritten, Unmarked>>;

/// The descriptor head; its low twenty bits are the queue's.
fn head() -> DmaRef<WifiTxDmaDescriptor> {
    oer_portable_memory_dma::DmaRef::model(0x2f01_2344)
}

/// `program` started on `queue` makes the accesses `expected` makes, in its
/// order, whatever the words held before.
fn started_as(
    queue: MacTxQueueIndex,
    program: MacTxProgram,
    expected: impl Fn(&mut Registers<'_>),
) {
    for fill in [0, u32::MAX] {
        let over = |log: &mut Log, run: &dyn Fn(&mut Registers<'_>)| {
            let memories = RadioMemories::new(log, fill);
            with_mac(&*log, memories, |registers| run(registers))
                .expect("each memory holds its block's window");
        };
        let parted = compare_runs(
            || AsWritten,
            |log| {
                over(log, &|registers| {
                    registers.start_chain_mac_tx(queue, head(), program);
                });
            },
            |log| over(log, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The queue's values, each another number.
fn settings(interface: MacInterface) -> MacTxQueueSettings {
    MacTxQueueSettings {
        timeout: MacTxTimeout::time_units(U16::<11>::constant::<0x456>()),
        scheduler_priority: MacPti::from_bits(U32::constant::<0x5>()),
        packet_priority: MacPti::from_bits(U32::constant::<0x6>()),
        priority_count: MacTxPtiCount::from_bits(U32::constant::<0x789>()),
        aifsn: MacAifsn::slots(U8::<4>::constant::<0x2>()),
        backoff: MacBackoff::slots(U16::<10>::constant::<0x0f>()),
        interface,
        key: MacTxKey::entry(MacKeyEntryIndex::new(0x11).expect("an entry of the table")),
    }
}

/// The control frame's: `rate` at the powers 0x21 and 0x22.
const fn control(protection: MacTxProtection, rate: MacLegacyRate) -> MacTxControlFrame {
    MacTxControlFrame {
        protection,
        rate,
        power_primary: MacTxPowerCode::new(0x21),
        power_alternate: MacTxPowerCode::new(0x22),
    }
}

/// What every start ends with after its format's words, in `bank`: the
/// scheduler's priority, the four lanes of the packet's, 2, 1, 0 and 3, and the
/// count; the three of EDCA; the protection; ENABLE and VALID between two
/// fences, which are this HAL's.
///
/// SOURCE: complete `libpp[hal_mac.o]::mac_tx_set_pti`,
/// `libpp[hal_mac_tx.o]::hal_mac_tx_config_edca` and the publication of
/// `hal_mac_txq_enable`.
fn ends(
    registers: &mut Registers<'_>,
    bank: Index<4>,
    interface: MacInterface,
    (cts, rts): (protection::SoftwareCts, protection::SoftwareRts),
) {
    let control = &mut registers.mac.wifi_mac_tx_queue_control;
    let vectors = &mut registers.mac.wifi_mac_tx_queue_vector;
    control.modify_config(bank, |w| {
        w.set_scheduler_priority(U32::constant::<5>());
    });
    vectors.modify_pti(bank, |w| {
        w.set_pti_2(U32::constant::<6>());
    });
    vectors.modify_pti(bank, |w| {
        w.set_pti_1(U32::constant::<6>());
    });
    vectors.modify_pti(bank, |w| {
        w.set_pti_0(U32::constant::<6>());
    });
    vectors.modify_pti(bank, |w| {
        w.set_pti_3(U32::constant::<6>());
    });
    vectors.modify_pti(bank, |w| {
        w.set_count(U32::constant::<0x789>());
    });
    control.modify_config(bank, |w| {
        w.set_aifsn(U32::constant::<2>());
    });
    control.modify_config(bank, |w| {
        w.set_contention_window(U32::constant::<0x0f>());
    });
    control.modify_config(bank, |w| {
        w.set_interface(interface);
    });
    control.modify_protection(bank, |w| {
        w.set_software_cts(cts).set_software_rts(rts);
    });
    control.order(Fence::All);
    control.modify_control_n(bank, |w: &mut control_n::W<DmaWindow>| {
        w.set_valid().set_enable();
    });
    control.order(Fence::All);
}

/// What every start begins with: the timeout, the descriptor's head with its
/// format and the RTS request cleared.
///
/// SOURCE: complete `libpp[hal_mac_tx.o]::hal_mac_tx_config_timeout` and
/// `mac_tx_set_plcp0`.
fn begins(registers: &mut Registers<'_>, bank: Index<4>, format: control_n::PlcpFormat) {
    let control = &mut registers.mac.wifi_mac_tx_queue_control;
    control.modify_config(bank, |w| {
        w.set_timeout(U32::constant::<0x456>());
    });
    control.modify_control_n(bank, |w| {
        w.set_descriptor_address_low(head())
            .set_bits_20_21_opaque(U32::constant::<2>())
            .set_bit_22_opaque()
            .clear_bit_23_opaque()
            .set_plcp_format(format.into())
            .set_bits_27_29_opaque(U32::constant::<0>())
            .clear_valid()
            .clear_enable();
    });
    control.modify_protection(bank, |w| {
        w.set_software_rts(protection::SoftwareRts::None);
    });
}

/// `LENGTH_CONTROL`, whole: the antenna's enable, the control frame's rate, one
/// end of frame at 20 MHz where `eof`.
///
/// SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_set_len`.
fn length_word(
    registers: &mut Registers<'_>,
    bank: Index<4>,
    rate: length_control::RtsRate,
    eof: U32<2>,
) {
    registers
        .mac
        .wifi_mac_tx_queue_vector
        .modify_length_control(bank, |w| {
            w.clear_txrx_queue_antenna_last()
                .clear_txrx_queue_antenna_value()
                .set_txrx_queue_antenna_enable()
                .clear_tx_queue_antenna_last()
                .clear_tx_queue_antenna_value()
                .clear_tx_queue_antenna_enable()
                .set_rts_rate(rate.into())
                .set_bits_14_21_opaque(0)
                .set_ht20_eof_count(eof)
                .set_ht20_txop_count(U32::constant::<0>())
                .set_txop_list_select(length_control::TxopListSelect::List0)
                .set_bits_30_31_opaque(U32::constant::<0>());
        });
}

/// `POWER`, whole: the data's two codes and the control frame's.
fn power(registers: &mut Registers<'_>, bank: Index<4>, primary: u8, alternate: u8) {
    registers
        .mac
        .wifi_mac_tx_queue_vector
        .modify_power(bank, |w| {
            w.set_data_primary(primary)
                .set_data_alternate(alternate)
                .set_rts_primary(0x21)
                .set_rts_alternate(0x22);
        });
}

/// The non-HT PPDU, on queue zero, the arrays' last element: no signal field but
/// its length, and the TXOP's count cleared by a write of its own.
#[test]
fn a_non_ht_chain_starts_with_every_word_in_the_vendor_s_order() {
    let program = MacLegacyTxProgram::new(MacLegacyTxParameters {
        control: control(MacTxProtection::None, MacLegacyRate::Ofdm6M),
        rate: MacLegacyRate::Ofdm24M,
        // An MPDU of 287 octets: 0x123 with its FCS.
        length: MacLegacyLength::of_psdu(TxPsdu::of(
            Length::<2304>::constant::<287>(),
            TxMic::None,
        )),
        data_power: MacTxPowerCode::new(0x33),
        response: MacLegacyTxResponse::Ack,
        queue: settings(MacInterface::Station),
    });
    started_as(
        MacTxQueueIndex::constant::<0>(),
        MacTxProgram::Legacy(program),
        |registers| {
            let bank = Index::constant::<3>();
            begins(registers, bank, control_n::PlcpFormat::AckResponse);
            registers
                .mac
                .wifi_mac_tx_queue_vector
                .modify_plcp1(bank, |w| {
                    w.set_legacy_signal(U32::constant::<0x123>())
                        .set_rate(plcp1::Rate::Ofdm24m.into())
                        .set_key_entry_index(U32::constant::<0x11>())
                        .set_bssid_select(U32::constant::<0>())
                        .set_vector_format(plcp1::VectorFormat::Legacy.into())
                        .clear_high_control_28()
                        .set_cbw40(dictionaries::HtChannelWidth::Mhz20)
                        .set_high_control_31_30(U32::constant::<0>());
                });
            registers.mac.wifi_mac_he_init_suffix.modify_queue_control(
                Index::constant::<7>(),
                |w| {
                    w.clear_trigger_based_enable();
                },
            );
            let vectors = &mut registers.mac.wifi_mac_tx_queue_vector;
            vectors.modify_pti(bank, |w| {
                w.set_txop(pti::Txop::None);
            });
            length_word(
                registers,
                bank,
                length_control::RtsRate::Ofdm6m,
                U32::constant::<1>(),
            );
            registers
                .mac
                .wifi_mac_tx_queue_vector
                .modify_length_control(bank, |w| {
                    w.set_ht20_txop_count(U32::constant::<0>());
                });
            power(registers, bank, 0x33, 0);
            ends(
                registers,
                bank,
                MacInterface::Station,
                (protection::SoftwareCts::None, protection::SoftwareRts::None),
            );
        },
    );
}

/// The HT PPDU, an A-MPDU of four at 40 MHz with the short guard interval inside
/// a TXOP, on queue one: HT-SIG, the three counts and the three least lengths,
/// each by a write of its own, and both words of the length.
#[test]
fn an_ht_chain_starts_with_every_word_in_the_vendor_s_order() {
    let program = MacHtTxProgram::new(MacHtTxParameters {
        control: control(MacTxProtection::RtsCts, MacLegacyRate::Ofdm12M),
        rate: MacHtRate {
            mcs: MacHtMcs::Mcs5,
            guard_interval: GuardInterval::Short,
            channel_width: HtChannelWidth::Mhz40,
        },
        format: MacHtTxFormat::Ampdu(MacTxDescriptorCount::of_head_and(
            Length::<31>::constant::<3>(),
        )),
        length: MacHtLength::octets(NonZeroU16::new(0x1234).expect("not zero")),
        data_power_primary: MacTxPowerCode::new(0x31),
        data_power_alternate: MacTxPowerCode::new(0x32),
        minimum_mpdu_length: MacMinimumMpduLength::octets(U32::constant::<300>()),
        txop: crate::types::MacTxop::Held,
        queue: settings(MacInterface::AccessPoint),
    });
    started_as(
        MacTxQueueIndex::constant::<1>(),
        MacTxProgram::Ht(program),
        |registers| {
            let bank = Index::constant::<2>();
            begins(registers, bank, control_n::PlcpFormat::HtAmpdu);
            registers
                .mac
                .wifi_mac_tx_queue_vector
                .modify_plcp1(bank, |w| {
                    w.set_legacy_signal(U32::constant::<0>())
                        .set_rate(plcp1::Rate::HtShortMcs5.into())
                        .set_key_entry_index(U32::constant::<0x11>())
                        .set_bssid_select(U32::constant::<1>())
                        .set_vector_format(plcp1::VectorFormat::Ht.into())
                        .clear_high_control_28()
                        .set_cbw40(dictionaries::HtChannelWidth::Mhz40)
                        .set_high_control_31_30(U32::constant::<0>());
                });
            registers.mac.wifi_mac_he_init_suffix.modify_queue_control(
                Index::constant::<6>(),
                |w| {
                    w.clear_trigger_based_enable();
                },
            );
            let vectors = &mut registers.mac.wifi_mac_tx_queue_vector;
            vectors.modify_pti(bank, |w| {
                w.set_txop(pti::Txop::Held);
            });
            // SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_set_htsig`; the
            // fields, IEEE Std 802.11-2020, 19.3.9.4.3.
            vectors.modify_ht_signal(bank, |w| {
                w.set_mcs(ht_signal::Mcs::Mcs5.into())
                    .set_cbw40(dictionaries::HtChannelWidth::Mhz40)
                    .set_length(0x1234)
                    .set_smoothing()
                    .set_not_sounding(ht_signal::NotSounding::NotSounding)
                    .set_required_one()
                    .set_aggregation()
                    .set_stbc(ht_signal::Stbc::None.into())
                    .set_fec_coding(dictionaries::FecCoding::Bcc)
                    .set_short_gi(dictionaries::GuardInterval::Short);
            });
            vectors.modify_ht_descriptor_counts(bank, |w| {
                w.set_descriptor_count_a(U32::constant::<4>());
            });
            vectors.modify_ht_descriptor_counts(bank, |w| {
                w.set_descriptor_count_b(U32::constant::<4>());
            });
            vectors.modify_ht_descriptor_counts(bank, |w| {
                w.set_descriptor_count_a_copy(U32::constant::<4>());
            });
            let control = &mut registers.mac.wifi_mac_tx_queue_control;
            control.modify_protection(bank, |w| {
                w.set_minimum_mpdu_length_cbw20(U32::constant::<300>());
            });
            control.modify_protection(bank, |w| {
                w.set_minimum_mpdu_length_cbw40(U32::constant::<300>());
            });
            control.modify_protection(bank, |w| {
                w.set_minimum_mpdu_length_cbw80(U32::constant::<300>());
            });
            length_word(
                registers,
                bank,
                length_control::RtsRate::Ofdm12m,
                U32::constant::<1>(),
            );
            registers
                .mac
                .wifi_mac_tx_queue_vector
                .modify_data_length(bank, |w| {
                    w.set_ht40_length(U32::constant::<0x1234>())
                        .set_ht40_eof_count(U32::constant::<1>())
                        .set_ht40_txop_count(U32::constant::<0>())
                        .set_ht40_mcs(data_length::Ht40Mcs::Mcs5.into());
                });
            power(registers, bank, 0x31, 0x32);
            ends(
                registers,
                bank,
                MacInterface::AccessPoint,
                (
                    protection::SoftwareCts::None,
                    protection::SoftwareRts::Requested,
                ),
            );
        },
    );
}

/// The HE SU PPDU, an A-MPDU of four under software's HE Control, on queue
/// three, the arrays' first element: HE-SIG-A's two words, the counts and the
/// least lengths in one write each, no word of HT's length.
#[test]
fn an_he_chain_starts_with_every_word_in_the_vendor_s_order() {
    let program = MacHeTxProgram::new(MacHeTxParameters {
        control: control(MacTxProtection::CtsToSelf, MacLegacyRate::Ofdm24M),
        rate: MacHeRate {
            mcs: MacHeMcs::Mcs7,
            guard_interval_and_ltf: he_su_signal_a1::GiLtf::FourLtf3200ns,
            fec_coding: FecCoding::Ldpc,
            dcm: MacHeDcm::On,
        },
        format: MacHeTxFormat::Ampdu(MacTxDescriptorCount::of_head_and(
            Length::<31>::constant::<3>(),
        )),
        apep_length: MacHeApepLength::octets(NonZeroU16::new(0x1234).expect("not zero")),
        bss_color: MacHeBssColor::from_bits(U32::constant::<0x15>()),
        spatial_reuse: MacHeSpatialReuse::code(U32::constant::<0xa>()),
        software_he_control: Some(0x1234_5678),
        data_power_primary: MacTxPowerCode::new(0x31),
        data_power_alternate: MacTxPowerCode::new(0x32),
        minimum_mpdu_length: MacMinimumMpduLength::octets(U32::constant::<13>()),
        queue: settings(MacInterface::Station),
    });
    started_as(
        MacTxQueueIndex::constant::<3>(),
        MacTxProgram::He(program),
        |registers| {
            let bank = Index::constant::<0>();
            begins(registers, bank, control_n::PlcpFormat::HeAmpdu);
            registers
                .mac
                .wifi_mac_tx_queue_vector
                .modify_plcp1(bank, |w| {
                    w.set_legacy_signal(U32::constant::<0>())
                        .set_rate(plcp1::Rate::HeMcs7.into())
                        .set_key_entry_index(U32::constant::<0x11>())
                        .set_bssid_select(U32::constant::<0>())
                        .set_vector_format(plcp1::VectorFormat::He.into())
                        .clear_high_control_28()
                        .set_cbw40(dictionaries::HtChannelWidth::Mhz20)
                        .set_high_control_31_30(U32::constant::<0>());
                });
            registers.mac.wifi_mac_he_init_suffix.modify_queue_control(
                Index::constant::<4>(),
                |w| {
                    w.clear_trigger_based_enable();
                },
            );
            let vectors = &mut registers.mac.wifi_mac_tx_queue_vector;
            vectors.modify_pti(bank, |w| {
                w.set_txop(pti::Txop::None);
            });
            // SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_set_hesig`; the
            // fields, IEEE Std 802.11ax-2021, 27.3.11.7.2.
            vectors.modify_he_su_signal_a1(bank, |w| {
                w.set_format(he_su_signal_a1::Format::HeSu)
                    .set_beam_change()
                    .set_uplink(he_su_signal_a1::Uplink::Uplink)
                    .set_mcs(he_su_signal_a1::Mcs::Mcs7.into())
                    .set_dcm()
                    .set_bss_color(U32::constant::<0x15>())
                    .set_vector_required_14()
                    .set_spatial_reuse(U32::constant::<0xa>())
                    .set_bandwidth(he_su_signal_a1::Bandwidth::Mhz20.into())
                    .set_gi_ltf(he_su_signal_a1::GiLtf::FourLtf3200ns)
                    .set_nsts_and_midamble_periodicity(
                        he_su_signal_a1::NstsAndMidamblePeriodicity::OneStreamNoMidamble.into(),
                    )
                    .set_vector_required_high(U32::constant::<0x3f>());
            });
            vectors.modify_he_su_signal_a2_length(bank, |w| {
                w.set_control_required_0()
                    .set_fec_coding(dictionaries::FecCoding::Ldpc)
                    .set_control_required_2()
                    .set_bits_5_7_opaque(U32::constant::<0>())
                    .set_control_required_8()
                    .clear_descriptor_class_match()
                    .set_apep_length(0x1234)
                    .set_ampdu_length_valid()
                    .clear_bit_27_opaque();
            });
            vectors.modify_ht_descriptor_counts(bank, |w| {
                w.set_descriptor_count_a(U32::constant::<4>())
                    .set_descriptor_count_b(U32::constant::<4>())
                    .set_descriptor_count_a_copy(U32::constant::<4>())
                    .clear_bit_21_opaque();
            });
            // HE's lanes hold the length as it is asked; HT's have a least.
            registers
                .mac
                .wifi_mac_tx_queue_control
                .modify_protection(bank, |w| {
                    w.set_minimum_mpdu_length_cbw20(U32::constant::<13>())
                        .set_minimum_mpdu_length_cbw40(U32::constant::<13>())
                        .set_minimum_mpdu_length_cbw80(U32::constant::<13>())
                        .set_software_cts(protection::SoftwareCts::None);
                });
            length_word(
                registers,
                bank,
                length_control::RtsRate::Ofdm24m,
                U32::constant::<1>(),
            );
            let vectors = &mut registers.mac.wifi_mac_tx_queue_vector;
            vectors.modify_he_control(bank, |w| {
                w.set_value(0x1234_5678);
            });
            vectors.modify_he_control_config(bank, |w| {
                w.set_software_he_control_enable();
            });
            power(registers, bank, 0x31, 0x32);
            ends(
                registers,
                bank,
                MacInterface::Station,
                (
                    protection::SoftwareCts::Requested,
                    protection::SoftwareRts::None,
                ),
            );
        },
    );
}
