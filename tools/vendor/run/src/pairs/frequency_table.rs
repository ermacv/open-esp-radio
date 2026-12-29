//! The pair of the channel frequency's initialization: the library's `phy_set_chan_freq_hw_init(2, 4)`,
//! which sets the frequency's registers up, tunes the RFPLL at three frequencies, publishes the table
//! of 85 records and the commands of the analog bus behind it, against [`channel_frequency_init`].

use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyChannelFrequencyInitRequest, PhyConfig, PhyState, REGISTRATION_CHANNEL,
    channel_frequency_init, record::PhyRecord,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use oer_analysis_journal_run::planes::Mark;

use super::{Devices, Pair, Start, Step};

/// The one case. The two duties of the crystal are the vendor's initial data on both sides, zero
/// (`phy_param[0x19f]`, `phy_param[0x1a0]`); those that a calibration finds are the whole run's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "frequency-table",
    vendor: "phy_set_chan_freq_hw_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::channel_frequency_init",
    start: Start::InLibrary,
    first: None,
    // SOURCE: Blobray `call-arguments --symbol phy_set_chan_freq_hw_init` over
    // `pin:esp32s31/libphy`: its one caller, `phy_rf_init`.
    arguments: |_| vec![(Reg::A0, 2), (Reg::A1, 4)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Cold],
    fill: 0,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the parameters of the frequency's memory are not read back from their registers",
    ],
    expected: super::Expected::Call(expected),
};

/// Ours: the whole procedure.
fn run_ours<'c>(
    _case: Cold,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let duties = PhyState::new(PhyConfig::production())
        .calibration_snapshot(REGISTRATION_CHANNEL)
        .common
        .xtal_duty;
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        channel_frequency_init::<_>(
            counter,
            hardware,
            PhyChannelFrequencyInitRequest {
                middle_xtal_duty: duties.middle,
                outer_xtal_duty: duties.outer,
            },
            &mut record,
        )
    })
    .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    .map(|_| super::Made::accesses(log))
}

/// The two words that hold the parameters of the frequency's memory: a kind's base, the stride and
/// the base of the table's records.
const PARAMETERS: [Offset; 2] = [Offset::new(0x24), Offset::new(0x28)];
/// The frequency's control word, whose read begins each write of the memory.
const CONTROL: Offset = Offset::new(0x1c);

fn reads(step: &Step, words: &[Offset]) -> bool {
    matches!(step, Step::Access(access)
        if access.region == fe::REGION
            && words.contains(&access.offset)
            && access.direction == Direction::Read)
}

/// How ours differs from the vendor's `phy_set_chan_freq_hw_init`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the parameters of the frequency's memory are not read back.** Before each of the table's 85
///    records, and before ten of the commands behind it, the vendor reads a word that
///    `phy_freq_reg_init` wrote at the head of this same function (`fe+0x028`, or `fe+0x024` for the
///    commands of kind 0), and takes from it the memory's bases and its stride
///    (`phy_get_freq_mem_param`). Ours has them as constants. Such a read is the one right before a
///    write of the memory, which begins with a read of the control word (`fe+0x01c`); it is dropped.
///    Any other read of the two words stays.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_get_freq_mem_param`, `phy_freq_reg_init`); the owner's
/// word: `CLAUDE.md`, "Hardware access" (a register the code wrote is not read again to decide
/// anything).
fn expected(vendor: &[Step]) -> Vec<Step> {
    let next = vendor.iter().skip(1).map(Some).chain([None]);
    vendor
        .iter()
        .zip(next)
        .filter(|(step, next)| {
            !(reads(step, &PARAMETERS) && next.is_some_and(|next| reads(next, &[CONTROL])))
        })
        .map(|(step, _)| *step)
        .collect()
}
