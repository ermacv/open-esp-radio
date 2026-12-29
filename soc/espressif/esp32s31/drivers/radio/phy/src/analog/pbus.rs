//! The PHY's PBUS procedures: a force test, the PBUS clear, the force and
//! release of TX/RX, and the PBUS memory table. Each is a plain function
//! lent the registers and the settle counter, whole from its first write
//! to its last; one that waits for its hardware is lent the PHY's record
//! too and writes there the wait that ran out.

use oer_ip_espressif_fe_block::pbus::{PathValue, TransmitPathSetting, transmit_power_value};
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint, SidesForce},
    registers::{
        dictionaries::SideForce,
        mode::WorkModeEnable,
        pbus_command::{DebugModeEnable, Path as PbusPath, Selector},
    },
};
use oer_portable_time_contracts_settle::{SettleCounter, Wait};
use oer_soc_espressif_esp32s31_hal::{
    radio::owner::{SharedPhyAccess, SharedPhyContext},
    types::PhyWifiEnable,
};

use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{Polled, SETTLE_ONE_MICRO, SETTLE_TWO_MICROS, WaitTally, poll::observed},
};

/// The baseband group's first path, which the Bluetooth parents read and
/// restore.
pub(crate) const BB_FIRST: PbusPoint = PbusPoint::new(Selector::Bb, PbusPath::First);
/// The baseband group's second path, whose result window is the RX DCO's.
pub(crate) const BB_SECOND: PbusPoint = PbusPoint::new(Selector::Bb, PbusPath::Second);

// The PHY's PBUS path values: each is a byte of the vendor's `phy_param`,
// initial and never stored over.
//
// SOURCE: BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223, at the offset each line
// names.

/// The receive path's value. SOURCE: `phy_param[2]`, read by
/// `phy_rx_table_init` and `phy_wr_rx_gain_mem_new`.
pub(crate) const RX_PATH: PathValue = PathValue::new(0xbf);
/// The Wi-Fi transmit path's value. SOURCE: `phy_param[18]`, by its position
/// among the TX paths (a pointer argument, no direct load).
pub(crate) const TX_PATH: TransmitPathSetting = TransmitPathSetting::constant::<0x1f>();
/// The Bluetooth power path's value. SOURCE: `phy_param[19]`, read by
/// `phy_bt_tx_pwctrl_init`.
pub(crate) const BLUETOOTH_POWER_PATH: TransmitPathSetting =
    TransmitPathSetting::constant::<0x16>();
/// The Bluetooth transmit path's value. SOURCE: `phy_param[20]`, read by
/// `phy_bt_tx_pwctrl_init`, `phy_bt_txdc_cal_new` and
/// `phy_txdc_cal_pwdet_init`.
pub(crate) const BLUETOOTH_TX_PATH: TransmitPathSetting = TransmitPathSetting::constant::<1>();
/// The twelve force tests of `phy_pbus_clear_reg`, in its order: every
/// point the debug printer names, and selector 5 on path 2.
///
/// SOURCE: complete rev0 ROM `phy_pbus_clear_reg` at `0x2f82_4572`, size
/// `0x90`.
const CLEAR: [ForceTest; 12] = {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    [
        at(RftxA, First, 0),
        at(RftxA, Second, 0),
        at(RftxB, First, 0),
        at(RftxB, Second, 0),
        at(Rfrx, First, 0),
        at(Rfrx, Second, 0),
        at(Bb, First, 0),
        at(Bb, Second, 0),
        at(DcoA, First, 0x100),
        at(DcoB, First, 0x100),
        at(DcoA, Second, 0x100),
        at(DcoB, Second, 0x100),
    ]
};

/// The force test of `value` at `selector` on `path`.
const fn at(selector: Selector, path: PbusPath, value: u16) -> ForceTest {
    ForceTest::new(PbusPoint::new(selector, path), value)
}

/// The receive path on, in the vendor's order.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_xpd_rx_on`; `phy_rx_gain_dc_init`, `phy_rxiq_cal_init`,
/// `phy_check_rx_sat` and the end of each transmit calibration make its seven.
pub(crate) const RX_ON: [ForceTest; 7] = [
    at(Selector::RftxA, PbusPath::First, 0),
    at(Selector::RftxA, PbusPath::Second, 1),
    at(Selector::RftxB, PbusPath::First, 0),
    at(Selector::Rfrx, PbusPath::First, 0x40),
    at(Selector::Rfrx, PbusPath::Second, RX_PATH.forced()),
    at(Selector::Bb, PbusPath::First, 0x189),
    at(Selector::Bb, PbusPath::Second, 0),
];

/// The receive path off.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_xpd_rx_off`.
pub(crate) const RX_OFF: [ForceTest; 3] = [
    at(Selector::Rfrx, PbusPath::First, 0),
    at(Selector::Bb, PbusPath::First, 0),
    at(Selector::Bb, PbusPath::Second, 0),
];

