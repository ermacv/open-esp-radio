//! The PHY's PBUS procedures: a force test, the PBUS clear, the force and
//! release of TX/RX, and the PBUS memory table. Each is a plain function
//! lent the registers and the settle counter, whole from its first write
//! to its last; one that waits for its hardware is lent the PHY's record
//! too and writes there the wait that ran out.

pub(crate) use oer_chips_esp32s31_hal::radio::phy::pbus::{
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
// SOURCE: pinned libphy `phy_init.o`, the initial `.data` of `phy_param` at
// the offset each line names, the same in the 22 vendor calibration blobs of
// tasks/601 (oer-notes/research/620-step2-2026-12-07.md, section 1).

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
use oer_chips_esp32s31_hal::{
    system::owner::{SharedPhyAccess, SharedPhyContext},
    types::PhyForceTxRxPhase,
};
use oer_portable_settle::SettleCounter;

use crate::{
    executor::wait::{
        PhyShortDelay, Polled, SETTLE_ONE_MICRO, SETTLE_TWO_MICROS, WaitTally, poll::observed,
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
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
pub(crate) const FORCE_TEST_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(crate::executor::wait::poll::OBSERVATION_MICROS);

/// The longest the PBUS clear waits: its twelve force tests and the work
/// mode's two settles.
#[cfg(test)]
pub(crate) const PBUS_CLEAR_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        12 * crate::executor::wait::poll::OBSERVATION_MICROS + 1 + 2,
    );

/// The longest a force or a release of TX/RX waits: its two settles.
#[cfg(test)]
pub(crate) const FORCE_TXRX_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(2);

/// `phy_pbus_force_test`, whole, in one observation settle on `counter`:
/// a wait that runs out is written to `record` at `site`.
///
/// # Errors
///
/// [`PhyFault::Pbus`]: the force test stayed busy past its wait.
pub(crate) fn force<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    command: ForceTest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    crate::executor::wait::timed(
        counter,
        crate::executor::wait::Op::Force,
        || -> Result<(), PhyFault> {
            oer_chips_esp32s31_hal::radio::phy::pbus::force_test(
                registers,
                command,
                observed(counter, Polled::PbusForceTest),
            )
            .map_err(|fault| {
                record.exhausted(site, Transaction::Pbus(fault.command));
                PhyFault::Pbus
            })
        },
    )
}

/// A parent's force test, as the parent names it: its command, and its two
/// inputs, the test done or its wait run out.
pub(crate) trait ParentForceTest {
    type Completion;

    fn command(&self) -> ForceTest;
    fn completed(self) -> Self::Completion;
    fn timed_out(self) -> Self::Completion;
}

/// A parent's force test, whole, in one observation settle: the parent's
/// input. A wait that runs out is written to `record` at `site` and is
/// the parent's timed-out input, which it decides on as it does today.
pub(crate) fn force_for_parent<B: ParentForceTest, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    binding: B,
    record: &mut PhyRecord,
    site: WaitSite,
) -> B::Completion {
    match oer_chips_esp32s31_hal::radio::phy::pbus::force_test(
        registers,
        binding.command(),
        observed(counter, Polled::PbusForceTest),
    ) {
        Ok(()) => binding.completed(),
        Err(fault) => {
            record.exhausted(site, Transaction::Pbus(fault.command));
            binding.timed_out()
        }
    }
}

/// `phy_pbus_clear_reg`, whole: debug mode, the twelve force tests, work
/// mode, and when the Wi-Fi baseband is enabled the work mode's pulse
/// between its one- and two-microsecond settles. The first force test that
/// runs out ends it, written to `record` at `site`.
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test stayed busy past its wait.
pub fn pbus_clear<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    const {
        if D::MAX_MICROS < 2 {
            panic!("the backend completes the clear's two-microsecond settle");
        }
    }
    use oer_chips_esp32s31_hal::radio::phy::pbus::port;
    oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut port(registers));
    for command in CLEAR {
        force(counter, registers, command, record, site)?;
    }
    work_mode::<D, K>(counter, registers);
    Ok(())
}

/// PBUS back in its work mode, and when the Wi-Fi baseband is enabled the
/// work mode's pulse between its one- and two-microsecond settles: the
/// tail of rev0 ROM `phy_pbus_clear_reg` and of libphy
/// `phy_xtal_duty_cal`'s pass.
pub(crate) fn work_mode<D: PhyShortDelay, K: SettleCounter + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyContext,
) {
    const {
        if D::MAX_MICROS < 2 {
            panic!("the backend completes the work mode's two-microsecond settle");
        }
    }
    use oer_chips_esp32s31_hal::radio::phy::{agc, pbus::port};
    if oer_chips_family_radio_phy::pbus::configure_work_mode(&mut port(registers)) {
        D::settle(counter, SETTLE_ONE_MICRO);
        agc::configure_pbus_work_mode_pulse(registers);
        D::settle(counter, SETTLE_TWO_MICROS);
        agc::clear_pbus_work_mode_pulse(registers);
    }
}

/// What a whole clear ended in, a parent's input: done, or a force test
/// ran out, which one the record keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyPbusClearOutcome {
    Cleared,
    ForceTestTimedOut,
}

impl PhyPbusClearOutcome {
    /// The clear's result as its parent's input.
    pub(crate) const fn of(cleared: Result<(), PhyFault>) -> Self {
        match cleared {
            Ok(()) => Self::Cleared,
            Err(
                PhyFault::Pbus
                | PhyFault::AnalogBus
                | PhyFault::FrequencyReady
                | PhyFault::TemperatureDac
                | PhyFault::EstimatorReady
                | PhyFault::SarReady
                | PhyFault::TxDcReady,
            ) => Self::ForceTestTimedOut,
        }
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
pub(crate) fn force_txrx<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    force: ForceTxRx,
) {
    const {
        if D::MAX_MICROS < 1 {
            panic!("the backend completes the force's one-microsecond settle");
        }
    }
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
        oer_chips_esp32s31_hal::radio::phy::pbus::configure_force_txrx(registers, phase);
        D::settle(counter, SETTLE_ONE_MICRO);
    }
}

/// Nesting count of archive `phy_force_txrx_off_new` held by the callers of
/// one balanced force/release call pair.
///
/// The vendor keeps the count in `phy_param`. Each call changes it by one;
/// a call leaving it at one runs the force sequence, and a call leaving it at
/// zero runs the release sequence. A pair entered at depth zero therefore
/// forces and releases, a pair entered at depth one releases by forcing again,
/// and deeper pairs touch no hardware. OER radio owners are serialized, so the
/// depth of every pair is known from its caller instead of a mutable counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyForceTxRxDepth(u8);

impl PhyForceTxRxDepth {
    /// No caller holds a force level.
    pub const OUTERMOST: Self = Self(0);

    /// The depth seen by a pair nested inside a pair entered at `self`.
    pub const fn nested(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// The sequence the pair's first call runs.
    pub const fn enter(self) -> Option<ForceTxRx> {
        match self.0 {
            0 => Some(ForceTxRx::Hold),
            _ => None,
        }
    }

    /// The sequence the pair's second call runs, restoring the count to
    /// `self`.
    pub const fn leave(self) -> Option<ForceTxRx> {
        match self.0 {
            0 => Some(ForceTxRx::Release),
            1 => Some(ForceTxRx::Hold),
            _ => None,
        }
    }
}

pub mod memory;

#[cfg(test)]
mod journal_tests;
