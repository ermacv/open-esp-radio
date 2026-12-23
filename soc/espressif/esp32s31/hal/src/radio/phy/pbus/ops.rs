//! PBus register operations over the generated PHY PBus block.
//!
//! Register identities, multifunction fields and packed result windows come
//! from complete rev0 ROM PBus and clock-force bodies cited in the SVD.

#![forbid(unsafe_code)]

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::fe::{PhyPbus, status_clock_force};

/// Publish one of the four reviewed force-TX/RX transition phases.
///
/// SOURCE: ROM_REV0_PHY_CLOCK_FORCE.
pub(crate) fn set_force_txrx_mode<P: Placement>(
    pbus: &mut PhyPbus<P>,
    phase: crate::types::PhyForceTxRxPhase,
) {
    pbus.modify_status_clock_force(|w| {
        w.set_bits_8_11_opaque(phase);
    });
}

/// Enable or disable the PBus work-mode selector.
///
/// SOURCE: ROM_REV0_PHY_PBUS.
pub(crate) fn set_work_mode<P: Placement>(
    pbus: &mut PhyPbus<P>,
    mode: oer_soc_espressif_esp32s31_pac::fe::mode::WorkModeEnable,
) {
    pbus.modify_mode(|w| {
        w.set_work_mode_enable(mode);
    });
}

/// Enable or disable the PBus debug-mode selector.
///
/// SOURCE: ROM_REV0_PHY_PBUS.
pub(crate) fn set_debug_mode<P: Placement>(
    pbus: &mut PhyPbus<P>,
    mode: oer_soc_espressif_esp32s31_pac::fe::pbus_command::DebugModeEnable,
) {
    pbus.modify_pbus_command(|w| {
        w.set_debug_mode_enable(mode);
    });
}

/// Sample the PBus busy bit exactly once.
pub(crate) fn is_busy<P: Placement>(pbus: &PhyPbus<P>) -> bool {
    pbus.read_status_clock_force().busy()
}

/// Publish one force-test command in one fresh RMW, as ROM composes it.
///
/// SOURCE: ROM_REV0_PHY_PBUS, ROM_REV0_PHY_RX_DCO. ROM composes the command
/// as `selector << 2 | test_value << 6 | path << 15` under the argument mask
/// of bits 16:2 and sets the transaction bit. The test value is not
/// narrowed first, so its bits above the nine-bit field land on the path:
/// RX-DCO passes signed halfword images, whose high bits take that path.
pub(crate) fn publish_command<P: Placement>(pbus: &mut PhyPbus<P>, command: super::ForceTest) {
    use oer_soc_espressif_esp32s31_pac::fe::pbus_command::TEST_VALUE_WIDTH;
    let value = u32::from(command.value);
    pbus.modify_pbus_command(|w| {
        w.set_transaction_start()
            .set_selector(command.point.selector.into())
            .set_test_value_of_command(value)
            .set_path_of_command(
                oer_portable_values_bounded::bits::U32::<2>::from(command.point.path).get()
                    | (value >> TEST_VALUE_WIDTH),
            );
    });
}

/// Clear the force-test transaction bit once the command's wait has ended.
///
/// SOURCE: ROM_REV0_PHY_PBUS.
pub(crate) fn clear_transaction<P: Placement>(pbus: &mut PhyPbus<P>) {
    pbus.modify_pbus_command(|w| {
        w.clear_transaction_start();
    });
}

