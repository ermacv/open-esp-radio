use oer_ip_espressif_fe_block::registers::dictionaries::IqCoefficientSource;
use oer_ip_espressif_wifi_bb_block::agc::GainIndex;
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{AgcUpdate, BssCbw40Digital};

use crate::journal_runs::same_over_fills;
use crate::tx::gain::{BasebandGain, Gain, Image};
use oer_portable_values_bounded::bits::{U8, U16};

/// The seed's rows, each halfword its own.
const SEED: [[u16; 4]; 3] = [
    [0x100, 0x101, 0x102, 0x103],
    [0x104, 0x105, 0x106, 0x107],
    [0x108, 0x109, 0x10a, 0x10b],
];

/// The baseband gains by the ROM's leaf `phy_txbbgain_to_index`: each with its row of the seed.
const GAINS: [(BasebandGain, u16, [u16; 4]); 3] = [
    (BasebandGain::Zero, 0, SEED[0]),
    (BasebandGain::Half, 0x0080, SEED[1]),
    (BasebandGain::Full, 0x0100, SEED[2]),
];

/// A table whose every entry has values of its own and the three baseband gains in turn.
fn image<const N: usize>() -> Image<N> {
    Image {
        seed: SEED.map(crate::TransmitDcPoints::of),
        gains: core::array::from_fn(|entry| {
            let entry_byte = u8::try_from(entry).expect("a table's entry");
            Gain {
                radio: U8::new(entry_byte).expect("six bits"),
                baseband: GAINS[entry % 3].0,
                digital: 0x40 + entry_byte,
            }
        }),
        config: oer_ip_espressif_fe_block::iq_correction::IqCorrection::new(2, 35),
    }
}

/// The entries of [`image`] from the memory's entry `first`, by the HAL's operation.
fn vendor_bank(
    hardware: &mut impl oer_soc_espressif_esp32s31_hal::radio::owner::SharedPhyAccess,
    first: u8,
    entries: u8,
) {
    use oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry;
    assert_eq!(
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
            .table_base_index()
            .byte(),
        0
    );
    for entry in 0..entries {
        let (_, gain, seed) = GAINS[usize::from(entry % 3)];
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(hardware).write_gain_entry(
            PhyGainMemoryEntry::transmit(
                oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(first + entry),
                oer_ip_espressif_fe_block::pbus_memory::TransmitGain {
                    radio: U8::new(entry).expect("six bits"),
                    baseband: U16::new(gain).expect("nine bits"),
                    digital: 0x40 + entry,
                },
                seed.map(|code| {
                    oer_ip_espressif_fe_block::pbus_memory::DcCode::new(code).expect("nine bits")
                }),
                // Its word is 0x0123.
                oer_ip_espressif_fe_block::iq_correction::IqCorrection::new(2, 35),
            ),
        );
    }
}

/// Any devices: a publication reads the table's base alone, zero here.
fn devices() -> oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices<
    oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
> {
    use oer_ip_espressif_fe_model::pbus::PbusScript;
    use oer_portable_machine_model::host_idle::HostIdle;
    use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
    use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        oer_soc_espressif_esp32s31_testing_models::facts::FromFacts,
    )
}

/// The Wi-Fi bank: 32 entries from the memory's base, each of its own two gains and byte, its seed
/// by its baseband gain.
///
/// SOURCE: `libphy.a[phy_tx_gain.o]::phy_set_tx_gain_mem_new`.
#[test]
fn the_wifi_bank_is_thirty_two_entries_from_the_base() {
    crate::journal_runs::same(
        devices,
        |_, hardware, _| super::publish_phy_tx_gain_memory(hardware, &image()),
        |_, hardware| vendor_bank(hardware, 0, 32),
    );
}

/// The Bluetooth bank: 16 entries behind the Wi-Fi bank's 32.
///
/// SOURCE: archive `phy_bt_get_tx_tab_new` over `phy_set_tx_gain_mem_new`.
#[test]
fn the_bluetooth_bank_is_sixteen_entries_behind_the_wifi_bank() {
    crate::journal_runs::same(
        devices,
        |_, hardware, _| super::publish_bluetooth_tx_gain_memory(hardware, &image()),
        |_, hardware| vendor_bank(hardware, 32, 16),
    );
}

