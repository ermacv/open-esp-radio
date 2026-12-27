use super::{packed_byte, packed_halfword, tx_baseband_gain_row, tx_gain_seed_rows};

#[test]
fn phy_baseband_gain_indices_match_the_rom_leaf() {
    assert_eq!(tx_baseband_gain_row(0x0080).get(), 1);
    assert_eq!(tx_baseband_gain_row(0x0100).get(), 2);
    assert_eq!(tx_baseband_gain_row(0x0020).get(), 3);
    assert_eq!(tx_baseband_gain_row(0x00a0).get(), 4);
    assert_eq!(tx_baseband_gain_row(0).get(), 0);
    assert_eq!(tx_baseband_gain_row(u16::MAX).get(), 0);
}

#[test]
fn tx_gain_seed_view_crosses_the_owned_field_boundary_explicitly() {
    let image = crate::channel::PhyWifiTxGainImage {
        seed: [
            0x0100_0000,
            0x0302_0000,
            0x0504_0000,
            0x0706_0000,
            0x0908_0000,
            0x0b0a_0000,
        ],
        output_32: [
            0x0f0e_0d0c,
            0x1312_1110,
            0x1716_1514,
            0x1b1a_1918,
            0,
            0,
            0,
            0,
        ],
        output_64: [0; 16],
        output_72: [0; 16],
        config: 0,
    };

    let rows = tx_gain_seed_rows(&image);
    assert_eq!(rows[2][2], 0);
    assert_eq!(rows[2][3], 0x0b0a);
    assert_eq!(rows[3][0], 0x0d0c);
    assert_eq!(rows[4][3], 0x1b1a);
    let mut words = [0; 16];
    words[0] = 0x0f0e_0d0c;
    assert_eq!(
        packed_halfword(
            &words,
            super::TxGainEntry::new(1).expect("an index of the table")
        ),
        0x0f0e
    );
    assert_eq!(
        packed_byte(
            &image.output_32,
            super::TxGainEntry::new(3).expect("an index of the table")
        ),
        0x0f
    );
}

/// The halfwords two a word, the low half first.
fn halfwords(of: impl Fn(u16) -> u16) -> [u32; 16] {
    core::array::from_fn(|word| {
        let low = 2 * u16::try_from(word).expect("sixteen words");
        u32::from(of(low)) | u32::from(of(low + 1)) << 16
    })
}

/// Any devices: a publication reads the table's base alone, zero here.
fn devices() -> oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices<
    oer_portable_machine_model::AsWritten,
> {
    use oer_soc_espressif_esp32s31_testing_models::{
        host_idle::HostIdle,
        phy::{
            devices::PhyDevices,
            pbus::{PbusScript, WifiBaseband},
        },
    };
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        oer_portable_machine_model::AsWritten,
    )
}

/// The Wi-Fi bank: 32 entries from the memory's base, each of its own two gains and byte, its seed
/// by its baseband gain. The seed's last two rows are the first four words of the bytes, as the
/// vendor's one array holds them.
///
/// SOURCE: `libphy.a[phy_tx_gain.o]::phy_set_tx_gain_mem_new`.
#[test]
fn the_wifi_bank_is_thirty_two_entries_from_the_base() {
    use oer_soc_espressif_esp32s31_hal::{radio::phy::memory, types::PhyGainMemoryEntry};
    const GAINS: [u16; 5] = [0, 0x0080, 0x0100, 0x0020, 0x00a0];
    const SEEDS: [[u16; 4]; 5] = [
        [0x1000, 0x1001, 0x1002, 0x1003],
        [0x1004, 0x1005, 0x1006, 0x1007],
        [0x1008, 0x1009, 0x100a, 0x100b],
        [0x4140, 0x4342, 0x4544, 0x4746],
        [0x4948, 0x4b4a, 0x4d4c, 0x4f4e],
    ];
    let image = crate::channel::PhyWifiTxGainImage {
        seed: [
            0x1001_1000,
            0x1003_1002,
            0x1005_1004,
            0x1007_1006,
            0x1009_1008,
            0x100b_100a,
        ],
        // The bytes 0x40 to 0x5f.
        output_32: core::array::from_fn(|word| {
            let first = 0x40 + 4 * u8::try_from(word).expect("eight words");
            u32::from_le_bytes([first, first + 1, first + 2, first + 3])
        }),
        output_64: halfwords(|entry| GAINS[usize::from(entry % 5)]),
        output_72: halfwords(|entry| 0x0300 + entry),
        config: 0x0123,
    };
    crate::journal_runs::same(
        devices,
        |_, hardware, _| super::publish_phy_tx_gain_memory(hardware, &image),
        |_, hardware| {
            assert_eq!(memory::read_table_memory_base_index(hardware), 0);
            for entry in 0..32_u8 {
                let row = usize::from(entry % 5);
                memory::program_gain_memory_entry(
                    hardware,
                    PhyGainMemoryEntry::transmit(
                        entry,
                        0x0300 + u16::from(entry),
                        GAINS[row],
                        0x40 + entry,
                        SEEDS[row],
                        0x0123,
                    ),
                );
            }
        },
    );
}

