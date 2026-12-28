use crate::journal_runs::same_over_fills;
use crate::tx::gain::{BasebandGain, Gain, Image};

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
                radio: 0x0300 + u16::from(entry_byte),
                baseband: GAINS[entry % 3].0,
                digital: 0x40 + entry_byte,
            }
        }),
        config: crate::IqCorrection::new(2, 35),
    }
}

/// The entries of [`image`] from the memory's entry `first`, by the HAL's operation.
fn vendor_bank(
    hardware: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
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
                0x0300 + u16::from(entry),
                gain,
                0x40 + entry,
                seed,
                0x0123,
            ),
        );
    }
}

/// Any devices: a publication reads the table's base alone, zero here.
fn devices() -> oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices<
    oer_portable_machine_model::AsWritten,
> {
    use oer_ip_espressif_fe_model::pbus::PbusScript;
    use oer_portable_machine_model::host_idle::HostIdle;
    use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
    use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        oer_portable_machine_model::AsWritten,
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
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::CalibrationAccess,
    parameter_121: u8,
    parameter_120: u8,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, baseband, frequency};
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
        .enable_iq_correction_modes();
    agc::initialize_limits(registers, parameter_121);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_agc(registers)
        .set_gain_parameters(parameter_121, parameter_120);
    agc::initialize_forced_gain(registers);
    agc::set_saturation_gain(registers, 0x0008_1825);
    baseband::initialize_baseband(registers);
    baseband::configure_watchdog(registers);
    crate::hardware::configure_phy_tx_pa_on(registers);
    agc::enable_rx_11b_optimization(registers);
    crate::hardware::configure_phy_power_detector_background(registers);
    baseband::configure_noise_floor_auto(registers);
    agc::configure_antenna(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers)
        .configure_bt_filter();
    frequency::enable_mac_baseband(registers);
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
                    wifi: crate::calibration::baseband::TableLimit::number(0x4b),
                    shared: crate::calibration::baseband::TableLimit::number(0x47),
                },
            );
        },
        |_, hardware| vendor_register_init(hardware, 0x4b, 0x47),
    );
}

/// The RX table's 79 entries, the register init over the table's own last index, the AGC's update
/// and its enable.
///
/// SOURCE: `libphy.a[phy_rx_gain.o]::phy_rx_table_init`.
#[test]
fn the_rx_table_is_seventy_nine_entries_the_register_init_and_the_agc() {
    use oer_soc_espressif_esp32s31_hal::radio::phy::agc;
    crate::journal_runs::same(
        devices,
        |_, hardware, _| {
            super::configure_phy_rx_table(
                hardware,
                crate::calibration::baseband::PhyRxTableInitParameters {
                    wifi: crate::calibration::baseband::TableLimit::number(0x4b),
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
            vendor_register_init(hardware, 0x4b, 79);
            agc::update_baseband_registers(hardware);
            agc::enable(hardware);
        },
    );
}

#[test]
fn the_pa_on_configuration_writes_its_six_edges_by_turns() {
    // SOURCE: ROM_REV0_PHY_REGISTER_INITIALIZATION (`phy_tx_paon_set`): the baseband's halves hold
    // their own tests in the HAL.
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband, front_end_baseband};
    same_over_fills(
        devices,
        |hardware| super::configure_phy_tx_pa_on(hardware),
        |hardware| {
            baseband::configure_tx_pa_on_control(hardware);
            front_end_baseband(hardware).modify_tx_pa_control_0(|w| {
                w.set_bits_8_15_opaque(0x78);
            });
            baseband::configure_tx_pa_on_table(hardware);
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::{baseband, front_end_baseband};
    same_over_fills(
        devices,
        |hardware| super::configure_phy_i2c_tx_rate(hardware),
        |hardware| {
            baseband::configure_i2c_tx_rate(hardware);
            let fe = front_end_baseband(hardware);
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
fn the_bss_bandwidth_ends_with_the_front_end_s_filter() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL: the filter's selection is 0 for code 0 and 1 for
    // any other.
    use oer_portable_values_bounded::bits::U32;
    use oer_soc_espressif_esp32s31_hal::radio::phy::{frequency, front_end_frequency};
    for (width, selection) in [
        (crate::PhyChannelWidth::Mhz20, U32::constant::<0>()),
        (
            crate::PhyChannelWidth::Mhz40SecondaryAbove,
            U32::constant::<1>(),
        ),
        (
            crate::PhyChannelWidth::Mhz40SecondaryBelow,
            U32::constant::<1>(),
        ),
    ] {
        same_over_fills(
            devices,
            |hardware| super::configure_phy_bss_bandwidth(hardware, width),
            |hardware| {
                frequency::configure_bss_cbw(hardware, width);
                let fe = front_end_frequency(hardware);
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::{clock, front_end_clocks};
    same_over_fills(
        devices,
        |hardware| super::open_phy_front_end_clocks(hardware),
        |hardware| {
            let fe = front_end_clocks(hardware);
            fe.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x7>())
                    .set_bits_5_8_opaque(U32::constant::<0xf>());
            });
            fe.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Open);
            });
            clock::open_baseband(hardware);
        },
    );
    same_over_fills(
        devices,
        |hardware| super::close_phy_front_end_clocks(hardware),
        |hardware| {
            let fe = front_end_clocks(hardware);
            fe.write_word_0400_opaque(|w| {
                w.set_bits_0_2_opaque(U32::constant::<0x0>())
                    .set_bits_5_8_opaque(U32::constant::<0x0>());
            });
            fe.modify_word_0800_opaque(|w| {
                w.set_bits_0_1_opaque(Bits0_1Opaque::Closed);
            });
            clock::close_baseband(hardware);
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
            let fe = front_end_baseband(hardware);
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
            let fe = front_end_baseband(hardware);
            fe.modify_iq_correction_control(|w| {
                w.set_rx_iq_correction_mode_high();
            });
            fe.modify_iq_correction_aux(|w| {
                w.set_tx_iq_correction_mode_high();
            });
            fe.modify_iq_correction_control(|w| {
                w.clear_rx_iq_correction_mode_low();
            });
            pbus(hardware).modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Disabled);
            });
        },
    );
}
