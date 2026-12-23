//! The synthesizer's memory and channel operations on the journal of
//! register accesses, over its model: each operation against the PAC's
//! accessors with literal values, and what the model holds after it.

use oer_portable_machine_mmio::LayoutWord;
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::layouts::PhyFrequencyMemoryRecordCapAndSdm;

use super::{
    FrequencyMemoryAddress, FrequencyMemoryPayload, clear_channel_switch, read_memory,
    read_memory_mode0, restore_channel_index, sample_frequency_ready, start_channel_switch,
    write_memory,
};
use crate::phy_blocks;
use crate::phy_blocks_mut;
use crate::radio::domain::PhyHardware;
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_hardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::MemoryWord;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

/// The models, the memory's addresses never written latching `unwritten`.
fn devices(unwritten: u32) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::new(unwritten);
    devices
}

fn on_journal<R>(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>) -> R) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

fn same_accesses(
    unwritten: u32,
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        || devices(unwritten),
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

/// Address 0x4a5: the low ten bits 0x0a5, the top bit set.
const ADDRESS: u16 = 0x4a5;

fn address() -> FrequencyMemoryAddress {
    FrequencyMemoryAddress::new(ADDRESS).expect("eleven bits")
}

/// A cap-and-SDM record by its three bytes, low first.
fn record(cap_low: u8, cap_high: u8, sdm_low: u8) -> PhyFrequencyMemoryRecordCapAndSdm {
    PhyFrequencyMemoryRecordCapAndSdm::ZERO
        .with_cap_low(cap_low)
        .with_cap_high_byte(cap_high)
        .with_sdm_low_byte(sdm_low)
}

fn word(cap_low: u8, cap_high: u8, sdm_low: u8) -> FrequencyMemoryPayload {
    FrequencyMemoryPayload::CapAndSdm(record(cap_low, cap_high, sdm_low))
}

/// The address's two fields, as the PAC's accessors write them.
fn select(hardware: &mut Hardware<'_, '_>) {
    phy_blocks_mut(hardware)
        .phy_frequency_channel_oracle
        .fe
        .modify_frequency_control(|w| {
            w.set_memory_address_low(U32::constant::<0x0a5>())
                .set_memory_address_high();
        });
}

#[test]
fn a_memory_write_selects_the_address_writes_the_word_and_pulses() {
    same_accesses(
        0,
        |hardware| write_memory(hardware, address(), word(0x56, 0x34, 0x12), 7),
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.write_frequency_memory_data(|w| {
                w.set_data_cap_and_sdm(record(0x56, 0x34, 0x12)).set_mode(7);
            });
            fe.modify_frequency_control(|w| {
                w.set_memory_write_pulse();
            });
            fe.modify_frequency_control(|w| {
                w.clear_memory_write_pulse();
            });
        },
    );
}

#[test]
fn a_written_word_is_stored_at_its_address_with_its_mode() {
    let mut log = JournalLog::new(devices(0));
    on_journal(&mut log, |hardware| {
        write_memory(hardware, address(), word(0x56, 0x34, 0x12), 7);
        let other = FrequencyMemoryAddress::new(0x0a5).expect("eleven bits");
        write_memory(hardware, other, word(0x42, 0, 0), 3);
        // A second write of an address replaces its word.
        write_memory(hardware, other, word(0x43, 0, 0), 3);
    });
    assert_eq!(
        log.answers().fe.frequency.words(),
        [
            (
                0x0a5,
                MemoryWord {
                    data: 0x43,
                    mode: 3
                }
            ),
            (
                ADDRESS,
                MemoryWord {
                    data: 0x12_3456,
                    mode: 7
                }
            ),
        ]
    );
}

#[test]
fn an_rf_read_selects_the_address_and_mode_pulses_and_reads_the_result() {
    same_accesses(
        0,
        |hardware| {
            read_memory(hardware, address());
        },
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(U32::constant::<2>());
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse();
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.clear_read_pulse();
            });
            fe.read_frequency_memory_read_result();
        },
    );
}

#[test]
fn an_rf_read_finds_the_word_stored_and_an_unwritten_address_the_memory_s_content() {
    let mut log = JournalLog::new(devices(0x00_0180));
    let (unwritten, stored) = on_journal(&mut log, |hardware| {
        let unwritten = read_memory(hardware, address()).word();
        write_memory(hardware, address(), word(0x56, 0x34, 0x12), 7);
        (unwritten, read_memory(hardware, address()).word())
    });
    assert_eq!((unwritten, stored), (0x00_0180, 0x12_3456));
}

