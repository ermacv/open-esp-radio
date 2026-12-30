//! The channel's frequency on the journal of register accesses, over the synthesizer's model: each
//! operation against the generated accessors with literal values, and what the model holds after it.

use oer_ip_espressif_fe_block::{
    frequency::{
        FilterBandwidth, FrequencyMemoryAddress, FrequencyMemoryPayload, MemoryWriteMode,
        PhyFrequencyI2cNumberAddresses,
    },
    registers::{
        Frequency,
        frequency_control::{self, HardwareFrequencyDisable},
        frequency_parameter_1_status::BasebandMode,
        layouts::{
            PhyFrequencyI2cCommandCommand, PhyFrequencyMemoryRecordCapAndSdm,
            PhyFrequencyMemoryRecordSdmHigh, PhyFrequencyMemoryRecordXtalDuty,
        },
    },
};
use oer_ip_espressif_fe_model::frequency::{FrequencySynthesizer, MemoryWord};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_machine_mmio::LayoutWord;
use oer_portable_machine_model::{JournalLog, Region, RunDuration, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Index, bits::U32};

use super::on_journal::{
    self as journal, Devices, FrontEnd, Placed, Unit, on_journal, quiet, same, same_over_fills,
};

/// The devices, the memory's addresses never written latching `unwritten`.
fn devices(unwritten: u32) -> Devices {
    let mut devices = journal::quiet();
    devices.frequency = FrequencySynthesizer::new(unwritten);
    devices
}