/// ROM `phy_reg_init`'s children in its order, over its two parameters.
fn vendor_register_init(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::radio::owner::CalibrationAccess,
    parameter_121: GainIndex,
    parameter_120: GainIndex,
) {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .enable_iq_corrections();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
        .initialize_limits(parameter_121);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_agc(registers)
        .set_gain_parameters(parameter_121, parameter_120);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).initialize_forced_gain();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
        .initialize_saturation_gain();
    crate::hardware::initialize_phy_baseband(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_watchdog();
    crate::hardware::configure_phy_tx_pa_on(registers);
    crate::hardware::configure_phy_11b_optimization(registers);
    crate::hardware::configure_phy_power_detector_background(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(registers)
        .configure_noise_floor_auto();
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers).configure_antenna();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers)
        .configure_bt_filter();
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(registers).enable_mac_side();
}

/// SOURCE: complete rev0 ROM `phy_reg_init` at 0x2f82_3ef8.
#[test]
fn the_register_init_is_the_rom_s_twelve_children() {
    crate::journal_runs::same(
        devices,
        |_, hardware, _| {
            super::configure_phy_registers(
                hardware,
                crate::calibration::baseband::PhyRegisterInitParameters {
                    wifi: crate::calibration::baseband::TableLimit::constant::<0x4b>(),
                    shared: crate::calibration::baseband::TableLimit::constant::<0x47>(),
                },
            );
        },
        |_, hardware| {
            vendor_register_init(
                hardware,
                GainIndex::constant::<0x4b>(),
                GainIndex::constant::<0x47>(),
            )
        },
    );
}

/// The RX table's 79 entries, the register init over the table's own last index, the AGC's update
/// and its enable.
///
/// SOURCE: `libphy.a[phy_rx_gain.o]::phy_rx_table_init`.
#[test]
fn the_rx_table_is_seventy_nine_entries_the_register_init_and_the_agc() {
    crate::journal_runs::same(
        devices,
        |_, hardware, _| {
            super::configure_phy_rx_table(
                hardware,
                crate::calibration::baseband::PhyRxTableInitParameters {
                    wifi: crate::calibration::baseband::TableLimit::constant::<0x4b>(),
                },
            );
        },
        |_, hardware| {
            for entry in 0..79 {
                oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(hardware).write_gain_entry(
                    oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry::receive_table(
                        oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(entry),
                        crate::analog::pbus::RX_PATH,
                    ),
                );
            }
            vendor_register_init(
                hardware,
                GainIndex::constant::<0x4b>(),
                GainIndex::constant::<79>(),
            );
            crate::hardware::configure_phy_bb_agc_register_update(hardware);
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware).enable();
        },
    );
}

