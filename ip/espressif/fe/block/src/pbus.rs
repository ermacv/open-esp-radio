//! The parallel bus to the RF circuits (PBUS): a force test's command, the bus's modes, the forced
//! phases of transmission and reception, the converters' clocks and the results it reads back.
//!
//! A wait between a command and its end is the caller's.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::{U8, U16, U32};

use crate::registers::{
    Pbus,
    dictionaries::SideForce,
    pbus_command::{Path as PbusPath, Selector},
    status_clock_force,
};

/// A point of the PBUS debug bus: a group's selector and a path.
///
/// The path's names are the two that the vendor's debug printer exercises. Their meaning is not
/// established; the values are cited configuration.
///
/// SOURCE(esp32s31): VENDOR_PHY_PBUS_GROUPS (libphy `phy_pbus_print`: paths 1 and 2
/// for RFRX, BB, DCO and selector-4 RFTX, path 1 for selector-5 RFTX);
/// ROM_REV0_PHY_PBUS (`phy_pbus_clear_reg` at 0x2f824572 also forces
/// selector 5 on path 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusPoint {
    pub selector: Selector,
    pub path: PbusPath,
}

impl PbusPoint {
    /// The point of `selector` on `path`.
    pub const fn new(selector: Selector, path: PbusPath) -> Self {
        Self { selector, path }
    }
}

/// One force-test command: the point and the value forced on it.
///
/// The value keeps the vendor's width: ROM accepts signed RX-DCO halfword
/// images and lays the bits above the nine-bit value field on the path
/// ([`Pbus::publish_command`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForceTest {
    pub point: PbusPoint,
    pub value: u16,
}

impl ForceTest {
    /// Force `value` on `point`.
    pub const fn new(point: PbusPoint, value: u16) -> Self {
        Self { point, value }
    }
}

/// What a point of PBUS answers: nine bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusResult(U16<9>);

impl PbusResult {
    /// The nine bits.
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The value that the vendor forces back on the point it read: bit 1 set, the rest as read.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS.
    pub const fn with_bit_1(self) -> u16 {
        self.0.get() | 2
    }
}

/// The setting of a transmit path, six bits of a byte of the vendor's settings.
pub type TransmitPathSetting = U8<6>;

/// What selector 5 is forced to on its first path while the transmit path of `setting` is on: three
/// bits of ones over the setting, of a meaning that is not established.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS_PATHS_20261229.
pub const fn transmit_power_value(setting: TransmitPathSetting) -> U16<9> {
    U16::field::<0>(U16::<3>::constant::<7>().place::<6>(setting.get() as u16))
}

/// What selector 4 is forced to on its second path for the Bluetooth transmit path of `setting`: the
/// setting, over three bits that are zero.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS_PATHS_20261229.
pub const fn transmit_path_value(setting: TransmitPathSetting) -> U16<9> {
    U16::field::<0>(U16::<6>::field::<0>(setting.get() as u16).place::<3>(0))
}

/// The value of a path of PBUS, a byte of the vendor's settings that its tables and its force tests
/// take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathValue(u8);

impl PathValue {
    /// The setting `value`.
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// The setting.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The value of a force test that takes the setting as it is.
    pub const fn forced(self) -> u16 {
        self.0 as u16
    }
}

/// Both clocks of one recovered pair: the ROM leaves never set them apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyClockPair {
    Enabled,
    Disabled,
}

/// What holds each side of the front end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SidesForce {
    pub transmit: SideForce,
    pub receive: SideForce,
}

impl<P: Placement> Pbus<P> {
    /// Force the front end's two sides by one replacement of both fields.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE, BLOB_S31_TXRX_FORCE_20261227.
    pub fn force_sides(&mut self, SidesForce { transmit, receive }: SidesForce) {
        self.modify_status_clock_force(|w| {
            w.set_tx_force(transmit).set_rx_force(receive);
        });
    }

    /// Enable or disable the PBus work-mode selector.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS.
    pub fn set_work_mode(&mut self, mode: crate::registers::mode::WorkModeEnable) {
        self.modify_mode(|w| {
            w.set_work_mode_enable(mode);
        });
    }

    /// Enable or disable the PBus debug-mode selector.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS.
    pub fn set_debug_mode(&mut self, mode: crate::registers::pbus_command::DebugModeEnable) {
        self.modify_pbus_command(|w| {
            w.set_debug_mode_enable(mode);
        });
    }

    /// Sample the PBus busy bit exactly once.
    pub fn is_busy(&self) -> bool {
        self.read_status_clock_force().busy()
    }

