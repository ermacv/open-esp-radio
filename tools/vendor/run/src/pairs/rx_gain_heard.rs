//! The pair of the RX gain's calibration that listens first: the whole `phy_set_rx_gain_table` against ours told to
//! keep the codes of a busy channel, over a quiet channel and over a busy one.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_block::registers::{
    control, estimator_config, pbus_command, word_0800_opaque,
};
use oer_ip_espressif_fe_model::estimator::{
    Accumulators, Activity, Estimator, EstimatorScript, Signal,
};
use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_machine_model::offset;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyConfig, PhyState, ReceiveDcPair, record::PhyRecord, rx_gain_unless_busy, tracking::Busy,
};

use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step, Time};

/// What the estimator hears (made up for the pair): a power below every threshold, or above.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Quiet,
    Busy,
}

/// The pair.
pub const PAIR: Pair<Channel> = Pair {
    name: "rx-gain-heard",
    vendor: "phy_set_rx_gain_table",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::rx_gain_unless_busy",
    start: Start::InLibrary,
    first: None,
    // SOURCE: Blobray `call-arguments --symbol phy_set_rx_gain_table` over `pin:esp32s31/libphy`: each of its three
    // callers.
    arguments: |_| vec![(Reg::A0, 0x985), (Reg::A1, 0)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Holds(0),
    answers: super::Answers::Left,
    cases: &[Channel::Quiet, Channel::Busy],
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "ours listens before the first search",
        "a busy channel ends it there",
    ],
    expected: super::Expected::Case(expected),
};

fn models(case: Channel) -> Devices {
    let mut devices = super::as_written(case);
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, Readiness::AtFirstRead);
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::AtFirstRead,
        beside: 0,
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([
            0,
            0,
            match case {
                Channel::Quiet => 0x40,
                Channel::Busy => 0x7fff_ffff,
            },
        ]),
        signal: Signal::Constant([0; 4]),
    });
    devices
}

fn run_ours<'c>(
    _case: Channel,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let state = PhyState::new(PhyConfig::production());
    let mut tables = state.rx_gain_tables();
    // What a calibration in which nothing is found leaves, and what the vendor's steps force.
    tables.shared_index_dc = [ReceiveDcPair::MIDDLE; 11];
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        rx_gain_unless_busy::<_, _>(
            counter,
            hardware,
            state.rx_gain_init_parameters(),
            &mut tables,
            &mut record,
            Busy::Keep,
        )
        .map_err(|fault| format!("{fault:?}"))
    })
    .map(|_| super::Made::accesses(log))
}

/// The words of the front end by which the vendor's steps are told apart.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE: `CALIBRATION_CLOCK` is the first that each bank's set-up reads,
/// `DC_CONTROL` the one that each search clears and leaves, `COMMAND` the PBUS's,
/// `ESTIMATOR` the first that an estimate's enable reads.
const CALIBRATION_CLOCK: Offset = offset!(word_0800_opaque::OFFSET);
const DC_CONTROL: Offset = offset!(control::OFFSET);
const COMMAND: Offset = offset!(pbus_command::OFFSET);
const ESTIMATOR: Offset = offset!(estimator_config::OFFSET);

/// The shared bank's gains, a search each.
const SHARED_GAINS: usize = 11;

/// Whether `step` accesses the front end's word at `offset` in `direction`.
fn of(step: &Step, offset: Offset, direction: Direction) -> bool {
    matches!(step, Step::Access(access)
        if access.region == fe::REGION
            && access.offset == offset
            && access.direction == direction)
}

/// The vendor's steps of the shared bank by which the listening is said.
struct Parts<'v> {
    /// To the first gain's set-up.
    ahead: &'v [Step],
    /// The eighth gain's set-up.
    eighth: &'v [Step],
    /// The first two of a gain's forces: both first paths at the unset codes.
    codes: &'v [Step],
    /// The first gain's set-up and its search to the settle ahead of its first estimate.
    first: &'v [Step],
    /// The first settle.
    settle: &'v [Step],
    /// The first estimate and the second, which finds the estimator's words as the first left them.
    estimates: [&'v [Step]; 2],
    /// Behind the first estimate.
    behind: &'v [Step],
    /// The bank's take-down.
    down: &'v [Step],
    /// The control's end, behind both banks.
    left: &'v [Step],
}