#[test]
fn the_pa_on_configuration_writes_its_six_edges_by_turns() {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_tx_paon_set`): the baseband's halves hold
    // their own tests in its block.
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband;
    same_over_fills(
        devices,
        |hardware| super::configure_phy_tx_pa_on(hardware),
        |hardware| {
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(hardware)
                .configure_tx_pa_on_control();
            front_end_baseband(hardware).modify_tx_pa_control_0(|w| {
                w.set_bits_8_15_opaque(0x78);
            });
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband_configuration(hardware)
                .configure_tx_pa_on_table();
            front_end_baseband(hardware).modify_tx_pa_control_1(|w| {
                w.set_bits_16_31_opaque(0xa0e);
            });
            front_end_baseband(hardware).modify_tx_pa_control_1(|w| {
                w.set_pa_on_bt_delay(0xc8);
            });
        },
    );
}

#[test]
fn the_i2c_transmit_rate_writes_the_mac_s_fields_then_the_gain_compensation() {
    // SOURCE: BLOB_LIBPHY_CALIBRATION_20260907.
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband;
    same_over_fills(
        devices,
        |hardware| super::configure_phy_i2c_tx_rate(hardware),
        |hardware| {
            oer_soc_espressif_esp32s31_hal::radio::phy::mac_i2c_tx_rate(hardware).configure();
            let mut fe = front_end_baseband(hardware);
            fe.modify_tx_gain_compensation(|w| {
                w.set_bits_0_7_opaque(0x0);
            });
            fe.modify_tx_gain_compensation(|w| {
                w.set_bits_8_15_opaque(0xfb);
            });
            fe.modify_tx_gain_compensation(|w| {
                w.set_bits_16_23_opaque(0x3);
            });
            fe.modify_tx_gain_compensation(|w| {
                w.set_bits_24_31_opaque(0x0);
            });
        },
    );
}

#[test]
fn the_bss_bandwidth_is_the_mac_s_offset_the_modem_s_state_and_the_front_end_s_filter() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL: the primary channel's offset is 2 for bandwidth code
    // 2, 1 for 3 and 0 otherwise; the modem's 40 MHz state clears its adjacent bit 3 either way; the
    // filter's selection is 0 for code 0 and 1 for any other.
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{
        front_end_frequency, mac_channel_offset, modem_baseband,
    };
    for (width, offset, state, selection) in [
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz20,
            U32::constant::<0>(),
            BssCbw40Digital::Disabled,
            U32::constant::<0>(),
        ),
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<2>(),
            BssCbw40Digital::Enabled,
            U32::constant::<1>(),
        ),
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
            BssCbw40Digital::Enabled,
            U32::constant::<1>(),
        ),
    ] {
        same_over_fills(
            devices,
            |hardware| super::configure_phy_bss_bandwidth(hardware, width),
            |hardware| {
                mac_channel_offset(hardware).modify_channel_tx_offset_control(|w| {
                    w.set_primary_20_channel_offset(offset);
                });
                modem_baseband(hardware).set_40mhz(state);
                let mut fe = front_end_frequency(hardware);
                fe.modify_fbw_bt_filter_control(|w| {
                    w.clear_bit_16_opaque().clear_bit_19_opaque();
                });
                fe.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_17_18_opaque(selection);
                });
                fe.modify_fbw_bt_filter_control(|w| {
                    w.set_bits_20_21_opaque(selection);
                });
            },
        );
    }
}

#[test]
fn the_clocks_open_and_close_with_two_words_of_the_front_end_then_the_baseband_s() {
    // SOURCE: ROM_REV0_PHY_OPEN_FE_BB_CLK, BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
    use oer_ip_espressif_fe_block::registers::word_0800_opaque::Bits0_1Opaque;
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks;
    same_over_fills(
        devices,
        |hardware| super::open_phy_front_end_clocks(hardware),
        |hardware| {
            let mut fe = front_end_clocks(hardware);
            fe.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x7>())
                    .set_bits_5_8_opaque(U32::constant::<0xf>());
            });
            fe.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Open);
            });
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband_clock(hardware).open();
        },
    );
    same_over_fills(
        devices,
        |hardware| super::close_phy_front_end_clocks(hardware),
        |hardware| {
            let mut fe = front_end_clocks(hardware);
            fe.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x0>())
                    .set_bits_5_8_opaque(U32::constant::<0x0>());
            });
            fe.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Closed);
            });
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband_clock(hardware).close();
        },
    );
}

#[test]
fn the_power_detector_s_three_operations_end_with_the_circuit_s_mode_and_the_background_bit() {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR: the front end's writes hold their own tests in its
    // block.
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, power_detector};
    same_over_fills(
        devices,
        |hardware| {
            super::initialize_phy_power_detector(hardware);
            super::configure_phy_power_detector_enabled(hardware);
            super::configure_phy_power_detector_background(hardware);
        },
        |hardware| {
            front_end_baseband(hardware).initialize_power_detector_registers();
            power_detector::select_initialization_mode(hardware);
            front_end_baseband(hardware).configure_power_detector_enabled();
            power_detector::select_initialization_mode(hardware);
            front_end_baseband(hardware).configure_power_detector_enabled();
            power_detector::select_initialization_mode(hardware);
            front_end_baseband(hardware).modify_power_detector_control(|w| {
                w.set_bit_16_opaque();
            });
        },
    );
}

#[test]
fn the_front_end_initialization_writes_pbus_s_bit_its_prefix_the_table_base_0xa0_and_its_suffix() {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT (`phy_fe_reg_init`): the suffix's twelve edges hold their
    // own test in the block.
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, front_end_clocks, pbus};
    same_over_fills(
        devices,
        |hardware| super::configure_phy_front_end_registers(hardware),
        |hardware| {
            pbus(hardware).modify_read_result_0(|w| {
                w.set_bit_20_opaque();
            });
            let mut fe = front_end_baseband(hardware);
            fe.modify_word_0c08_opaque(|w| {
                w.set_bit_25_opaque();
            });
            fe.modify_word_0c08_opaque(|w| {
                w.set_bit_26_opaque();
            });
            fe.modify_front_end_clear_control(|w| {
                w.clear_bit_8_opaque();
            });
            front_end_clocks(hardware).modify_table_memory_index_source(|w| {
                w.set_base_index(0xa0);
            });
            front_end_baseband(hardware).initialize_front_end_suffix();
        },
    );
}

#[test]
fn the_root_correction_s_end_raises_the_high_modes_lowers_the_receive_low_and_the_status() {
    // SOURCE: BLOB_LIBPHY_PHY_RX_CAL.
    use oer_ip_espressif_fe_block::registers::status_clock_force::Bit15Opaque;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{front_end_baseband, pbus};
    same_over_fills(
        devices,
        |hardware| super::end_phy_rxiq_root_correction(hardware),
        |hardware| {
            let mut fe = front_end_baseband(hardware);
            fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_coefficient_source(IqCoefficientSource::GainMemory);
            });
            fe.modify_iq_correction_control(|w| {
                w.clear_rx_iq_correction_enable();
            });
            pbus(hardware).modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Disabled);
            });
        },
    );
}

#[test]
fn the_channel_bandwidth_writes_the_mac_s_offset_then_the_baseband_s_fields() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_bb_cbw_chan_cfg`): the offset is 1 for code 3 and 0
    // for the others; the baseband's three fields hold their own test in its block.
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband_channel, mac_channel_offset};
    for (width, offset) in [
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz20,
            U32::constant::<0>(),
        ),
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<0>(),
        ),
        (
            oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
        ),
    ] {
        same_over_fills(
            devices,
            |hardware| super::configure_phy_channel_bandwidth(hardware, width),
            |hardware| {
                mac_channel_offset(hardware).modify_channel_tx_offset_control(|w| {
                    w.set_primary_20_channel_offset(offset);
                });
                baseband_channel(hardware).configure_width(width);
            },
        );
    }
}