/// Read the packed nine-bit result of `point`, as the recovered ROM tables
/// place it.
///
/// SOURCE: ROM_REV0_PHY_PBUS: `phy_pbus_rd` and its jump tables at
/// `0x2f84d910` and `0x2f84d924`; the table answers selector 5 from one
/// window whichever its path.
pub(crate) fn read_result<P: Placement>(pbus: &PhyPbus<P>, point: super::PbusPoint) -> u16 {
    use super::{
        PbusPath::{First, Second},
        Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB},
    };
    let bits: oer_portable_values_bounded::bits::U32<9> = match (point.selector, point.path) {
        (Rfrx, First) => pbus.read_read_result_3().bits_18_26_opaque(),
        (Rfrx, Second) => pbus.read_read_result_3().bits_9_17_opaque(),
        (Bb, First) => pbus.read_read_result_0().bits_9_17_opaque(),
        (Bb, Second) => pbus.read_read_result_0().result_window_0_rx_dco(),
        (DcoA, First) => pbus.read_read_result_1().bits_0_8_opaque(),
        (DcoA, Second) => pbus.read_read_result_2().bits_18_26_opaque(),
        (DcoB, First) => pbus.read_read_result_2().bits_9_17_opaque(),
        (DcoB, Second) => pbus.read_read_result_2().bits_0_8_opaque(),
        (RftxA, First) => pbus.read_read_result_3().bits_0_8_opaque(),
        (RftxA, Second) => pbus.read_read_result_4().bits_18_26_opaque(),
        (RftxB, _) => pbus.read_read_result_4().bits_9_17_opaque(),
    };
    bits.to_u16()
}

/// Enable or disable both recovered RX clock bits as one pair.
///
/// SOURCE: ROM_REV0_PHY_CLOCK_FORCE.
pub(crate) fn set_rx_clock_pair<P: Placement>(pbus: &mut PhyPbus<P>, pair: super::PhyClockPair) {
    use status_clock_force::{Bit14Opaque, Bit15Opaque};
    let (first, second) = match pair {
        super::PhyClockPair::Enabled => (Bit14Opaque::Enabled, Bit15Opaque::Enabled),
        super::PhyClockPair::Disabled => (Bit14Opaque::Disabled, Bit15Opaque::Disabled),
    };
    pbus.modify_status_clock_force(|w| {
        w.set_bit_14_opaque(first).set_bit_15_opaque(second);
    });
}

/// Enable or disable both recovered TX clock bits as one pair.
///
/// SOURCE: ROM_REV0_PHY_CLOCK_FORCE.
pub(crate) fn set_tx_clock_pair<P: Placement>(pbus: &mut PhyPbus<P>, pair: super::PhyClockPair) {
    use status_clock_force::TxClockEnablePair as Pair;
    pbus.modify_status_clock_force(|w| {
        w.set_tx_clock_enable_pair(match pair {
            super::PhyClockPair::Enabled => Pair::Enabled,
            super::PhyClockPair::Disabled => Pair::Disabled,
        });
    });
}

/// Publish both RXIQ root status bits through independent fresh RMWs.
pub(crate) fn configure_rxiq_root_status<P: Placement>(pbus: &mut PhyPbus<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    pbus.modify_status_clock_force(|w| {
        w.set_bit_14_opaque(
            oer_soc_espressif_esp32s31_pac::fe::status_clock_force::Bit14Opaque::Enabled,
        );
    });
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    pbus.modify_status_clock_force(|w| {
        w.set_bit_15_opaque(
            oer_soc_espressif_esp32s31_pac::fe::status_clock_force::Bit15Opaque::Enabled,
        );
    });
}

/// Clear the second RXIQ root status bit, the suffix's last edge.
pub(crate) fn clear_rxiq_root_status_second<P: Placement>(pbus: &mut PhyPbus<P>) {
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
    pbus.modify_status_clock_force(|w| {
        w.set_bit_15_opaque(
            oer_soc_espressif_esp32s31_pac::fe::status_clock_force::Bit15Opaque::Disabled,
        );
    });
}

/// The PBus edge that opens complete rev0 ROM `phy_fe_reg_init`.
pub(crate) fn initialize_front_end<P: Placement>(pbus: &mut PhyPbus<P>) {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
    pbus.modify_read_result_0(|w| {
        w.set_bit_20_opaque();
    });
}
