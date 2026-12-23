//! Owned access to the recovered ESP32-S31 PHY PBus registers.

use crate::{
    phy_blocks, phy_blocks_mut,
    system::owner::{SharedPhyAccess, SharedPhyContext},
};
use oer_portable_time_contracts_settle::Wait;

/// The debug group a command selects: the register model's names.
pub use oer_soc_espressif_esp32s31_pac::fe::pbus_command::Selector;

pub mod ops;

/// The path a command takes in its group: the register model's names, the
/// two the vendor's debug printer exercises. Their meaning is not
/// established; the values are cited configuration.
///
/// SOURCE: VENDOR_PHY_PBUS_GROUPS (libphy `phy_pbus_print`: paths 1 and 2
/// for RFRX, BB, DCO and selector-4 RFTX, path 1 for selector-5 RFTX);
/// ROM_REV0_PHY_PBUS (`phy_pbus_clear_reg` at 0x2f824572 also forces
/// selector 5 on path 2).
pub use oer_soc_espressif_esp32s31_pac::fe::pbus_command::Path as PbusPath;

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
/// The command is withdrawn: its transaction bit is clear. Whether its point
/// took the value is not known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault<E> {
    pub command: ForceTest,
    pub exhausted: E,
}

/// `phy_pbus_force_test`: one command and one wait, `wait`, begun after the
/// publication. The command is published without a busy sample before it,
/// as ROM publishes it, so the start has no wait of its own: the command's
/// first observation is the wait's first attempt. The transaction bit is
/// cleared whichever way the wait ended, so the next command is published by
/// the bit's rise.
///
/// SOURCE: complete rev0 ROM `phy_pbus_force_test` at `0x2f824228`, size
/// `0x42`: publication, the busy poll on `STATUS_CLOCK_FORCE.BUSY`, the
/// clear of the transaction bit. ROM polls without a bound, so it has no
/// clear after a wait that ran out: that one is ours.
///
/// # Errors
///
/// The wait ran out: a sample taken its limit after its start found the
/// command busy.
pub fn force_test<W: Wait>(
    registers: &mut impl SharedPhyAccess,
    command: ForceTest,
    wait: W,
) -> Result<(), Fault<W::Exhausted>> {
    ops::publish_command(&mut phy_blocks_mut(registers).phy_pbus, command);
    let ended = wait.until_idle(|| !ops::is_busy(&phy_blocks(registers).phy_pbus));
    ops::clear_transaction(&mut phy_blocks_mut(registers).phy_pbus);
    ended.map_err(|exhausted| Fault { command, exhausted })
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

/// The nine-bit result of `point`: one MMIO read.
///
/// Basis: complete rev0 ROM `phy_pbus_rd` plus its jump tables at
/// `0x2f84d910` and `0x2f84d924`. Result-window locations are exact; except
/// for the BB group's second path, the low RX-DCO consumer, their analog
/// meanings remain intentionally unknown.
pub fn read_result(registers: &impl SharedPhyAccess, point: PbusPoint) -> u16 {
    ops::read_result(&phy_blocks(registers).phy_pbus, point)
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

impl<T: SharedPhyAccess + ?Sized> oer_soc_espressif_family_radio_phy::pbus::PbusAccess
    for Port<'_, T>
{
    // The family bus trait's one translation into the bits' names.
    fn set_work_mode(&mut self, enabled: bool) {
        use oer_soc_espressif_esp32s31_pac::fe::mode::WorkModeEnable;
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
        use oer_soc_espressif_esp32s31_pac::fe::pbus_command::DebugModeEnable;
        ops::set_debug_mode(
            &mut phy_blocks_mut(self.0).phy_pbus,
            if enabled {
                DebugModeEnable::Enabled
            } else {
                DebugModeEnable::Disabled
            },
        );
    }
}
impl<T: SharedPhyContext + ?Sized> oer_soc_espressif_family_radio_phy::pbus::PbusContext
    for Port<'_, T>
{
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
            oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Enabled
        )
    }
}

/// MEASURE: the two questions of tasks/743's session.
pub mod measure {
    use super::{ForceTest, SharedPhyAccess, ops, phy_blocks, phy_blocks_mut};
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// Word 0: the front end's updates so far; then before, after of each.
    pub static DAC: [AtomicU32; 17] = [const { AtomicU32::new(0) }; 17];
    /// The start's words.
    pub static START: [AtomicU32; 40] = [const { AtomicU32::new(0) }; 40];

    pub fn dac() -> u32 {
        #[cfg(target_arch = "riscv32")]
        #[expect(unsafe_code, reason = "measure")]
        // SAFETY: measure: a word of the clocked front end.
        unsafe {
            (0x2010_0c04 as *const u32).read_volatile()
        }
        #[cfg(not(target_arch = "riscv32"))]
        0
    }

    /// The word before (`0`) and after (`1`) the update that runs.
    pub fn told(after: usize) {
        let update = DAC[0].load(Relaxed) as usize;
        if let Some(cell) = DAC.get(1 + update * 2 + after) {
            cell.store(dac(), Relaxed);
        }
        if after == 1 {
            DAC[0].store(update as u32 + 1, Relaxed);
        }
    }

    pub fn publish(registers: &mut impl SharedPhyAccess, command: ForceTest) {
        ops::publish_command(&mut phy_blocks_mut(registers).phy_pbus, command);
    }
    pub fn clear(registers: &mut impl SharedPhyAccess) {
        ops::clear_transaction(&mut phy_blocks_mut(registers).phy_pbus);
    }
    /// The first 32 samples of the busy bit, the first the highest.
    pub fn busy(registers: &impl SharedPhyAccess) -> u32 {
        (0..32).fold(0, |bits, _| {
            bits << 1 | u32::from(ops::is_busy(&phy_blocks(registers).phy_pbus))
        })
    }
}

#[cfg(test)]
mod tests;
