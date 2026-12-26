//! What the tests of the PHY's operations share: a run on a PHY over a
//! journal of register accesses, and two runs compared, each on a journal
//! of its own over fresh models.

use oer_portable_machine_model::{Answers, AsWritten, JournalLog, Unmarked, compare_runs};

use crate::radio::domain::{PhyHardware, WithCalibration};
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_hardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

/// The models with every script at its default, over registers that read
/// as written.
pub(crate) type Devices = PhyDevices<AsWritten>;

/// The placement of a PHY over a journal whose reads `A` answers.
pub(crate) type Placement<'a, A = Devices> = JournalPlacement<'a, A, Unmarked>;

/// A PHY over a journal whose reads `A` answers.
pub(crate) type Hardware<'h, 'a, A = Devices> = PhyHardware<'h, Placement<'a, A>, WithCalibration>;

/// The models with every script at its default: PBUS idle at its first
/// read, the Wi-Fi baseband enabled.
pub(crate) const fn quiet() -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    )
}

/// `run` on a PHY over `log`, every word of its memories `fill` before the
/// run, and what it returned.
pub(crate) fn on_journal<A: Answers, R>(
    log: &mut JournalLog<A>,
    fill: u32,
    run: impl FnOnce(&mut Hardware<'_, '_, A>) -> R,
) -> R {
    let memories = RadioMemories::new(log, fill);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

/// `operation` and `expected`, each on a journal of its own over the
/// models `make` builds and memory of `fill`, make the same accesses in
/// the same order.
pub(crate) fn same_accesses<A: Answers>(
    make: impl Fn() -> A,
    fill: u32,
    operation: impl FnOnce(&mut Hardware<'_, '_, A>),
    expected: impl FnOnce(&mut Hardware<'_, '_, A>),
) {
    let difference = compare_runs(
        make,
        |log| on_journal(log, fill, operation),
        |log| on_journal(log, fill, expected),
    );
    assert_eq!(difference, None);
}