/// The Bluetooth bank: 16 entries behind the Wi-Fi bank's 32, each of its own two gains and byte,
/// its seed by its baseband gain.
///
/// SOURCE: archive `phy_bt_get_tx_tab_new` over `phy_set_tx_gain_mem_new`.
#[test]
fn the_bluetooth_bank_is_sixteen_entries_behind_the_wifi_bank() {
    use crate::calibration::bluetooth::PhyBluetoothBasebandGain as Gain;
    use oer_soc_espressif_esp32s31_hal::{radio::phy::memory, types::PhyGainMemoryEntry};
    const GAINS: [(Gain, u16, [u16; 4]); 3] = [
        (Gain::Zero, 0, [0x1000, 0x1001, 0x1002, 0x1003]),
        (Gain::Half, 0x0080, [0x1004, 0x1005, 0x1006, 0x1007]),
        (Gain::Full, 0x0100, [0x1008, 0x1009, 0x100a, 0x100b]),
    ];
    let image = crate::calibration::bluetooth::PhyBluetoothTxGainImage {
        seed: [
            0x1001_1000,
            0x1003_1002,
            0x1005_1004,
            0x1007_1006,
            0x1009_1008,
            0x100b_100a,
        ],
        output_32: core::array::from_fn(|entry| 0x40 + u8::try_from(entry).expect("sixteen")),
        output_64: core::array::from_fn(|entry| GAINS[entry % 3].0),
        output_72: core::array::from_fn(|entry| 0x0300 + u16::try_from(entry).expect("sixteen")),
        config: 0x0123,
    };
    crate::journal_runs::same(
        devices,
        |_, hardware, _| super::publish_bluetooth_tx_gain_memory(hardware, &image),
        |_, hardware| {
            assert_eq!(memory::read_table_memory_base_index(hardware), 0);
            for entry in 0..16_u8 {
                let (_, gain, seed) = GAINS[usize::from(entry % 3)];
                memory::program_gain_memory_entry(
                    hardware,
                    PhyGainMemoryEntry::transmit(
                        32 + entry,
                        0x0300 + u16::from(entry),
                        gain,
                        0x40 + entry,
                        seed,
                        0x0123,
                    ),
                );
            }
        },
    );
}

/// ROM `phy_reg_init`'s children in its order, over its two parameters.
fn vendor_register_init(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::CalibrationAccess,
    parameter_121: u8,
    parameter_120: u8,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, baseband, frequency, power_detector};
    baseband::enable_iq_correction(registers);
    agc::initialize_registers(registers, parameter_121, parameter_120);
    agc::set_saturation_gain(registers, 0x0008_1825);
    baseband::initialize_baseband(registers);
    baseband::configure_watchdog(registers);
    baseband::configure_tx_pa_on(registers);
    agc::enable_rx_11b_optimization(registers);
    power_detector::configure_background(registers);
    baseband::configure_noise_floor_auto(registers);
    agc::configure_antenna(registers);
    frequency::configure_bt_filter(registers);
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
                    parameter_121: 0x4b,
                    parameter_120: 0x47,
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, memory};
    crate::journal_runs::same(
        devices,
        |_, hardware, _| {
            super::configure_phy_rx_table(
                hardware,
                crate::calibration::baseband::PhyRxTableInitParameters {
                    parameter_121: 0x4b,
                },
            );
        },
        |_, hardware| {
            for entry in 0..79 {
                memory::program_gain_memory_entry(
                    hardware,
                    memory::PhyGainMemoryEntry::receive_table(entry, crate::analog::pbus::RX_PATH),
                );
            }
            vendor_register_init(hardware, 0x4b, 79);
            agc::update_baseband_registers(hardware);
            agc::enable(hardware);
        },
    );
}