#[test]
fn the_baseband_initialization_puts_the_receiver_s_frequency_and_the_agc_mode_between_its_parts() {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_bb_reg_init`): the prefix, the NRX frequency's
    // image, the middle, the AGC's update mode, the tail. Each part holds its own test in its block.
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{
        baseband_channel, baseband_configuration, modem_baseband,
    };
    same_over_fills(
        devices,
        |hardware| super::initialize_phy_baseband(hardware),
        |hardware| {
            baseband_configuration(hardware).initialize_baseband_prefix();
            baseband_channel(hardware).modify_nrx_frequency_control(|w| {
                w.set_frequency_reciprocal(U32::constant::<0x433af>());
            });
            baseband_channel(hardware).modify_nrx_frequency_control(|w| {
                w.set_frequency_numerator_shift(U32::constant::<0x17>());
            });
            baseband_configuration(hardware).initialize_baseband_middle();
            modem_baseband(hardware).set_agc_update(AgcUpdate::Initialization);
            baseband_configuration(hardware).initialize_baseband_tail();
        },
    );
}

#[test]
fn the_agc_update_ends_with_the_modem_s_register_updates_enabled() {
    // SOURCE: ROM_REV0_PHY_AGC: the modem's update follows the baseband's fourteen.
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband_receiver_agc, modem_baseband};
    same_over_fills(
        devices,
        |hardware| super::configure_phy_bb_agc_register_update(hardware),
        |hardware| {
            let (mut receiver, mut agc) = baseband_receiver_agc(hardware);
            receiver.update(&mut agc);
            modem_baseband(hardware).set_agc_update(AgcUpdate::RegisterUpdatesEnabled);
        },
    );
}

#[test]
fn the_transmit_capacitance_is_command_slot_one_to_txrf_register_2() {
    // SOURCE: ROM_REV0_PHY_I2C.
    same_over_fills(
        devices,
        |hardware| {
            super::publish_phy_tx_cap(hardware, crate::analog::i2c::TxCapacitorByte::read(0x9c))
        },
        |hardware| {
            oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(hardware).write_command_slot(
                oer_portable_values_bounded::Index::constant::<1>(),
                oer_soc_espressif_esp32s31_hal::analog_i2c::Address::new(0x6b, 2),
                0x9c,
            );
        },
    );
}
