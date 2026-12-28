use super::{
    ChannelCbwFields, PhyFrequencyI2cNumberAddresses, bss_tx_offset, channel_cbw_fields,
    configure_i2c_number_addresses, configure_nrx_frequency,
    configure_nrx_frequency_between_samples, nrx_frequency_quotient, rv32_signed_div,
};
use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::FrequencyRegisters;
use oer_portable_values_bounded::bits::U32;
use std::{vec, vec::Vec};

fn changed(before: &[u32], after: &[u32]) -> Vec<u32> {
    before
        .iter()
        .zip(after)
        .map(|(before, after)| before ^ after)
        .filter(|bits| *bits != 0)
        .collect()
}

#[test]
fn bss_offsets_are_the_rom_branches_of_each_width_s_code() {
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz20).get(), 0);
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz40SecondaryAbove).get(), 2);
    assert_eq!(bss_tx_offset(PhyChannelWidth::Mhz40SecondaryBelow).get(), 1);
}

#[test]
fn channel_cbw_fields_are_the_rom_path_of_each_width_s_code() {
    // Codes 0, 2 and 3 through the path below 16: the code less two,
    // saturating, then the two flags.
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz20),
        cbw_fields(0, 0, 0, 0)
    );
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz40SecondaryAbove),
        cbw_fields(0, 0, 1, 1)
    );
    assert_eq!(
        channel_cbw_fields(PhyChannelWidth::Mhz40SecondaryBelow),
        cbw_fields(1, 1, 1, 1)
    );
}

#[test]
fn nrx_division_matches_the_complete_rv32_input_domain() {
    assert_eq!(rv32_signed_div(80, 0), -1);
    assert_eq!(rv32_signed_div(i32::MIN, -1), i32::MIN);
    assert_eq!(rv32_signed_div(-1_610_612_736, 7), -230_087_533);

    assert_eq!(nrx_frequency_quotient(0, 0), 0xffff_ffff);
    // The whole quotient; the field keeps its low 24 bits, 0x49_2493.
    assert_eq!(nrx_frequency_quotient(0x19, 7), 0xf249_2493);
    // The shift is the RV32 `sll`'s: its low five bits, so 0x20 shifts by
    // nothing and 0x21 by one.
    assert_eq!(nrx_frequency_quotient(0x20, 7), 11);
    assert_eq!(nrx_frequency_quotient(0x21, 7), 22);
}

#[test]
fn the_i2c_number_prefix_is_one_rmw_and_the_address_words_are_written_whole() {
    let addresses = PhyFrequencyI2cNumberAddresses::new([U32::constant::<0>(); 11]);
    let before = vec![u32::MAX; 31976 / 4];
    let mut after = before.clone();
    let mut registers = FrequencyRegisters::host(&mut after).expect("memory holds the block");
    configure_i2c_number_addresses(&mut registers, addresses);
    let control = registers.fe.read_i2c_number_control();
    assert_eq!(control.bits_8_12_opaque().get(), 0);
    assert_eq!(control.bits_13_17_opaque().get(), 0);
    assert_eq!(
        control.memory_read_mode().get(),
        3,
        "the RMW keeps the read mode"
    );
    let difference = changed(&before, &after);
    // The prefix word and the three address words, each from all ones.
    assert_eq!(difference.len(), 4);
    assert_eq!(
        difference.iter().filter(|bits| **bits == u32::MAX).count(),
        3
    );
    assert_eq!(
        difference
            .iter()
            .filter(|bits| bits.count_ones() == 10)
            .count(),
        1
    );
}

#[test]
fn the_i2c_number_prefix_takes_the_first_two_addresses() {
    let mut values = [U32::constant::<0>(); 11];
    values[0] = U32::constant::<0x15>();
    values[1] = U32::constant::<0x0a>();
    let addresses = PhyFrequencyI2cNumberAddresses::new(values);
    let mut memory = vec![0; 31976 / 4];
    let mut registers = FrequencyRegisters::host(&mut memory).expect("memory holds the block");
    configure_i2c_number_addresses(&mut registers, addresses);
    let control = registers.fe.read_i2c_number_control();
    assert_eq!(control.bits_8_12_opaque().get(), 0x15);
    assert_eq!(control.bits_13_17_opaque().get(), 0x0a);
}

#[test]
fn the_nrx_frequency_keeps_the_high_fields_it_read_and_stores_the_quotient() {
    for fill in [0, u32::MAX, 0x2300_0000] {
        let mut memory = vec![fill; 31976 / 4];
        let mut registers = FrequencyRegisters::host(&mut memory).expect("memory holds the block");
        let read = registers.wifi_bb.read_nrx_frequency_control();
        let shift = read.frequency_numerator_shift().get() + read.bits_29_31_opaque().get() * 0x20;
        configure_nrx_frequency(&mut registers, 2412);
        let written = registers.wifi_bb.read_nrx_frequency_control();
        assert_eq!(
            written.frequency_numerator_shift(),
            read.frequency_numerator_shift()
        );
        assert_eq!(written.bits_29_31_opaque(), read.bits_29_31_opaque());
        assert_eq!(
            written.frequency_reciprocal().get(),
            nrx_frequency_quotient(shift, 2412) & 0x00ff_ffff
        );
    }
}