    /// Publish one force-test command in one fresh RMW, as ROM composes it.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS, ROM_REV0_PHY_RX_DCO. ROM composes the command
    /// as `selector << 2 | test_value << 6 | path << 15` under the argument mask
    /// of bits 16:2 and sets the transaction bit. The test value is not
    /// narrowed first, so its bits above the nine-bit field land on the path:
    /// RX-DCO passes signed halfword images, whose high bits take that path.
    pub fn publish_command(&mut self, command: ForceTest) {
        use crate::registers::pbus_command::TEST_VALUE_WIDTH;
        let value = u32::from(command.value);
        self.modify_pbus_command(|w| {
            w.set_transaction_start()
                .set_selector(command.point.selector.into())
                .set_test_value_of_command(value)
                .set_path_of_command(
                    U32::<2>::from(command.point.path).get() | (value >> TEST_VALUE_WIDTH),
                );
        });
    }

    /// Clear the force-test transaction bit once the command's wait has ended.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS.
    pub fn clear_transaction(&mut self) {
        self.modify_pbus_command(|w| {
            w.clear_transaction_start();
        });
    }

    /// Read the packed nine-bit result of `point`, as the recovered ROM tables
    /// place it.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS: `phy_pbus_rd` and its jump tables at
    /// `0x2f84d910` and `0x2f84d924`; the table answers selector 5 from one
    /// window whichever its path.
    pub fn read_result(&self, point: PbusPoint) -> PbusResult {
        use PbusPath::{First, Second};
        use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
        let bits: U32<9> = match (point.selector, point.path) {
            (Rfrx, First) => self.read_read_result_3().bits_18_26_opaque(),
            (Rfrx, Second) => self.read_read_result_3().bits_9_17_opaque(),
            (Bb, First) => self.read_read_result_0().bits_9_17_opaque(),
            (Bb, Second) => self.read_read_result_0().result_window_0_rx_dco(),
            (DcoA, First) => self.read_read_result_1().bits_0_8_opaque(),
            (DcoA, Second) => self.read_read_result_2().bits_18_26_opaque(),
            (DcoB, First) => self.read_read_result_2().bits_9_17_opaque(),
            (DcoB, Second) => self.read_read_result_2().bits_0_8_opaque(),
            (RftxA, First) => self.read_read_result_3().bits_0_8_opaque(),
            (RftxA, Second) => self.read_read_result_4().bits_18_26_opaque(),
            (RftxB, _) => self.read_read_result_4().bits_9_17_opaque(),
        };
        PbusResult(U16::field_u32::<0>(bits.get()))
    }

    /// Enable or disable both recovered RX clock bits as one pair.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE.
    pub fn set_rx_clock_pair(&mut self, pair: PhyClockPair) {
        use status_clock_force::{Bit14Opaque, Bit15Opaque};
        let (first, second) = match pair {
            PhyClockPair::Enabled => (Bit14Opaque::Enabled, Bit15Opaque::Enabled),
            PhyClockPair::Disabled => (Bit14Opaque::Disabled, Bit15Opaque::Disabled),
        };
        self.modify_status_clock_force(|w| {
            w.set_bit_14_opaque(first).set_bit_15_opaque(second);
        });
    }

    /// Enable or disable both recovered TX clock bits as one pair.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_CLOCK_FORCE.
    pub fn set_tx_clock_pair(&mut self, pair: PhyClockPair) {
        use status_clock_force::TxClockEnablePair as Pair;
        self.modify_status_clock_force(|w| {
            w.set_tx_clock_enable_pair(match pair {
                PhyClockPair::Enabled => Pair::Enabled,
                PhyClockPair::Disabled => Pair::Disabled,
            });
        });
    }

    /// Publish both RXIQ root status bits through independent fresh RMWs.
    pub fn configure_rxiq_root_status(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_status_clock_force(|w| {
            w.set_bit_14_opaque(crate::registers::status_clock_force::Bit14Opaque::Enabled);
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_status_clock_force(|w| {
            w.set_bit_15_opaque(crate::registers::status_clock_force::Bit15Opaque::Enabled);
        });
    }

    /// Clear the second RXIQ root status bit, the suffix's last edge.
    pub fn clear_rxiq_root_status_second(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_RXIQ_CAL_INIT, S31_ESP_PACS_SVD.
        self.modify_status_clock_force(|w| {
            w.set_bit_15_opaque(crate::registers::status_clock_force::Bit15Opaque::Disabled);
        });
    }

    /// The PBus edge that opens complete rev0 ROM `phy_fe_reg_init`.
    pub fn initialize_front_end(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT, S31_ESP_PACS_SVD.
        self.modify_read_result_0(|w| {
            w.set_bit_20_opaque();
        });
    }
}