/// Which transmit path a transmit calibration turns on: the first argument of the ROM's
/// `phy_pbus_xpd_tx_on`, which its last force test carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TransmitPath {
    /// [`TX_PATH`]: the calibrations by the tone's converter.
    Wifi,
    /// 15: the two TX DC calibrations.
    DcCalibration,
}

/// The transmit path on, its DC points in the middle.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_xpd_tx_on`.
pub(crate) const fn tx_on(path: TransmitPath) -> [ForceTest; 11] {
    let [a_first, b_first, a_second, b_second] =
        crate::tx::dc_offset::TransmitDcPoints::MIDDLE.forces();
    let path = match path {
        TransmitPath::Wifi => TX_PATH,
        TransmitPath::DcCalibration => TransmitPathSetting::constant::<15>(),
    };
    [
        at(Selector::Rfrx, PbusPath::First, 0x80),
        at(Selector::Rfrx, PbusPath::Second, 0),
        at(Selector::RftxA, PbusPath::Second, 0),
        at(Selector::Bb, PbusPath::First, 0x7c),
        a_first,
        b_first,
        a_second,
        b_second,
        at(Selector::Bb, PbusPath::Second, 0),
        at(Selector::RftxA, PbusPath::First, 0x0b),
        at(
            Selector::RftxB,
            PbusPath::First,
            transmit_power_value(path).get(),
        ),
    ]
}

/// The transmit path off.
///
/// SOURCE(esp32s31): rev0 ROM `phy_pbus_xpd_tx_off`.
pub(crate) const TX_OFF: [ForceTest; 5] = [
    at(Selector::RftxA, PbusPath::First, 0),
    at(Selector::RftxB, PbusPath::First, 0),
    at(Selector::Bb, PbusPath::First, 0),
    at(Selector::Bb, PbusPath::Second, 0),
    at(Selector::Rfrx, PbusPath::First, 0),
];

/// `phy_pbus_force_test`: one command and one wait, `wait`, begun after the
/// publication. The command is published without a busy sample before it,
/// as ROM publishes it, so the start has no wait of its own: the command's
/// first observation is the wait's first attempt. The transaction bit is
/// cleared whichever way the wait ended: PBUS takes a command on the bit's
/// rise, and one written over a set bit is lost.
///
/// SOURCE(esp32s31): complete rev0 ROM `phy_pbus_force_test` at `0x2f824228`, size
/// `0x42`: publication, the busy poll on `STATUS_CLOCK_FORCE.BUSY`, the
/// clear of the transaction bit. ROM polls without a bound, so it has no
/// clear after a wait that ran out: that one is ours.
/// HW_S31_PBUS_STARTS_ON_THE_RISE_20261223.
///
/// # Errors
///
/// The wait ran out: a sample taken its limit after its start found the
/// command busy. The command is withdrawn, its transaction bit clear; whether
/// its point took the value is not known.
pub(crate) fn force_test<W: Wait>(
    registers: &mut impl SharedPhyAccess,
    command: ForceTest,
    wait: W,
) -> Result<(), W::Exhausted> {
    let mut pbus = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers);
    pbus.publish_command(command);
    let ended = wait.until_idle(|| !pbus.is_busy());
    pbus.clear_transaction();
    ended
}

/// PBUS in its debug mode, in which it takes force tests: the work mode left,
/// then the debug mode entered.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_force_mode`).
pub(crate) fn debug_mode(registers: &mut impl SharedPhyAccess) {
    let mut pbus = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers);
    pbus.set_work_mode(WorkModeEnable::Disabled);
    pbus.set_debug_mode(DebugModeEnable::Enabled);
}

/// PBUS back out of its debug mode: both modes written, then the Wi-Fi
/// baseband's enable read, by which the work mode's pulse follows or not.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_force_mode`).
pub(crate) fn leave_debug_mode(registers: &mut impl SharedPhyContext) -> PhyWifiEnable {
    let mut pbus = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers);
    pbus.set_debug_mode(DebugModeEnable::Disabled);
    pbus.set_work_mode(WorkModeEnable::Enabled);
    oer_soc_espressif_esp32s31_hal::radio::phy::wifi_baseband(registers)
}

/// `phy_pbus_force_test`, whole, in one observation settle on `counter`:
/// one poll, so its longest stretch is 20 µs of polls and its accesses; a
/// wait that runs out is written to `record` at `site`.
///
/// # Errors
///
/// [`PhyFault`]: the force test stayed busy past its wait.
pub(crate) fn force<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    command: ForceTest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    force_test(registers, command, observed(counter, Polled::PbusForceTest)).map_err(|_| {
        record.exhausted(site, Transaction::Pbus(command));
        PhyFault
    })
}

/// `phy_pbus_clear_reg`, whole: debug mode, the twelve force tests, work
/// mode, and when the Wi-Fi baseband is enabled the work mode's pulse
/// between its one- and two-microsecond settles. The first force test that
/// runs out ends it, written to `record` at `site`.
///
/// # Errors
///
/// [`PhyFault`]: a force test stayed busy past its wait.
pub fn pbus_clear<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    debug_mode(registers);
    for command in CLEAR {
        force(counter, registers, command, record, site)?;
    }
    work_mode::<K>(counter, registers);
    Ok(())
}