/// `steps` ahead of the first that `is`, and from it on.
fn split(steps: &[Step], is: impl Fn(&Step) -> bool) -> Option<(&[Step], &[Step])> {
    steps.split_at_checked(steps.iter().position(is)?)
}

/// `vendor` in its parts; none where it has not the shape that these say.
fn parts(vendor: &[Step]) -> Option<Parts<'_>> {
    let control = |step: &Step| of(step, DC_CONTROL, Direction::Read);
    // The hold around both banks: the control read and written.
    let (_, held) = split(vendor, control)?;
    let mut rest = held.get(2..)?;
    // A search: the gain's set-up, the control cleared, the search, the control left.
    let mut search = || {
        let (set_up, cleared) = split(rest, control)?;
        let (_, left) = split(cleared.get(2..)?, control)?;
        rest = left.get(2..)?;
        Some(set_up)
    };
    let searches: Vec<&[Step]> = (0..SHARED_GAINS).map_while(|_| search()).collect();
    if searches.len() != SHARED_GAINS {
        return None;
    }
    let eighth = *searches.get(7)?;
    let codes = eighth.chunks_exact(eighth.len().checked_div(4)?).next()?;
    let (down, _) = split(rest, |step| of(step, CALIBRATION_CLOCK, Direction::Read))?;
    // The first gain's set-up follows the bank's, and is as long as another's.
    let (_, first) = searches
        .first()?
        .split_at_checked(searches.first()?.len().checked_sub(eighth.len())?)?;
    let start = first.as_ptr();
    let (ahead, first) =
        vendor.split_at_checked(vendor.iter().position(|step| core::ptr::eq(step, start))?)?;
    let (first, settled) = split(
        first,
        |step| matches!(step, Step::Time(Time::Hold(time)) if time.as_micros() == 10),
    )?;
    let (settle, measured) = settled.split_at_checked(1)?;
    // An estimate begins with a read of the estimator's window, and ends where the next one or a force does.
    let begins = |step: &Step| of(step, ESTIMATOR, Direction::Read);
    let length = measured.iter().enumerate().skip(1).find_map(|(at, step)| {
        (begins(step) || of(step, COMMAND, Direction::Read)).then_some(at)
    })?;
    let (once, behind) = measured.split_at_checked(length)?;
    let (_, again) = split(behind, begins)?;
    Some(Parts {
        ahead,
        eighth,
        codes,
        first,
        settle,
        estimates: [once, again.get(..length)?],
        behind,
        down,
        left: vendor.get(vendor.iter().rposition(control)?..)?.get(..2)?,
    })
}

/// How ours differs from the vendor's `phy_set_rx_gain_table`, computed from the vendor's steps: the vendor's, with
/// the control's field as its own pair says (`dco-rx-gain-table`), but
///
/// 1. **ours listens before the shared bank's first search**: the bank's eighth gain set up as the vendor sets it up,
///    the first paths' codes forced to the last calibration's (the unset ones here), the vendor's settle and one
///    estimate of its own. The first search's first estimate then finds the estimator's words as an estimate leaves
///    them, as the vendor's second does.
/// 2. **a busy channel ends it there**: the shared bank's take-down and the control's end follow, and neither the
///    other bank nor the publication.
///
/// A read of the PBUS's command finds what was last written there.
///
/// SOURCE: HW_S31_BUSY_BEFORE_THE_GAIN_20261229 (what a source costs the calibration, and by what it is heard); the
/// departure is the application's choice (`Busy::Keep`).
fn expected(case: Channel, vendor: &[Step]) -> Vec<Step> {
    let vendor = super::dco_control::expected(vendor);
    let Some(parts) = parts(&vendor) else {
        return Vec::new();
    };
    let [first, second] = parts.estimates;
    let mut expected = [parts.ahead, parts.eighth, parts.codes, parts.settle, first].concat();
    match case {
        Channel::Quiet => {
            for part in [parts.first, parts.settle, second, parts.behind] {
                expected.extend_from_slice(part);
            }
        }
        Channel::Busy => {
            for part in [parts.down, parts.left] {
                expected.extend_from_slice(part);
            }
        }
    }
    let mut written = None;
    for step in &mut expected {
        let read = of(step, COMMAND, Direction::Read);
        let write = of(step, COMMAND, Direction::Write);
        if let Step::Access(access) = step {
            if write {
                written = Some(access.value);
            }
            if let (true, Some(value)) = (read, written) {
                access.value = value;
            }
        }
    }
    expected
}