fn same_on_frequency(
    operation: impl for<'l> Fn(&mut Frequency<Placed<'l, Devices>>),
    expected: impl for<'l> Fn(&mut Frequency<Placed<'l, Devices>>),
) {
    same_over_fills(
        quiet,
        |hardware| operation(&mut hardware.frequency),
        |hardware| expected(&mut hardware.frequency),
    );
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

/// The address's two fields, as the generated accessors write them.
fn select(hardware: &mut FrontEnd<'_, Devices>) {
    hardware.frequency.modify_frequency_control(|w| {
        w.set_memory_address_low(U32::constant::<0x0a5>())
            .set_memory_address_high();
    });
}

#[test]
fn a_memory_write_selects_the_address_writes_the_word_and_pulses() {
    same(
        || devices(0),
        0,
        |hardware| {
            hardware.frequency.write_memory(
                address(),
                word(0x56, 0x34, 0x12),
                MemoryWriteMode::ThreeBytes,
            )
        },
        |hardware| {
            select(hardware);
            let fe = &mut hardware.frequency;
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
    on_journal(&mut log, 0, |hardware| {
        hardware.frequency.write_memory(
            address(),
            word(0x56, 0x34, 0x12),
            MemoryWriteMode::ThreeBytes,
        );
        let other = FrequencyMemoryAddress::new(0x0a5).expect("eleven bits");
        hardware
            .frequency
            .write_memory(other, word(0x42, 0, 0), MemoryWriteMode::TwoBytes);
        // A second write of an address replaces its word.
        hardware
            .frequency
            .write_memory(other, word(0x43, 0, 0), MemoryWriteMode::TwoBytes);
    });
    assert_eq!(
        log.answers().frequency.words(),
        [
            (
                FrequencyMemoryAddress::new(0x0a5).expect("in the memory"),
                MemoryWord {
                    data: 0x43,
                    mode: 3
                }
            ),
            (
                address(),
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
    same(
        || devices(0),
        0,
        |hardware| {
            hardware.frequency.read_memory(address());
        },
        |hardware| {
            select(hardware);
            let fe = &mut hardware.frequency;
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
    let (unwritten, stored) = on_journal(&mut log, 0, |hardware| {
        let unwritten = hardware.frequency.read_memory(address()).word();
        hardware.frequency.write_memory(
            address(),
            word(0x56, 0x34, 0x12),
            MemoryWriteMode::ThreeBytes,
        );
        (unwritten, hardware.frequency.read_memory(address()).word())
    });
    assert_eq!((unwritten, stored), (0x00_0180, 0x12_3456));
}

#[test]
fn the_channel_index_is_restored_without_a_switch() {
    same(
        || devices(0),
        0,
        |hardware| {
            hardware
                .frequency
                .set_channel_index(Index::constant::<0x2c>())
        },
        |hardware| {
            hardware.frequency.modify_frequency_control(|w| {
                w.set_channel_index(0x2c);
            });
        },
    );
    let mut log = JournalLog::new(devices(0));
    on_journal(&mut log, 0, |hardware| {
        hardware
            .frequency
            .set_channel_index(Index::constant::<0x2c>())
    });
    assert_eq!(selected(&log), Some(0x2c));
}

/// The channel index that the control word selects.
fn selected(log: &JournalLog<impl oer_portable_machine_model::Answers>) -> Option<u8> {
    FrequencySynthesizer::channel_of(
        log.word(Region::of::<Unit>(), offset!(frequency_control::OFFSET))?,
    )
}

#[test]
fn a_switch_selects_its_index_pulses_and_its_clear_ends_the_pulse() {
    same(
        || devices(0),
        0,
        |hardware| {
            hardware
                .frequency
                .start_channel_switch(Index::constant::<0x31>());
            hardware.frequency.clear_channel_switch();
        },
        |hardware| {
            let fe = &mut hardware.frequency;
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
    on_journal(&mut log, 0, |hardware| {
        hardware
            .frequency
            .start_channel_switch(Index::constant::<0x31>())
    });
    assert_eq!(selected(&log), Some(0x31));
}

#[test]
fn the_ready_sample_is_one_read_of_the_status() {
    same(
        || devices(0),
        0,
        |hardware| {
            hardware.frequency.frequency_ready();
        },
        |hardware| {
            hardware.frequency.read_frequency_parameter_1_status();
        },
    );
}

/// The ready field reads not ready until its length has passed since the switch, ready from then on;
/// never ready, never; not said, as written.
#[test]
fn the_frequency_reads_ready_as_its_readiness_says() {
    for (readiness, expected) in [
        (Some(Readiness::AtFirstRead), [true, true, true]),
        (
            Some(Readiness::After(Duration::from_micros(3))),
            [false, false, true],
        ),
        (Some(Readiness::Never), [false, false, false]),
        (None, [false, false, false]),
    ] {
        let mut d = devices(0);
        if let Some(readiness) = readiness {
            d.frequency = FrequencySynthesizer::with_readiness(0, readiness);
        }
        let mut log = JournalLog::new(d);
        let found = on_journal(&mut log, 0, |hardware| {
            hardware
                .frequency
                .start_channel_switch(Index::constant::<0x31>());
            // The time runs from the switch, not from the clear of its pulse.
            hardware.time.advance(RunDuration::from_micros(1));
            hardware.frequency.clear_channel_switch();
            [(); 3].map(|()| {
                let ready = hardware.frequency.frequency_ready();
                hardware.time.advance(RunDuration::from_micros(1));
                ready
            })
        });
        assert_eq!(found, expected, "{readiness:?}");
    }
}

/// Stuck from a switch: ready at once after each switch before it, never
/// after it or any later one.
#[test]
fn the_frequency_sticks_from_the_switch_its_readiness_names() {
    let mut d = devices(0);
    d.frequency = FrequencySynthesizer::with_readiness(0, Readiness::StuckFrom(1));
    let mut log = JournalLog::new(d);
    let found = on_journal(&mut log, 0, |hardware| {
        [0x31, 0x32, 0x33].map(|index| {
            hardware
                .frequency
                .start_channel_switch(Index::from_byte(index));
            hardware.frequency.clear_channel_switch();
            hardware.frequency.frequency_ready()
        })
    });
    assert_eq!(found, [true, false, false]);
}

#[test]
fn the_module_reset_takes_the_address_bit_low_then_high() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_module_resetn`).
    same_over_fills(
        quiet,
        |hardware| {
            hardware.frequency.reset_module();
        },
        |hardware| {
            let frequency = &mut hardware.frequency;
            frequency.modify_frequency_control(|w| {
                w.clear_memory_address_high();
            });
            frequency.modify_frequency_control(|w| {
                w.set_memory_address_high();
            });
        },
    );
}

#[test]
fn the_bluetooth_filter_sets_bit_25_clears_bit_22_then_the_two_bits_above() {
    same_over_fills(
        quiet,
        |hardware| {
            hardware.frequency.configure_bt_filter();
        },
        |hardware| {
            let frequency = &mut hardware.frequency;
            frequency.modify_fbw_bt_filter_control(|w| {
                w.set_bit_25_opaque();
            });
            frequency.modify_fbw_bt_filter_control(|w| {
                w.clear_bit_22_opaque();
            });
            frequency.modify_fbw_bt_filter_control(|w| {
                w.set_bits_23_24_opaque(U32::constant::<0x0>());
            });
        },
    );
}

#[test]
fn the_frequency_control_is_one_fresh_read_of_its_field() {
    for control in [
        HardwareFrequencyDisable::Software,
        HardwareFrequencyDisable::Hardware,
    ] {
        same_on_frequency(
            |frequency| frequency.set_hardware_control(control),
            |frequency| {
                frequency.modify_frequency_control(|w| {
                    w.set_hardware_frequency_disable(control);
                });
            },
        );
    }
}

#[test]
fn the_baseband_mode_is_one_fresh_read_of_its_field() {
    for mode in [BasebandMode::Calibration, BasebandMode::Idle] {
        same_on_frequency(
            |frequency| frequency.set_baseband_mode(mode),
            |frequency| {
                frequency.modify_frequency_parameter_1_status(|w| {
                    w.set_baseband_mode(mode);
                });
            },
        );
    }
}

#[test]
fn the_initialization_ends_the_switch_then_sets_its_mode_then_its_two_images() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_reg_init`): the
    // default mode 0x42.
    same_on_frequency(
        |frequency| frequency.initialize_registers(),
        |frequency| {
            frequency.modify_frequency_control(|w| {
                w.clear_channel_switch_pulse()
                    .set_hardware_frequency_disable(HardwareFrequencyDisable::Hardware);
            });
            frequency.modify_frequency_control(|w| {
                w.set_bit_30_opaque();
            });
            frequency.modify_frequency_control(|w| {
                w.set_bits_22_29_opaque(0x42);
            });
            frequency.initialize_frequency_parameters_word_0024_opaque();
            frequency.initialize_frequency_parameters_frequency_parameter_1_status();
        },
    );
}

#[test]
fn a_memory_address_past_the_memory_does_not_exist() {
    assert_eq!(FrequencyMemoryAddress::new(0x800), None);
    assert_eq!(
        FrequencyMemoryAddress::new(0x7ff).map(FrequencyMemoryAddress::get),
        Some(0x7ff)
    );
    assert_eq!(
        FrequencyMemoryAddress::scaled::<7, { 255 + 6 }>(u8::MAX).get(),
        255 + 255 * 7 + 6
    );
}

#[test]
fn a_written_word_of_each_kind_is_its_fields_in_the_data_field() {
    // The data field is the low 24 bits; each kind's fields fill it.
    use oer_portable_machine_model::JournalLog;

    for (payload, data) in [
        (
            FrequencyMemoryPayload::CapAndSdm(
                PhyFrequencyMemoryRecordCapAndSdm::ZERO
                    .with_cap_low(0x56)
                    .with_cap_high_byte(0x34)
                    .with_sdm_low_byte(0x12),
            ),
            0x12_3456,
        ),
        (
            FrequencyMemoryPayload::SdmHigh(
                PhyFrequencyMemoryRecordSdmHigh::ZERO
                    .with_lower_middle(0x56)
                    .with_upper_middle(0x34)
                    .with_most_significant(0x12),
            ),
            0x12_3456,
        ),
        (
            FrequencyMemoryPayload::XtalDuty(
                PhyFrequencyMemoryRecordXtalDuty::ZERO.with_value(0x56),
            ),
            0x56,
        ),
        (
            FrequencyMemoryPayload::I2cCommand(
                PhyFrequencyI2cCommandCommand::ZERO
                    .with_block(0x56)
                    .with_register(0x34)
                    .with_data(0x12),
            ),
            0x12_3456,
        ),
    ] {
        for fill in [0, u32::MAX] {
            let mut log = JournalLog::new(quiet());
            on_journal(&mut log, fill, |hardware| {
                hardware.frequency.write_memory(
                    FrequencyMemoryAddress::new(0x5a5).expect("in the memory"),
                    payload,
                    MemoryWriteMode::ThreeBytes,
                );
            });
            assert_eq!(
                log.answers().frequency.words(),
                [(
                    FrequencyMemoryAddress::new(0x5a5).expect("in the memory"),
                    MemoryWord { data, mode: 7 }
                )]
            );
        }
    }
}

/// The model latches the RF read alone, by its mode: a pulse in another mode leaves the result as it
/// was before the first latch, and not as the word stored at its address.
#[test]
fn a_read_in_another_mode_latches_nothing() {
    let mut log = JournalLog::new(devices(0x00_0180));
    let read = on_journal(&mut log, 0, |hardware| {
        let fe = &mut hardware.frequency;
        fe.write_memory(
            FrequencyMemoryAddress::new(0).expect("in the memory"),
            FrequencyMemoryPayload::XtalDuty(
                PhyFrequencyMemoryRecordXtalDuty::ZERO.with_value(0x56),
            ),
            MemoryWriteMode::ThreeBytes,
        );
        fe.modify_i2c_number_control(|w| {
            w.set_memory_read_mode(U32::constant::<0>());
        });
        fe.modify_frequency_memory_read_control(|w| {
            w.set_read_pulse();
        });
        fe.read_frequency_memory_read_result().value()
    });
    assert_eq!(read, 0x00_0180);
}

#[test]
fn the_software_boundary_reads_the_number_control() {
    same_on_frequency(
        |frequency| frequency.observe_software_frequency_boundary(),
        |frequency| {
            let _ = frequency.read_i2c_number_control();
        },
    );
}

#[test]
fn the_filters_bandwidth_clears_two_bits_then_writes_both_selections() {
    // SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_bss_cbw40`): the selection is 0 at
    // 20 MHz and 1 at 40.
    for (bandwidth, selection) in [
        (FilterBandwidth::Mhz20, U32::constant::<0>()),
        (FilterBandwidth::Mhz40, U32::constant::<1>()),
    ] {
        same_on_frequency(
            |frequency| frequency.configure_bss_filter(bandwidth),
            |frequency| {
                frequency.modify_fbw_bt_filter_control(|w| {
                    w.clear_bit_16_opaque().clear_bit_19_opaque();
                });
                frequency.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_17_18_opaque(selection);
                });
                frequency.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_20_21_opaque(selection);
                });
            },
        );
    }
}

#[test]
fn the_number_addresses_are_two_in_the_control_and_nine_in_words_written_whole() {
    // Eleven addresses 1 to 11: the control keeps its other fields; each word holds six, the last
    // three places of the second and the third word zero.
    let addresses = PhyFrequencyI2cNumberAddresses::new(
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map(|address| U32::new(address).expect("five bits")),
    );
    same_over_fills(
        quiet,
        |hardware| hardware.frequency.configure_i2c_number_addresses(addresses),
        |hardware| {
            hardware.frequency.modify_i2c_number_control(|w| {
                w.set_bits_8_12_opaque(U32::constant::<1>())
                    .set_bits_13_17_opaque(U32::constant::<2>());
            });
            for (index, six) in [[3, 4, 5, 6, 7, 8], [9, 10, 11, 0, 0, 0], [0; 6]]
                .into_iter()
                .enumerate()
            {
                let [f0, f1, f2, f3, f4, f5] =
                    six.map(|address| U32::new(address).expect("five bits"));
                hardware.frequency.write_i2c_number_word(
                    Index::new(index).expect("three words"),
                    |w| {
                        w.set_bits_0_4_opaque(f0)
                            .set_bits_5_9_opaque(f1)
                            .set_bits_10_14_opaque(f2)
                            .set_bits_15_19_opaque(f3)
                            .set_bits_20_24_opaque(f4)
                            .set_bits_25_29_opaque(f5)
                            .set_bits_30_31_opaque(U32::ZERO);
                    },
                );
            }
        },
    );
}