/// PBUS back in its work mode, and when the Wi-Fi baseband is enabled the
/// work mode's pulse between its one- and two-microsecond settles: the
/// tail of rev0 ROM `phy_pbus_clear_reg` and of libphy
/// `phy_xtal_duty_cal`'s pass.
pub(crate) fn work_mode<K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
) {
    if leave_debug_mode(registers) == PhyWifiEnable::Enabled {
        crate::wait::short_settle(counter, SETTLE_ONE_MICRO);
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
            .configure_pbus_work_mode_pulse();
        crate::wait::short_settle(counter, SETTLE_TWO_MICROS);
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(registers)
            .clear_pbus_work_mode_pulse();
    }
}

/// Which sequence of `phy_force_txrx_off` a call runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForceTxRx {
    /// The force: the transmit side held off, then both.
    Hold,
    /// The release: the transmit side released, then both.
    Release,
}

/// `phy_force_txrx_off`, whole: the sequence's two force-mode writes, each
/// followed by its one-microsecond settle.
///
/// SOURCE: complete rev0 ROM `phy_force_txrx_off` at `0x2f82_7bb0`, size
/// `0x66`: two fresh-read replacements of bits 11:8, a one-microsecond
/// delay after each.
pub(crate) fn force_txrx<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    force: ForceTxRx,
) {
    let states = match force {
        ForceTxRx::Hold => [
            SidesForce {
                transmit: SideForce::Off,
                receive: SideForce::Released,
            },
            SidesForce {
                transmit: SideForce::Off,
                receive: SideForce::Off,
            },
        ],
        ForceTxRx::Release => [
            SidesForce {
                transmit: SideForce::Released,
                receive: SideForce::Off,
            },
            SidesForce {
                transmit: SideForce::Released,
                receive: SideForce::Released,
            },
        ],
    };
    for state in states {
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers).force_sides(state);
        crate::wait::short_settle(counter, SETTLE_ONE_MICRO);
    }
}

/// The depth of a pair of archive `phy_force_txrx_off_new` calls among the
/// pairs that hold it.
///
/// The vendor keeps a count in `phy_param`. Each call changes it by one; a
/// call leaving it at one runs the force sequence, a call leaving it at
/// zero the release sequence. A pair entered at the outermost depth forces
/// and releases, a pair nested once releases by forcing again, and deeper
/// pairs touch no hardware. The radio's owner is one, so every pair's depth
/// is known from its caller instead of a counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForceTxRxDepth {
    /// No caller holds a force level.
    Outermost,
    /// Inside one outermost pair.
    Nested,
    /// Inside two pairs or more.
    Deeper,
}

impl ForceTxRxDepth {
    /// The depth of a pair nested inside a pair at `self`.
    pub const fn nested(self) -> Self {
        match self {
            Self::Outermost => Self::Nested,
            Self::Nested | Self::Deeper => Self::Deeper,
        }
    }
}

/// One pair of `phy_force_txrx_off_new` at its depth, a level run by
/// [`crate::scope::within`]: its first call the set-up, its second the
/// take-down.
pub(crate) struct ForceTxRxPair<'k, 'r, K: ?Sized, R> {
    pub(crate) counter: &'k K,
    pub(crate) registers: &'r mut R,
    pub(crate) depth: ForceTxRxDepth,
}

impl<K, R> crate::scope::Level for ForceTxRxPair<'_, '_, K, R>
where
    K: SettleCounter + WaitTally + ?Sized,
    R: SharedPhyAccess,
{
    type SetUpFault = core::convert::Infallible;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        match self.depth {
            ForceTxRxDepth::Outermost => force_txrx(self.counter, self.registers, ForceTxRx::Hold),
            ForceTxRxDepth::Nested | ForceTxRxDepth::Deeper => {}
        }
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        match self.depth {
            ForceTxRxDepth::Outermost => {
                force_txrx(self.counter, self.registers, ForceTxRx::Release);
            }
            // REDUNDANT: the force sequence again, inside the outermost pair
            // that holds it. The vendor's `phy_force_txrx_off_new` keeps a
            // count in `phy_param` and runs the force sequence whenever a
            // call leaves the count at one, so the nested pair's second call
            // writes the force mode the outer pair's first call already
            // wrote, and nothing between them writes it (both are the
            // same function's two fresh-read replacements of bits 11:8).
            // Not known: whether the hardware's force mode, written again,
            // restarts what the force holds; so it stays.
            ForceTxRxDepth::Nested => {
                force_txrx(self.counter, self.registers, ForceTxRx::Hold);
            }
            ForceTxRxDepth::Deeper => {}
        }
        Ok(())
    }
}

pub mod memory;

#[cfg(test)]
mod force_tests;
#[cfg(test)]
mod journal_tests;