#[test]
fn a_mode_zero_read_selects_the_address_and_mode_pulses_and_reads_the_result() {
    same_accesses(
        0,
        |hardware| {
            read_memory_mode0(hardware, address());
        },
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(U32::constant::<0>());
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse();
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.clear_read_pulse();
            });
            fe.read_frequency_memory_read_result();
        },
    );
    // The model latches only the RF read: the mode-0 result reads as
    // written.
    let mut log = JournalLog::new(devices(0x00_0180));
    let read = on_journal(&mut log, |hardware| read_memory_mode0(hardware, address()));
    assert_eq!(read, 0);
}

#[test]
fn the_channel_index_is_restored_without_a_switch() {
    same_accesses(
        0,
        |hardware| restore_channel_index(hardware, Index::constant::<0x2c>()),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_frequency_channel_oracle
                .fe
                .modify_frequency_control(|w| {
                    w.set_channel_index(0x2c);
                });
        },
    );
    let mut log = JournalLog::new(devices(0));
    assert_eq!(log.answers().fe.frequency.channel_index(), None);
    on_journal(&mut log, |hardware| {
        restore_channel_index(hardware, Index::constant::<0x2c>())
    });
    assert_eq!(log.answers().fe.frequency.channel_index(), Some(0x2c));
}

#[test]
fn a_switch_selects_its_index_pulses_and_its_clear_ends_the_pulse() {
    same_accesses(
        0,
        |hardware| {
            start_channel_switch(hardware, Index::constant::<0x31>());
            clear_channel_switch(hardware);
        },
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_frequency_control(|w| {
                w.set_channel_index(0x31);
            });
            fe.modify_frequency_control(|w| {
                w.set_channel_switch_pulse();
            });
            fe.modify_frequency_control(|w| {
                w.clear_channel_switch_pulse();
            });
        },
    );
    let mut log = JournalLog::new(devices(0));
    on_journal(&mut log, |hardware| {
        start_channel_switch(hardware, Index::constant::<0x31>())
    });
    assert_eq!(log.answers().fe.frequency.channel_index(), Some(0x31));
}

#[test]
fn the_ready_sample_is_one_read_of_the_status() {
    same_accesses(
        0,
        |hardware| {
            sample_frequency_ready(hardware);
        },
        |hardware| {
            phy_blocks(hardware)
                .phy_frequency_channel_oracle
                .fe
                .read_frequency_parameter_1_status();
        },
    );
}

/// The ready field reads not ready for the reads its readiness names after
/// a write of the control word, ready from then on; never ready, never;
/// unanswered, as written.
#[test]
fn the_frequency_reads_ready_as_its_readiness_says() {
    use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
    for (readiness, expected) in [
        (FrequencyReadiness::After(0), [true, true, true]),
        (FrequencyReadiness::After(2), [false, false, true]),
        (FrequencyReadiness::Never, [false, false, false]),
        (FrequencyReadiness::Unanswered, [false, false, false]),
    ] {
        let mut d = devices(0);
        d.fe.frequency = FrequencySynthesizer::with_readiness(0, readiness);
        let mut log = JournalLog::new(d);
        let found = on_journal(&mut log, |hardware| {
            start_channel_switch(hardware, Index::constant::<0x31>());
            // Reads before the switch's clear do not count after it.
            let _early = sample_frequency_ready(hardware);
            clear_channel_switch(hardware);
            [(); 3].map(|()| sample_frequency_ready(hardware))
        });
        assert_eq!(found, expected, "{readiness:?}");
    }
}

/// Stuck from a switch: ready at once after each switch before it, never
/// after it or any later one.
#[test]
fn the_frequency_sticks_from_the_switch_its_readiness_names() {
    use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
    let mut d = devices(0);
    d.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::StuckFrom(1));
    let mut log = JournalLog::new(d);
    let found = on_journal(&mut log, |hardware| {
        [0x31, 0x32, 0x33].map(|index| {
            start_channel_switch(hardware, Index::from_byte(index));
            clear_channel_switch(hardware);
            sample_frequency_ready(hardware)
        })
    });
    assert_eq!(found, [true, false, false]);
}

/// The entries below over memory of no bits and of every bit set.
fn same_over_fills(
    operation: impl Fn(&mut crate::radio::phy::on_journal::Hardware<'_, '_>),
    expected: impl Fn(&mut crate::radio::phy::on_journal::Hardware<'_, '_>),
) {
    use crate::radio::phy::on_journal::{quiet, same_accesses};
    for fill in [0, u32::MAX] {
        same_accesses(quiet, fill, &operation, &expected);
    }
}

