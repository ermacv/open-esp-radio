//! Owned access to the recovered ESP32-S31 PHY PBus registers.

use crate::{
    phy_blocks, phy_blocks_mut,
    system::owner::{SharedPhyAccess, SharedPhyContext},
    wait::{Wait, Window},
};

/// The debug group a command selects: the register model's names.
pub use oer_chips_esp32s31_pac::fe::pbus_command::Selector;

pub mod ops;

/// The path a command takes in its group: the two the vendor's debug
/// printer exercises. Their meaning is not established; the values are
/// cited configuration.
///
/// SOURCE: VENDOR_PHY_PBUS_GROUPS (libphy `phy_pbus_print`: paths 1 and 2
/// for RFRX, BB, DCO and selector-4 RFTX, path 1 for selector-5 RFTX);
/// ROM_REV0_PHY_PBUS (`phy_pbus_clear_reg` at 0x2f824572 also forces
/// selector 5 on path 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PbusPath {
    /// Path 1.
    First,
    /// Path 2.
    Second,
}

impl PbusPath {
    /// The path's field value.
    pub(crate) const fn bits(self) -> u32 {
        match self {
            Self::First => 1,
            Self::Second => 2,
        }
    }
}

/// A point of the PBUS debug bus: a group's selector and a path.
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
/// (`ops::publish_command`).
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

/// A force test that did not end: its command and its wait's exhaustion.
/// The command was published and may still run; its transaction bit stays
/// set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault<E> {
    pub command: ForceTest,
    pub exhausted: E,
}

/// `phy_pbus_force_test`: one command, a whole transaction in one window of
/// `wait`. The command is published without a busy sample before it, as
/// ROM publishes it, so the start has no attempt of its own: the command's
/// first observation is the window's first attempt, as in the PHY's direct
/// form (`force_pbus_direct`, a settle begun after the publication), and
/// the transaction bit is cleared after the idle sample.
///
/// SOURCE: complete rev0 ROM `phy_pbus_force_test` at `0x2f824228`, size
/// `0x42`: publication, the busy poll on `STATUS_CLOCK_FORCE.BUSY`, the
/// clear of the transaction bit.
///
/// # Errors
///
/// The window ran out before an idle sample.
pub fn force_test<W: Wait>(
    registers: &mut impl SharedPhyAccess,
    command: ForceTest,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    wait.open(|window| {
        ops::publish_command(&mut phy_blocks_mut(registers).phy_pbus, command);
        window
            .until_idle(|| !ops::is_busy(&phy_blocks(registers).phy_pbus))
            .map_err(|exhausted| Fault { command, exhausted })?;
        ops::clear_transaction(&mut phy_blocks_mut(registers).phy_pbus);
        Ok(())
    })
}

/// Both clocks of one recovered pair: the ROM leaves never set them apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyClockPair {
    Enabled,
    Disabled,
}

/// Apply one finite force-TX/RX phase around its caller-owned delay edge.
///
/// Basis: complete rev0 ROM `phy_force_txrx_off` at `0x2f827bb0`, size
/// `0x66`. The parent performs two fresh-read replacements of bits 11:8 with
/// a one-microsecond delay after each. This method owns exactly one
/// replacement; the Rust transition owns phase order and both timers.
pub fn configure_force_txrx(
    registers: &mut impl SharedPhyAccess,
    phase: crate::types::PhyForceTxRxPhase,
) {
    ops::set_force_txrx_mode(&mut phy_blocks_mut(registers).phy_pbus, phase);
}

/// Publish one PBus force-test command before the first busy sample.
///
/// Basis: complete rev0 ROM `phy_pbus_force_test` at `0x2f824228`, size
/// `0x42`. The combined argument mask and final transaction bit are exact.
/// In particular, ROM accepts signed RX-DCO halfword images and retains their
/// low eleven bits while composing the command; it does not reject values
/// above the separately visible nine-bit PBus result window. Like ROM, this
/// edge publishes first; completion sampling and its finite Rust deadline are
/// owned by the family PHY completion driver.
pub fn start_force_test(
    registers: &mut impl SharedPhyAccess,
    selector: u8,
    path: u8,
    test_value: u16,
) {
    ops::publish_force_test(
        &mut phy_blocks_mut(registers).phy_pbus,
        selector,
        path,
        test_value,
    );
}

