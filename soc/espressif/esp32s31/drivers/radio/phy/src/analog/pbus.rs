//! The PHY's PBUS procedures: a force test, the PBUS clear, the force and
//! release of TX/RX, and the PBUS memory table. Each is a plain function
//! lent the registers and the settle counter, whole from its first write
//! to its last; one that waits for its hardware is lent the PHY's record
//! too and writes there the wait that ran out.

pub(crate) use oer_soc_espressif_esp32s31_hal::radio::phy::pbus::{
    ForceTest, PbusPath, PbusPoint, Selector,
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
pub(crate) const RX_PATH: u8 = 0xbf;
/// The Wi-Fi transmit path's value. SOURCE: `phy_param[18]`, by its position
/// among the TX paths (a pointer argument, no direct load).
pub(crate) const TX_PATH: u8 = 0x1f;
/// The Bluetooth power path's value. SOURCE: `phy_param[19]`, read by
/// `phy_bt_tx_pwctrl_init`.
pub(crate) const BLUETOOTH_POWER_PATH: u8 = 0x16;
/// The Bluetooth transmit path's value. SOURCE: `phy_param[20]`, read by
/// `phy_bt_tx_pwctrl_init`, `phy_bt_txdc_cal_new` and
/// `phy_txdc_cal_pwdet_init`.
pub(crate) const BLUETOOTH_TX_PATH: u8 = 1;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{
    system::owner::{SharedPhyAccess, SharedPhyContext},
    types::PhyForceTxRxPhase,
};

use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{Polled, SETTLE_ONE_MICRO, SETTLE_TWO_MICROS, WaitTally, poll::observed},
};

/// The twelve force tests of `phy_pbus_clear_reg`, in its order: every
/// point the debug printer names, and selector 5 on path 2.
///
/// SOURCE: complete rev0 ROM `phy_pbus_clear_reg` at `0x2f82_4572`, size
/// `0x90`.
const CLEAR: [ForceTest; 12] = {
    const fn at(selector: Selector, path: PbusPath, value: u16) -> ForceTest {
        ForceTest::new(PbusPoint::new(selector, path), value)
    }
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

/// The longest one force test waits: its one observation settle.
#[cfg(test)]
pub(crate) const FORCE_TEST_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(crate::wait::poll::OBSERVATION_MICROS);

/// The longest [`work_mode`] waits: its two settles.
#[cfg(test)]
pub(crate) const WORK_MODE_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(1 + 2);

/// The longest the PBUS clear waits: its twelve force tests and the work
/// mode's two settles.
#[cfg(test)]
pub(crate) const PBUS_CLEAR_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        12 * crate::wait::poll::OBSERVATION_MICROS + WORK_MODE_BOUND.as_micros(),
    );

/// The longest a force or a release of TX/RX waits: its two settles.
#[cfg(test)]
pub(crate) const FORCE_TXRX_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(2);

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
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus::force_test(
        registers,
        command,
        observed(counter, Polled::PbusForceTest),
    )
    .map_err(|fault| {
        record.exhausted(site, Transaction::Pbus(fault.command));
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port;
    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut port(registers));
    for command in CLEAR {
        force(counter, registers, command, record, site)?;
    }
    work_mode::<K>(counter, registers);
    Ok(())
}

/// MEASURE: does PBUS start by its bit's rise or by its level?
pub fn measure_start<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
) {
    use core::sync::atomic::Ordering::Relaxed;
    use oer_soc_espressif_esp32s31_hal::radio::phy::pbus::{measure, port, read_result};
    if measure::START[0].load(Relaxed) != 0 {
        return;
    }
    let point = PbusPoint::new(Selector::Bb, PbusPath::First);
    let mut at = 1;
    let mut put = |value: u32| {
        if let Some(cell) = measure::START.get(at) {
            cell.store(value, Relaxed);
        }
        at += 1;
    };
    let mut record = PhyRecord::CLEAN;
    let mut wait = || {
        for _ in 0..10 {
            crate::wait::short_settle(counter, SETTLE_TWO_MICROS);
        }
    };
    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut port(registers));
    put(u32::from(read_result(registers, point)));
    for (a, b) in [(0x055, 0x1aa), (0x0f0, 0x10f), (0x001, 0x0fe)] {
        let (a, b) = (ForceTest::new(point, a), ForceTest::new(point, b));
        // The control: the result follows a closed command.
        let mut closed = |registers: &mut _, command| {
            let _ = force(counter, registers, command, &mut record, WaitSite::TxIq);
        };
        closed(registers, a);
        put(u32::from(read_result(registers, point)));
        closed(registers, b);
        put(u32::from(read_result(registers, point)));
        // A command by the bit's rise, left open: its busy bit, its result.
        measure::publish(registers, a);
        let busy = measure::busy(registers);
        wait();
        put(busy);
        put(u32::from(read_result(registers, point)));
        // Another over the set bit.
        measure::publish(registers, b);
        let busy = measure::busy(registers);
        wait();
        put(busy);
        put(u32::from(read_result(registers, point)));
        // The bit's fall.
        measure::clear(registers);
        wait();
        put(u32::from(read_result(registers, point)));
        closed(registers, b);
        put(u32::from(read_result(registers, point)));
    }
    let rest = ForceTest::new(point, 0x189);
    let _ = force(counter, registers, rest, &mut record, WaitSite::TxIq);
    put(u32::from(read_result(registers, point)));
    put(u32::from(record.count()));
    work_mode::<K>(counter, registers);
    measure::START[0].store(1, Relaxed);
}

/// PBUS back in its work mode, and when the Wi-Fi baseband is enabled the
/// work mode's pulse between its one- and two-microsecond settles: the
/// tail of rev0 ROM `phy_pbus_clear_reg` and of libphy
/// `phy_xtal_duty_cal`'s pass.
pub(crate) fn work_mode<K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{agc, pbus::port};
    if oer_soc_espressif_family_radio_phy::pbus::configure_work_mode(&mut port(registers)) {
        crate::wait::short_settle(counter, SETTLE_ONE_MICRO);
        agc::configure_pbus_work_mode_pulse(registers);
        crate::wait::short_settle(counter, SETTLE_TWO_MICROS);
        agc::clear_pbus_work_mode_pulse(registers);
    }
}

/// Which sequence of `phy_force_txrx_off` a call runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForceTxRx {
    /// The force: the enable's two phases.
    Hold,
    /// The release: the disable's two phases.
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
    let phases = match force {
        ForceTxRx::Hold => [
            PhyForceTxRxPhase::EnableInitialPhase,
            PhyForceTxRxPhase::EnableFinalPhase,
        ],
        ForceTxRx::Release => [
            PhyForceTxRxPhase::DisableInitialPhase,
            PhyForceTxRxPhase::DisableFinalPhase,
        ],
    };
    for phase in phases {
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus::configure_force_txrx(registers, phase);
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

// A settle the procedures spin lies within the spun limit.
const _: () = if crate::wait::SPUN_SETTLE_MICROS < 2 {
    panic!("the spun limit holds the clear's two-microsecond settle");
};

// A settle the procedures spin lies within the spun limit.
const _: () = if crate::wait::SPUN_SETTLE_MICROS < 2 {
    panic!("the spun limit holds the work mode's two-microsecond settle");
};

// A settle the procedures spin lies within the spun limit.
const _: () = if crate::wait::SPUN_SETTLE_MICROS < 1 {
    panic!("the spun limit holds the force's one-microsecond settle");
};

#[cfg(test)]
mod journal_tests;
