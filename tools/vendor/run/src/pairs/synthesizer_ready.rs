//! The pairs of the wait for the frequency synthesizer, over one ready at once and over one that takes its
//! time: the ROM's `phy_wait_freq_set_busy`, the wait alone, against [`await_frequency`]; and its
//! `phy_set_chan_freq_sw_start`, a channel's switch with a wait of its own inside, against [`switch_synthesizer`].

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::frequency_parameter_1_status;
use oer_ip_espressif_fe_model::frequency::{FrequencySynthesizer, READY_BEHIND_A_SWITCH};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_machine_model::{JournalLog, JournalPlaces, RunDuration, offset};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::SensedHardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    TableFrequency, await_frequency,
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    switch_synthesizer,
};
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step, with_pace};

/// How long the synthesizer takes from its switch, or from the run's beginning where the run makes none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Busy(Duration);

/// Ready at once, and as long as a board's switch took.
const CASES: [Busy; 2] = [Busy(Duration::ZERO), Busy(READY_BEHIND_A_SWITCH)];

/// The pair.
pub const PAIR: Pair<Busy> = Pair {
    name: "synthesizer-ready",
    vendor: "phy_wait_freq_set_busy",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::await_frequency",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: |Busy(length)| {
        let mut devices = super::as_written(());
        devices.fe.frequency = FrequencySynthesizer::with_readiness(0, Readiness::After(length));
        devices
    },
    run_ours: |_, counter, log| {
        made(log, |hardware, record, site| {
            await_frequency::<_>(counter, hardware, record, site)
        })
    },
    answered: &[],
    differences: &["the wait has an end, and a microsecond is held between its samples"],
    expected: super::Expected::Call(expected),
};

/// The frequency's place in the table, 2 412 MHz.
const INDEX: u32 = 12;

/// The pair of the switch.
pub const SWITCH: Pair<Busy> = Pair {
    name: "synthesizer-switch",
    vendor: "phy_set_chan_freq_sw_start",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::switch_synthesizer",
    arguments: |_| vec![(Reg::A0, INDEX), (Reg::A1, 0)],
    run_ours: |_, counter, log| {
        made(log, |hardware, record, site| {
            let frequency = TableFrequency::clamped(2_412);
            switch_synthesizer::<_>(counter, hardware, frequency, record, site)
        })
    },
    ..PAIR
};

/// `run` by ours on `log`.
fn made<'c>(
    log: &'c JournalLog<Devices, Mark>,
    run: impl FnOnce(
        &mut SensedHardware<'_, JournalPlaces<'c, Devices, Mark>, WithCalibration>,
        &mut PhyRecord,
        WaitSite,
    ) -> Result<(), PhyFault>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        run(hardware, &mut record, WaitSite::ChannelFrequency)
    })
    .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    .map(|()| super::Made::accesses(log))
}

/// How ours differs from the vendor's `phy_wait_freq_set_busy`, and from his `phy_set_chan_freq_sw_start`, whose
/// wait is the same, computed from the vendor's steps: the
/// vendor's, but **the wait has an end, and a microsecond is held between its samples**
/// (`FREQUENCY_READY`, 10 000 samples).
///
/// The vendor reads the ready bit again at once, for ever. A synthesizer that never locks would hold the PHY's
/// task with it, and every level below; so ours ends in a fault that the caller answers with its stop. The
/// end is counted in samples, and the hold gives the count a length, 10 ms whatever a read takes. A
/// microsecond is what ours can find the synthesizer ready late by. The end is not seen here, for a device
/// that is never ready gives the vendor's run none.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_wait_freq_set_busy`, `phy_set_chan_freq_sw_start`); `CLAUDE.md`, "Execution" (a poll has
/// a named count and period); the architect's word that the decision is ours and has its pair, 2026-12-30.
fn expected(vendor: &[Step]) -> Vec<Step> {
    with_pace(
        vendor,
        fe::REGION,
        offset!(frequency_parameter_1_status::OFFSET),
        RunDuration::from_micros(1),
    )
}