/// Read the nine-bit packed result selected by the ROM address/shift tables.
///
/// Basis: complete rev0 ROM `phy_pbus_rd` plus its jump tables at
/// `0x2f84d910` and `0x2f84d924`. Result-window locations are exact; except
/// for selector 1's low RX-DCO consumer, their analog meanings remain
/// intentionally unknown.
pub fn read_result(registers: &mut impl SharedPhyAccess, selector: u8, path: u8) -> Option<u16> {
    Some(ops::read_result(
        &phy_blocks_mut(registers).phy_pbus,
        selector,
        path,
    ))
}

/// Enable or disable both recovered RX clock bits as one indivisible pair.
///
/// Basis: complete rev0 ROM `phy_set_rxclk_en` at `0x2f827cf6`, size
/// `0x20`. The body never distinguishes the two constituent clocks, so the
/// PAC and HAL retain pair-level semantics.
pub fn configure_rx_clock(registers: &mut impl SharedPhyAccess, pair: PhyClockPair) {
    ops::set_rx_clock_pair(&mut phy_blocks_mut(registers).phy_pbus, pair);
}

/// Enable or disable both recovered TX clock bits as one indivisible pair.
///
/// Basis: complete rev0 ROM `phy_set_txclk_en` at `0x2f827cd2`, size
/// `0x24`. The body never distinguishes the two constituent clocks, so the
/// PAC and HAL retain pair-level semantics.
pub fn configure_tx_clock(registers: &mut impl SharedPhyAccess, pair: PhyClockPair) {
    ops::set_tx_clock_pair(&mut phy_blocks_mut(registers).phy_pbus, pair);
}

/// Exclusive borrowed PBus atoms from the current affine PHY owner.
pub struct Port<'a, T: ?Sized>(&'a mut T);

pub fn port<T: SharedPhyAccess + ?Sized>(owner: &mut T) -> Port<'_, T> {
    Port(owner)
}

impl<T: SharedPhyAccess + ?Sized> oer_chips_family_radio_phy::pbus::PbusAccess for Port<'_, T> {
    // The family bus trait's one translation into the bits' names.
    fn set_work_mode(&mut self, enabled: bool) {
        use oer_chips_esp32s31_pac::fe::mode::WorkModeEnable;
        ops::set_work_mode(
            &mut phy_blocks_mut(self.0).phy_pbus,
            if enabled {
                WorkModeEnable::Enabled
            } else {
                WorkModeEnable::Disabled
            },
        );
    }
    fn set_debug_mode(&mut self, enabled: bool) {
        use oer_chips_esp32s31_pac::fe::pbus_command::DebugModeEnable;
        ops::set_debug_mode(
            &mut phy_blocks_mut(self.0).phy_pbus,
            if enabled {
                DebugModeEnable::Enabled
            } else {
                DebugModeEnable::Disabled
            },
        );
    }
    fn is_busy(&self) -> bool {
        ops::is_busy(&crate::phy_blocks(self.0).phy_pbus)
    }
    fn clear_transaction(&mut self) {
        ops::clear_transaction(&mut phy_blocks_mut(self.0).phy_pbus);
    }
}
impl<T: SharedPhyContext + ?Sized> oer_chips_family_radio_phy::pbus::PbusContext for Port<'_, T> {
    /// SOURCE: ROM_REV0_PHY_PBUS: complete `phy_pbus_force_mode` loads
    /// `MODEM_SYSCON.WIFI_BB_CFG` and branches on `WIFI_ENABLE` (bit 1):
    /// the vendor's own read of the bit (Blobray `register-accesses`, the
    /// rev0 ROM).
    fn wifi_baseband_enabled(&self) -> bool {
        matches!(
            crate::phy_blocks(self.0)
                .modem_syscon_radio
                .read_wifi_bb_cfg()
                .wifi_enable(),
            oer_chips_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Enabled
        )
    }
}

#[cfg(test)]
mod tests;