#[test]
fn the_module_reset_takes_the_address_bit_low_then_high() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_module_resetn`).
    same_over_fills(
        |hardware| {
            super::reset_module(hardware);
        },
        |hardware| {
            let frequency = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle;
            frequency.fe.modify_frequency_control(|w| {
                w.clear_memory_address_high();
            });
            frequency.fe.modify_frequency_control(|w| {
                w.set_memory_address_high();
            });
        },
    );
}

#[test]
fn the_bluetooth_filter_sets_bit_25_clears_bit_22_then_the_two_bits_above() {
    same_over_fills(
        |hardware| {
            super::configure_bt_filter(hardware);
        },
        |hardware| {
            let frequency = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle;
            frequency.fe.modify_fbw_bt_filter_control(|w| {
                w.set_bit_25_opaque();
            });
            frequency.fe.modify_fbw_bt_filter_control(|w| {
                w.clear_bit_22_opaque();
            });
            frequency.fe.modify_fbw_bt_filter_control(|w| {
                w.set_bits_23_24_opaque(U32::constant::<0x0>());
            });
        },
    );
}

#[test]
fn the_bss_bandwidth_writes_its_offset_the_modem_s_40_mhz_state_then_the_filter() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL: the primary channel's offset
    // is 2 for bandwidth code 2, 1 for 3 and 0 otherwise; the modem's 40 MHz
    // state clears its adjacent bit 3 either way; the filter's
    // selection is 0 for code 0 and 1 for any other.
    use super::PhyChannelWidth;
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::BssCbw40Digital;
    for (cbw, offset, state, selection) in [
        (
            PhyChannelWidth::Mhz20,
            U32::constant::<0>(),
            BssCbw40Digital::Disabled,
            U32::constant::<0>(),
        ),
        (
            PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<2>(),
            BssCbw40Digital::Enabled,
            U32::constant::<1>(),
        ),
        (
            PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
            BssCbw40Digital::Enabled,
            U32::constant::<1>(),
        ),
    ] {
        let offset: U32<4> = offset;
        let selection: U32<2> = selection;
        same_over_fills(
            |hardware| super::configure_bss_cbw(hardware, cbw),
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                let frequency = &mut blocks.phy_frequency_channel_oracle;
                frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
                    w.set_primary_20_channel_offset(offset);
                });
                blocks.modem_syscon_radio.modify_wifi_bb_cfg(|w| {
                    w.set_bss_cbw_40_digital(state);
                    // Both states clear the adjacent bit.
                    w.clear_bit_3_opaque();
                });
                let frequency = &mut blocks.phy_frequency_channel_oracle;
                frequency.fe.modify_fbw_bt_filter_control(|w| {
                    w.clear_bit_16_opaque().clear_bit_19_opaque();
                });
                frequency.fe.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_17_18_opaque(selection);
                });
                frequency.fe.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_20_21_opaque(selection);
                });
            },
        );
    }
}

#[test]
fn the_transmit_capacitor_is_command_slot_one_to_txrf_register_2() {
    same_over_fills(
        |hardware| super::publish_tx_cap(hardware, 0x9c),
        |hardware| {
            crate::system::owner::analog_bus_mut(hardware).write_command_slot(
                oer_portable_values_bounded::Index::constant::<1>(),
                oer_soc_espressif_esp32s31_pac::analog_i2c::Address::new(0x6b, 2),
                0x9c,
            );
        },
    );
}

#[test]
fn the_software_boundary_reads_the_counter_then_the_number_control() {
    // SOURCE: ROM_REV0_PHY_WAIT_I2C_SDM_STABLE: the counter's read is the
    // MAC local time's one accessor.
    same_over_fills(
        |hardware| {
            super::observe_software_frequency_boundary(hardware);
        },
        |hardware| {
            let phy = crate::phy_pac_mut(hardware);
            let _counter = phy.sample_sdm_deadline_counter();
            let _control = phy
                .peripherals
                .phy_frequency_channel_oracle
                .fe
                .read_i2c_number_control();
        },
    );
}

#[test]
fn the_common_control_s_preparation_clears_bit_0_and_the_wifi_enable() {
    // SOURCE: BLOB_LIBPHY_PHY_INIT (`register_chipv7_phy`).
    use oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable;
    same_over_fills(
        |hardware| {
            super::prepare_common_phy_control(hardware);
        },
        |hardware| {
            phy_blocks_mut(hardware)
                .modem_syscon_radio
                .modify_wifi_bb_cfg(|w| {
                    w.clear_bit_0_opaque();
                    w.set_wifi_enable(WifiEnable::Disabled);
                });
        },
    );
}
