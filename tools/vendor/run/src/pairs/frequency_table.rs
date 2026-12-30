//! The pair of the channel frequency's initialization: the library's `phy_set_chan_freq_hw_init(2, 4)`,
//! which sets the frequency's registers up, tunes the RFPLL at three frequencies, publishes the table
//! of 85 records and the commands of the analog bus behind it, against [`channel_frequency_init`].

use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::{frequency_parameter_1_status, word_0024_opaque};
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::offset;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyChannelFrequencyInitRequest, PhyConfig, PhyState, REGISTRATION_CHANNEL,
    channel_frequency_init, record::PhyRecord,
};
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use oer_analysis_journal_run::planes::Mark;

use super::left_out::{Gone, left_out};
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
    starts: super::Starts::ZerosAndOnes,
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

/// The two words that hold the parameters of the frequency's memory: the base of kind 0, and the stride with
/// the base of the table's records.
const KIND_0: Offset = offset!(word_0024_opaque::OFFSET);
const RECORDS: Offset = offset!(frequency_parameter_1_status::OFFSET);

/// How many reads of [`RECORDS`] the vendor makes ahead of a write of the memory: 85 records and ten commands.
const READ_BACK: usize = 95;

/// The vendor's steps that ours leaves out: the reads back, and one of [`KIND_0`] behind them.
pub(super) const GONE: [Gone; READ_BACK + 1] = {
    let mut gone = [Gone::Read((fe::REGION, RECORDS)); READ_BACK + 1];
    gone[READ_BACK] = Gone::Read((fe::REGION, KIND_0));
    gone
};

/// How ours differs from the vendor's `phy_set_chan_freq_hw_init`, computed from the vendor's steps: the
/// vendor's, but
///
/// 1. **the parameters of the frequency's memory are not read back.** Before each of the table's 85
///    records, and before eleven of the commands behind it, the vendor reads a word that
///    `phy_freq_reg_init` wrote at the head of this same function (`fe+0x028`, or `fe+0x024` for the
///    commands of kind 0), and takes from it the memory's bases and its stride
///    (`phy_get_freq_mem_param`). Ours has them as constants. These 96 reads are dropped ([`GONE`]):
///    no write of the same word follows one, as it does where a word is changed.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_get_freq_mem_param`, `phy_freq_reg_init`); the owner's
/// word: `CLAUDE.md`, "Hardware access" (a register the code wrote is not read again to decide
/// anything).
fn expected(vendor: &[Step]) -> Vec<Step> {
    left_out(vendor, &GONE)
}
