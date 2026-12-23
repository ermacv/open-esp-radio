//! The first comparison: the vendor's `phy_pbus_clear_reg` (complete rev0
//! ROM) against our `pbus_clear`, over `PhyDevices` scripted as the PHY's
//! `the_clear_runs_the_rom_s_debug_mode_twelve_force_tests_and_work_mode`
//! scripts them: both basebands, PBUS idle at its first read and 5 µs
//! after each command.

use oer_analysis_journal_run::{
    image::Image,
    planes::{self, Viewed},
    run,
};
use oer_portable_machine_mmio::HostTooSmall;
use oer_portable_machine_model::{AsWritten, JournalLog};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Image as Space};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    fault::PhyFault,
    pbus_clear,
    record::{PhyRecord, WaitSite},
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use crate::{
    ours::Counting,
    registration::{State, state_as_written},
};

/// The vendor's function.
pub const FUNCTION: &str = "phy_pbus_clear_reg";
/// Ours, by its path.
pub const PROCEDURE: &str = "oer_soc_espressif_esp32s31_drivers_radio_phy::pbus_clear";

/// One case: the Wi-Fi baseband and when PBUS's force test reads idle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub baseband: WifiBaseband,
    pub idle: HostIdle,
}

/// The cases, in the order the PHY's test runs them.
pub const CASES: [Case; 4] = {
    const AT_ONCE: HostIdle = HostIdle::AtFirstRead;
    const AFTER: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(5));
    [
        Case {
            baseband: WifiBaseband::Disabled,
            idle: AT_ONCE,
        },
        Case {
            baseband: WifiBaseband::Disabled,
            idle: AFTER,
        },
        Case {
            baseband: WifiBaseband::Enabled,
            idle: AT_ONCE,
        },
        Case {
            baseband: WifiBaseband::Enabled,
            idle: AFTER,
        },
    ]
};

type Devices = PhyDevices<AsWritten>;

/// The models of `case`, made fresh for each side.
const fn devices(case: Case) -> Devices {
    PhyDevices::new(PbusScript::Idle(case.idle), case.baseband, AsWritten)
}

/// What a case's two runs left.
pub struct Compared {
    pub case: Case,
    /// Our procedure's result and its record; none where the journal could
    /// not hold the blocks.
    pub ours: Result<(Result<(), PhyFault>, PhyRecord), HostTooSmall>,
    pub ours_view: Vec<Viewed>,
    /// Our models' state at the start and at the end.
    pub ours_state: (State, State),
    pub vendor: run::Run,
    pub vendor_view: Vec<Viewed>,
    /// The vendor's models' state at the start and at the end.
    pub vendor_state: (State, State),
}

/// Run `case` on both sides: ours, then the vendor's from `entry` of
/// `image`, each call to `hold` taken as `ets_delay_us`.
pub fn compare(
    image: &Image,
    entry: Address<Space>,
    hold: Option<Address<Space>>,
    case: Case,
) -> Compared {
    let mut ours_log = JournalLog::marked(devices(case));
    let memories = RadioMemories::new(&mut ours_log, 0);
    let ours_start = state_as_written(&ours_log);
    let ours = {
        let log = &ours_log;
        let counter = Counting::new(log);
        let mut record = PhyRecord::CLEAN;
        with_sensed_hardware(log, memories, |hardware| {
            pbus_clear::<_>(&counter, hardware, &mut record, WaitSite::WakePbusClear)
        })
        .map(|cleared| (cleared, record))
    };
    let mut vendor_log = JournalLog::marked(devices(case));
    // The same memories as ours, which the vendor's bus reaches by address.
    let _placed: RadioMemories = RadioMemories::new(&mut vendor_log, 0);
    let vendor_start = state_as_written(&vendor_log);
    let vendor = run::run(
        image,
        entry,
        &[],
        run::Calls {
            hold,
            answered: &[],
            marked: &[],
            span: None,
            paired: &[],
            overridden: &[],
            weak: &[],
        },
        &vendor_log,
        &mut |_, _| {},
    );
    Compared {
        case,
        ours,
        ours_view: planes::view(&ours_log.entries()),
        ours_state: (ours_start, state_as_written(&ours_log)),
        vendor,
        vendor_view: planes::view(&vendor_log.entries()),
        vendor_state: (vendor_start, state_as_written(&vendor_log)),
    }
}