#[test]
fn the_nrx_shift_comes_from_the_first_sample_and_the_high_fields_from_the_second() {
    // The first sample: shift selector 0x03 + 1 * 0x20.
    let mut memory = vec![0x2300_0000; 31976 / 4];
    let mut registers = FrequencyRegisters::host(&mut memory).expect("memory holds the block");
    let first_shift = 0x03 + 0x20;
    // The word the second sample reads: high fields 0x05 and 0.
    let second_low = oer_portable_values_bounded::bits::U32::<5>::new(0x05).expect("five bits");
    let second_high = oer_portable_values_bounded::bits::U32::<3>::new(0).expect("three bits");
    let second_shift = 0x05;
    assert_ne!(
        nrx_frequency_quotient(first_shift, 2412),
        nrx_frequency_quotient(second_shift, 2412)
    );
    let mut between_samples = 0;
    configure_nrx_frequency_between_samples(&mut registers, 2412, |registers| {
        between_samples += 1;
        registers.wifi_bb.modify_nrx_frequency_control(|w| {
            w.set_frequency_reciprocal(oer_portable_values_bounded::bits::U32::constant::<0>())
                .set_frequency_numerator_shift(second_low)
                .set_bits_29_31_opaque(second_high);
        });
    });
    assert_eq!(between_samples, 1);
    let written = registers.wifi_bb.read_nrx_frequency_control();
    assert_eq!(written.frequency_numerator_shift(), second_low);
    assert_eq!(written.bits_29_31_opaque(), second_high);
    assert_eq!(
        written.frequency_reciprocal().get(),
        nrx_frequency_quotient(first_shift, 2412) & 0x00ff_ffff
    );
}

/// The four fields' values, each checked to fit its field.
fn cbw_fields(
    tx_offset: u32,
    control_0: u32,
    control_1_high: u32,
    control_1_low: u32,
) -> ChannelCbwFields {
    ChannelCbwFields {
        tx_offset: U32::new(tx_offset).unwrap(),
        control_0: U32::new(control_0).unwrap(),
        control_1_high: U32::new(control_1_high).unwrap(),
        control_1_low: U32::new(control_1_low).unwrap(),
    }
}

#[test]
fn every_residue_is_the_value_modulo_the_field_s_power_of_two() {
    for value in 0..=u8::MAX {
        assert_eq!(
            crate::radio::phy::residue_of_four(u16::from(value)).get(),
            u32::from(value % 4)
        );
    }
}

/// The synthesizer's mode and bandwidth operations on the journal of
/// register accesses, each against the PAC's accessors with literal values
/// on a second journal, over memory of no bits and of every bit set.
mod operations {
    use oer_portable_values_bounded::bits::U32;

    use super::super::{configure_channel_cbw, set_baseband_mode};
    use crate::{
        phy_blocks_mut,
        radio::phy::{
            on_journal::{Placement, quiet, same_accesses},
            registers::FrequencyRegisters,
        },
        types::BasebandMode,
    };

