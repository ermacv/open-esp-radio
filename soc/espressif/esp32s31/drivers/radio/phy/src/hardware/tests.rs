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
