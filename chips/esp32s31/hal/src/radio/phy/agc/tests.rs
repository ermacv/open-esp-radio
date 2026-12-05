//! The work mode's pulse on the journal of register accesses, each
//! operation against the PAC's accessors with literal values on a second
//! journal, over the PBUS and modem models.

use oer_chips_esp32s31_pac::wifi_bb::agc_shared_control::ForcedGainEnable;
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

use crate::{
    phy_blocks_mut,
    radio::{
        domain::PhyHardware,
        phy::{
            devices::{PbusScript, PhyDevices, WifiBaseband},
            registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
        },
    },
};

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

/// Run `run` on a PHY over `log`.
fn on_journal(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>)) {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, run).expect("each memory holds its block's window");
}

/// `operation` and `expected`, each on a journal of its own over fresh
/// models, make the same accesses in the same order.
fn same_accesses(
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        || {
            PhyDevices::new(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
                AsWritten,
            )
        },
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

#[test]
fn the_work_mode_s_pulse_forces_gain_index_0x32_then_enables_the_force() {
    // SOURCE: ROM_REV0_PHY_PBUS: after the work mode's 1 µs delay, the
    // forced gain index, then its enable, each by a fresh read.
    same_accesses(
        |hardware| super::configure_pbus_work_mode_pulse(hardware),
        |hardware| {
            let agc = &mut phy_blocks_mut(hardware).phy_agc_oracle;
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_index(0x32);
            });
            agc.wifi_bb.modify_agc_shared_control(|w| {
                w.set_forced_gain_enable(ForcedGainEnable::Enabled);
            });
        },
    );
}

#[test]
fn the_work_mode_s_pulse_ends_with_the_force_disabled() {
    // SOURCE: ROM_REV0_PHY_PBUS: after the 2 µs delay, the force's enable
    // cleared by a fresh read; the index stays.
    same_accesses(
        |hardware| super::clear_pbus_work_mode_pulse(hardware),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_agc_oracle
                .wifi_bb
                .modify_agc_shared_control(|w| {
                    w.set_forced_gain_enable(ForcedGainEnable::Disabled);
                });
        },
    );
}