    fn same_on_frequency(
        operation: impl for<'a> Fn(&mut FrequencyRegisters<Placement<'a>>),
        expected: impl for<'a> Fn(&mut FrequencyRegisters<Placement<'a>>),
    ) {
        for fill in [0, u32::MAX] {
            same_accesses(
                quiet,
                fill,
                |hardware| operation(&mut phy_blocks_mut(hardware).phy_frequency_channel_oracle),
                |hardware| expected(&mut phy_blocks_mut(hardware).phy_frequency_channel_oracle),
            );
        }
    }

    #[test]
    fn the_frequency_control_is_one_fresh_read_of_its_field() {
        use crate::types::PhyFrequencyControl;
        for control in [PhyFrequencyControl::Software, PhyFrequencyControl::Hardware] {
            same_on_frequency(
                |frequency| super::super::set_hardware_control(frequency, control),
                |frequency| {
                    frequency.fe.modify_frequency_control(|w| {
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
                |frequency| set_baseband_mode(frequency, mode),
                |frequency| {
                    frequency.fe.modify_frequency_parameter_1_status(|w| {
                        w.set_baseband_mode(mode);
                    });
                },
            );
        }
    }

    #[test]
    fn the_channel_bandwidth_writes_the_offset_then_the_three_fields() {
        // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`):
        // code 3 gives the offset 1, control 0 1, control 1 1 and 1; code 2
        // gives 0, 0, 1 and 1; code 0 gives 0, 0, 0 and 0.
        use crate::radio::phy::frequency::PhyChannelWidth;
        for (cbw, offset, control_0, high, low) in [
            (
                PhyChannelWidth::Mhz40SecondaryBelow,
                U32::constant::<1>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
            ),
            (
                PhyChannelWidth::Mhz40SecondaryAbove,
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<1>(),
                U32::constant::<1>(),
            ),
            (
                PhyChannelWidth::Mhz20,
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<0>(),
                U32::constant::<0>(),
            ),
        ] {
            same_on_frequency(
                |frequency| configure_channel_cbw(frequency, cbw),
                |frequency| {
                    frequency.wifi_mac.modify_channel_tx_offset_control(|w| {
                        w.set_primary_20_channel_offset(offset);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_0(|w| {
                        w.set_primary_position(control_0);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
                        w.set_width_mode(high);
                    });
                    frequency.wifi_bb.modify_channel_cbw_control_1(|w| {
                        w.set_channel_width(low);
                    });
                },
            );
        }
    }

    #[test]
    fn the_initialization_ends_the_switch_then_sets_its_mode_then_its_two_images() {
        // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_reg_init`): the
        // default mode 0x42.
        use crate::types::PhyFrequencyControl;
        // One placement's lifetime for every run: the operation, generic
        // over its placement, is named for it here.
        fn initialize(frequency: &mut FrequencyRegisters<Placement<'_>>) {
            super::super::initialize_registers(frequency);
        }
        same_on_frequency(initialize, |frequency| {
            frequency.fe.modify_frequency_control(|w| {
                w.clear_channel_switch_pulse()
                    .set_hardware_frequency_disable(PhyFrequencyControl::Hardware);
            });
            frequency.fe.modify_frequency_control(|w| {
                w.set_bit_30_opaque();
            });
            frequency.fe.modify_frequency_control(|w| {
                w.set_bits_22_29_opaque(0x42);
            });
            frequency
                .fe
                .initialize_frequency_parameters_word_0024_opaque();
            frequency
                .fe
                .initialize_frequency_parameters_frequency_parameter_1_status();
        });
    }

    #[test]
    fn a_read_s_restore_keeps_what_another_owner_changed_and_pulses_no_writer() {
        // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL: the read configuration is
        // taken only from a quiet engine, and its restore writes back the
        // address, the mode and the control alone.
        use oer_portable_machine_model::JournalLog;

        use super::super::{
            FrequencyMemoryAddress, capture_read_configuration, observe, read_memory,
            restore_read_configuration, set_hardware_control,
        };
        use crate::{radio::phy::on_journal::on_journal, types::PhyFrequencyControl};
        let mut log = JournalLog::new(quiet());
        on_journal(&mut log, 0, |hardware| {
            let frequency = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle;
            frequency.fe.modify_frequency_control(|w| {
                w.set_channel_switch_pulse();
            });
            assert!(capture_read_configuration(frequency).is_none());
            frequency.fe.modify_frequency_control(|w| {
                w.clear_channel_switch_pulse();
            });
            let saved = capture_read_configuration(frequency).expect("a quiet engine");
            set_hardware_control(frequency, PhyFrequencyControl::Software);
            read_memory(
                frequency,
                FrequencyMemoryAddress::new(0x400).expect("in the memory"),
            );
            frequency.fe.modify_frequency_control(|w| {
                w.set_channel_index(17);
            });
            restore_read_configuration(frequency, saved);
            let control = frequency.fe.read_frequency_control();
            assert_eq!(control.channel_index(), 17);
            assert_eq!(control.memory_address_low().get(), 0);
            assert!(!control.memory_address_high());
            assert_eq!(
                control.hardware_frequency_disable(),
                PhyFrequencyControl::Hardware
            );
            assert!(!control.memory_write_pulse());
            assert!(!control.channel_switch_pulse());
            assert_eq!(
                frequency
                    .fe
                    .read_i2c_number_control()
                    .memory_read_mode()
                    .get(),
                0
            );
            // A quiet memory is not ready.
            assert!(!observe(frequency).ready);
        });
    }

    #[test]
    fn a_written_word_of_each_kind_is_its_fields_in_the_data_field() {
        // The data field is the low 24 bits; each kind's fields fill it.
        use oer_portable_machine_model::JournalLog;

        use super::super::{FrequencyMemoryAddress, FrequencyMemoryPayload, write_memory};
        use crate::radio::phy::on_journal::on_journal;
        use oer_ip_espressif_fe_block::registers::layouts::PhyFrequencyI2cCommandCommand;
        use oer_ip_espressif_fe_block::registers::layouts::PhyFrequencyMemoryRecordCapAndSdm;
        use oer_ip_espressif_fe_block::registers::layouts::PhyFrequencyMemoryRecordSdmHigh;
        use oer_ip_espressif_fe_block::registers::layouts::PhyFrequencyMemoryRecordXtalDuty;
        use oer_soc_espressif_esp32s31_testing_models::phy::frequency::MemoryWord;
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
                    write_memory(
                        &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle,
                        FrequencyMemoryAddress::new(0x5a5).expect("in the memory"),
                        payload,
                        0x07,
                    );
                });
                assert_eq!(
                    log.answers().fe.frequency.words(),
                    [(0x5a5, MemoryWord { data, mode: 7 })]
                );
            }
        }
    }

    #[test]
    fn a_memory_address_past_the_memory_does_not_exist() {
        use super::super::FrequencyMemoryAddress;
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
}
