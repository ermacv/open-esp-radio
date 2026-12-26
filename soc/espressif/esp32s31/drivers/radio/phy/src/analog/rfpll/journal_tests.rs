//! The RFPLL's two procedures on the journal of register accesses: the
//! codes the capacitor search programs and the outcome it ends in, the
//! lock poll and its record, the ready poll and its bound, and the fault
//! at each command, read from the journal and the record.

use core::cell::Cell;
use oer_portable_machine_model::{Access, AsWritten, Entry, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
    Command, OnTheBus, ReadWrite, bus_view,
};
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use std::{collections::BTreeMap, vec::Vec};

use super::{
    CAP_SEARCH_SAMPLES_PER_DIRECTION, FREQUENCY_READY, LOCK_POLL, RfpllFrequencyOutcome,
    RfpllFrequencyRequest, SET_FREQUENCY_BOUND, SET_TABLE_FREQUENCY_BOUND, TableFrequency,
    set_frequency, set_table_frequency, table_frequency, track_cap,
};
use crate::{
    analog::i2c::{Address, analog_i2c},
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The observation settle's bound, on a counter a microsecond a sample.
pub(crate) const OBSERVATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(20);

/// The settle's last read after its command: a microsecond past its bound
/// (the command's write and the first sample take no time, the first read
/// follows the second sample, the read after the sample that sees the
/// bound is the last).
pub(crate) const LAST_READ: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(OBSERVATION_BOUND.as_micros() + 1);

/// A host busy a microsecond past the last read: the wait runs out.
pub(crate) const PAST_LAST_READ: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(LAST_READ.as_micros() + 1);

/// Each settle's last sample, past its limit, on a counter a microsecond a
/// sample.
pub(crate) const SAMPLE_PAST: u64 = 1;

/// When the lock status reads locked: from the read that follows this
/// many lock reads of the run, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lock {
    SeenAt(u32),
    Never,
}

/// What the RFPLL's analog bytes read: when the lock is seen, the
/// calibrated capacitor, and the search's status: `statuses` for its first
/// reads, then `then`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Synthesizer {
    pub(crate) lock: Lock,
    pub(crate) calibrated: u16,
    pub(crate) statuses: &'static [u8],
    pub(crate) then: u8,
}

impl Synthesizer {
    /// A short run: the lock seen at once, the search two samples down (two
    /// boundaries) and thirty up, none accepted, from 0x1fe: the up
    /// candidates run past 0x1ff, as the vendor's.
    pub(crate) const SHORT: Self = Self {
        lock: Lock::SeenAt(0),
        calibrated: 0x1fe,
        statuses: &[],
        then: 1,
    };

    /// The byte a read of `address` finds after `earlier` reads of it.
    pub(crate) fn byte(self, address: Address, earlier: u32) -> Option<u8> {
        use analog_i2c::rfpll::{calibrated_capacitor_low, capacitor_search_status, lock_status};
        let [low, high] = self.calibrated.to_le_bytes();
        if address == lock_status::ADDRESS {
            let locked = match self.lock {
                Lock::SeenAt(reads) => earlier >= reads,
                Lock::Never => false,
            };
            let lock = lock_status::LOCK_STATUS
                .place(u8::from(locked))
                .expect("one bit");
            let high = lock_status::CALIBRATED_CAPACITOR_HIGH
                .place(high)
                .expect("the capacitor's ninth bit");
            Some(high.apply(lock.apply(0)))
        } else if address == calibrated_capacitor_low::ADDRESS {
            Some(low)
        } else if address == capacitor_search_status::ADDRESS {
            let status = usize::try_from(earlier)
                .ok()
                .and_then(|index| self.statuses.get(index))
                .copied()
                .unwrap_or(self.then);
            capacitor_search_status::CAPACITOR_SEARCH_STATUS
                .place(status)
                .map(|status| status.apply(0))
        } else {
            None
        }
    }

    /// The RFPLL's bytes behind the analog master, each read counted from
    /// the run's first; every other register as written.
    pub(crate) fn space(self) -> CountedSpace<impl Fn(Address, u32) -> Option<u8> + Copy> {
        CountedSpace::new(move |address, earlier| self.byte(address, earlier))
    }

    /// The models of a run over these bytes, the analog master's hosts as
    /// `script` says.
    pub(crate) fn models(
        self,
        script: HostScript,
    ) -> Devices<CountedSpace<impl Fn(Address, u32) -> Option<u8> + Copy>> {
        models(script, self.space())
    }
}

/// Analog registers that read as `bytes` gives them by their address and
/// the reads of it before, and as written where it gives none (made up for
/// a test: the RFPLL's bytes as a run scripts them).
pub(crate) struct CountedSpace<F> {
    bytes: F,
    reads: Cell<BTreeMap<Address, u32>>,
    rest: AnalogAsWritten,
}

impl<F> core::fmt::Debug for CountedSpace<F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CountedSpace").finish_non_exhaustive()
    }
}

impl<F: Fn(Address, u32) -> Option<u8>> CountedSpace<F> {
    pub(crate) fn new(bytes: F) -> Self {
        Self {
            bytes,
            reads: Cell::new(BTreeMap::new()),
            rest: AnalogAsWritten::behind_the_sensor_s_power_on(),
        }
    }
}

impl<F: Fn(Address, u32) -> Option<u8>> AnalogSpace for CountedSpace<F> {
    fn written(&self, address: Address, byte: u8, now: oer_portable_machine_model::RunInstant) {
        self.rest.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        let mut reads = self.reads.take();
        let count = reads.entry(address).or_insert(0);
        let earlier = *count;
        *count = count.saturating_add(1);
        self.reads.set(reads);
        (self.bytes)(address, earlier).unwrap_or_else(|| self.rest.answer(address, now))
    }
}

/// The models of a run: the analog master as `script` says over `space`,
/// PBUS idle and the baseband enabled, every other word as written.
pub(crate) type Devices<S> = PhyDevices<AsWritten, S>;

pub(crate) fn models<S: AnalogSpace>(script: HostScript, space: S) -> Devices<S> {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, space),
        AsWritten,
    )
}

/// `devices` with the table frequency ready as `readiness` says.
fn ready_as<S: AnalogSpace>(mut devices: Devices<S>, readiness: FrequencyReadiness) -> Devices<S> {
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, readiness);
    devices
}

/// The models with the hosts idle at once over registers that read as
/// written.
fn idle() -> Devices<AnalogAsWritten> {
    models(AT_ONCE, AnalogAsWritten::behind_the_sensor_s_power_on())
}

const REQUEST: RfpllFrequencyRequest = RfpllFrequencyRequest {
    frequency: super::SynthesizerFrequency::from_mhz(0x985),
};

const SITE: WaitSite = WaitSite::ChannelFrequencyInit;

/// What a direct run ended in: its result, its record, the microseconds
/// its counter moved, and its journal with the models after it.
struct Direct<S: AnalogSpace> {
    result: Result<RfpllFrequencyOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    log: JournalLog<Devices<S>>,
}

impl<S: AnalogSpace> Direct<S> {
    fn analog(&self) -> &AnalogMaster<S> {
        &self.log.answers().analog
    }

    fn accesses(&self) -> Vec<Access> {
        self.log.accesses()
    }

    fn commands(&self) -> Vec<Command> {
        bus_commands(&self.accesses())
    }

    /// The capacitor codes the run programmed, in order.
    fn programmed(&self) -> Vec<u16> {
        programmed(&self.commands())
    }

    /// The lock status reads: every read of its byte but the calibrated
    /// capacitor's ninth bit after them.
    fn lock_reads(&self) -> usize {
        status_byte_reads(&self.commands()).saturating_sub(1)
    }
}

/// The bus's commands of `accesses`, in their order, as the bus's view
/// reads them.
pub(crate) fn bus_commands(accesses: &[Access]) -> Vec<Command> {
    let entries: Vec<Entry<()>> = accesses.iter().copied().map(Entry::Access).collect();
    bus_view(&entries)
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
            _ => None,
        })
        .collect()
}

/// The byte a write command carries; none for a read.
fn written(command: Command) -> Option<u8> {
    match command.direction {
        ReadWrite::Write => Some(command.byte),
        ReadWrite::Read => None,
    }
}

/// The capacitor codes `commands` programmed, in order: each low byte's
/// write and the ninth bit's write that follows it.
pub(crate) fn programmed(commands: &[Command]) -> Vec<u16> {
    use analog_i2c::rfpll::{capacitor_high::CAPACITOR_HIGH, capacitor_low};
    let mut low = None;
    let mut codes = Vec::new();
    for command in commands {
        match (written(*command), low) {
            (Some(byte), _) if command.address == capacitor_low::ADDRESS => low = Some(byte),
            (Some(byte), Some(first)) if command.address == CAPACITOR_HIGH.address() => {
                codes.push(u16::from_le_bytes([first, CAPACITOR_HIGH.extract(byte)]));
                low = None;
            }
            _ => {}
        }
    }
    codes
}

/// The reads of the lock status' byte in `commands`: a direct run's lock
/// reads and its read of the calibrated capacitor's ninth bit.
pub(crate) fn status_byte_reads(commands: &[Command]) -> usize {
    commands
        .iter()
        .filter(|command| {
            written(**command).is_none()
                && command.address == analog_i2c::rfpll::lock_status::ADDRESS
        })
        .count()
}

/// The longest of each wait, written here from its source apart from the
/// bounds' formulas: `phy_wait_rfpll_cal_end`'s delay before each lock
/// read, `phy_rfpll_cap_init_cal_new`'s after each capacitor write, and a
/// bus command's two waits (before its start and for its completion), each
/// an observation settle.
pub(crate) const LOCK_SETTLE_LONGEST: u64 = 20;
pub(crate) const CAP_SETTLE_LONGEST: u64 = 5;
pub(crate) const COMMAND_LONGEST: u64 = 2 * crate::wait::poll::OBSERVATION.limit().as_micros();

/// The sum of the waits of `runs` direct runs and their commands in
/// `accesses`, each wait at its longest, read from the journal: a lock
/// settle a lock read, a capacitor settle a programmed code, a command's
/// two waits a command.
pub(crate) fn longest_waits(accesses: &[Access], runs: usize) -> u64 {
    let commands = bus_commands(accesses);
    let locks = status_byte_reads(&commands).saturating_sub(runs) as u64;
    locks * LOCK_SETTLE_LONGEST
        + programmed(&commands).len() as u64 * CAP_SETTLE_LONGEST
        + commands.len() as u64 * COMMAND_LONGEST
}

/// The bytes of the longest direct run that ends done: the lock never
/// seen, no capacitor accepted, so both directions run to their bound.
pub(crate) const LONGEST: Synthesizer = Synthesizer {
    lock: Lock::Never,
    calibrated: 100,
    statuses: &[],
    then: 3,
};

/// The hosts idle at once.
pub(crate) const AT_ONCE: HostScript = HostScript::Idle(HostIdle::AtFirstRead);

fn direct<S: AnalogSpace>(devices: Devices<S>) -> Direct<S> {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            set_frequency::<_>(&log, hardware, REQUEST, &mut record, SITE)
        })
        .expect("each memory holds its block's window")
    };
    Direct {
        result,
        record,
        micros: log.time().now(),
        log,
    }
}

/// The candidates the vendor's search writes over [`Synthesizer::SHORT`]:
/// 0x1fe and 0x1fd down (two boundaries), then thirty up from 0x1ff, the
/// ninth bit of each as its programmed code holds it (0x200 on as 0 on).
fn short_candidates() -> impl Iterator<Item = u16> {
    [0x1fe, 0x1fd]
        .into_iter()
        .chain((0x1ff..0x1ff + u16::from(CAP_SEARCH_SAMPLES_PER_DIRECTION)).map(|c| c & 0x1ff))
}

fn searched(calibrated: u16, statuses: &'static [u8], then: u8) -> Direct<impl AnalogSpace> {
    direct(
        Synthesizer {
            lock: Lock::SeenAt(0),
            calibrated,
            statuses,
            then,
        }
        .models(AT_ONCE),
    )
}

#[test]
fn a_lock_seen_within_the_poll_is_observed_and_one_not_seen_is_recorded_and_goes_on() {
    let attempts = LOCK_POLL.samples();
    for (lock, observed, reads) in [
        (Lock::SeenAt(0), true, 1),
        (Lock::SeenAt(4), true, 5),
        (Lock::SeenAt(attempts - 1), true, attempts),
        (Lock::SeenAt(attempts), false, attempts),
        (Lock::Never, false, attempts),
    ] {
        let run = direct(
            Synthesizer {
                lock,
                ..Synthesizer::SHORT
            }
            .models(AT_ONCE),
        );
        let outcome = run.result.expect("a lock not seen goes on");
        assert_eq!(outcome.lock_observed, observed, "{lock:?}");
        assert_eq!(run.lock_reads(), reads as usize, "{lock:?}");
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            (!observed).then_some((SITE, Transaction::RfpllLock)),
            "{lock:?}"
        );
        // The search ran after the poll either way.
        assert_eq!(outcome.initial_cap, Synthesizer::SHORT.calibrated);
    }
}

#[test]
fn the_search_restarts_upward_from_the_initial_code_and_averages_the_accepted() {
    // Down: accepted, a boundary, another status, accepted, the second
    // boundary. Up from the code above the initial: accepted and two
    // boundaries.
    let run = searched(100, &[0, 1, 2, 0, 1, 0, 2, 2], 3);
    let outcome = run.result.expect("done");
    let mut candidates = run.programmed();
    let last = candidates.pop();
    assert_eq!(candidates, [100, 99, 98, 97, 96, 101, 102, 103]);
    assert_eq!(outcome.initial_cap, 100);
    assert_eq!(outcome.accepted_cap_samples, 3);
    assert_eq!(outcome.final_cap, (100 + 97 + 101) / 3);
    // The final code is programmed last.
    assert_eq!(last, Some(outcome.final_cap));
    assert!(outcome.lock_observed);
    assert_eq!(run.record, PhyRecord::CLEAN);
}

#[test]
fn a_search_with_none_accepted_runs_both_directions_to_their_bound_and_keeps_the_initial_code() {
    // Neither accepted nor a boundary.
    let run = searched(100, &[], 3);
    let outcome = run.result.expect("done");
    let candidates = run.programmed();
    let per_direction = usize::from(CAP_SEARCH_SAMPLES_PER_DIRECTION);
    assert_eq!(candidates.len(), 2 * per_direction + 1);
    assert_eq!(candidates.first(), Some(&100));
    assert_eq!(candidates.get(per_direction), Some(&101));
    assert_eq!(outcome.accepted_cap_samples, 0);
    assert_eq!(outcome.final_cap, 100);
    assert_eq!(candidates.last(), Some(&100));
}

/// The upward search runs past 0x1ff as the vendor's: its candidates are
/// the vendor's sixteen-bit requests, each programmed as its low nine bits
/// (0x200 as 0), and the selection is the vendor's average of the requests.
/// No write sets a bit of the byte beside the ninth (the vendor also sets
/// bit 7, `RFPLL_INITIAL_CONFIGURATION_HIGH`, above 0x1ff; we do not).
#[test]
fn the_upward_search_runs_past_511_programming_nine_bits_and_keeps_the_neighbouring_bits() {
    use analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH;
    // Down: thirty of another status; up: every one accepted.
    let statuses: &'static [u8] = &[3; 30];
    let run = searched(0x1f0, statuses, 0);
    let outcome = run.result.expect("done");
    let per_direction = u16::from(CAP_SEARCH_SAMPLES_PER_DIRECTION);
    let up: Vec<u16> = run
        .programmed()
        .into_iter()
        .skip(usize::from(per_direction))
        .collect();
    let (final_code, up) = up.split_last().expect("the final code");
    let requests = 0x1f1..0x1f1 + per_direction;
    assert_eq!(
        up,
        requests
            .clone()
            .map(|request| request & 0x1ff)
            .collect::<Vec<_>>()
    );
    assert_eq!(up.get(14..16), Some(&[0x1ff, 0][..]));
    assert_eq!(u16::from(outcome.accepted_cap_samples), per_direction);
    // The vendor's selection: the requests' sum over their count, 15 345 / 30.
    assert_eq!(outcome.final_cap, requests.sum::<u16>() / per_direction);
    assert_eq!(outcome.final_cap, 0x1ff);
    assert_eq!(*final_code, 0x1ff);
    // Each ninth-bit write after a low byte's changes that bit alone in the
    // byte it read: the register holds what was last written to it (zero
    // before).
    let bit = CAPACITOR_HIGH.place(1).expect("one bit").apply(0);
    let mut held = 0;
    let mut after_low = false;
    let mut checked = 0;
    for command in run.commands() {
        let Some(byte) = written(command) else {
            continue;
        };
        if command.address == analog_i2c::rfpll::capacitor_low::ADDRESS {
            after_low = true;
        } else if command.address == CAPACITOR_HIGH.address() {
            if after_low {
                assert_eq!(byte & !bit, held & !bit, "{byte:#x}");
                checked += 1;
            }
            held = byte;
            after_low = false;
        } else {
            // Another register: not the capacitor's.
        }
    }
    assert_eq!(checked, run.programmed().len());
}

/// Every sample accepted from an initial code of 2: the vendor sums its
/// sixteen-bit requests, those below zero wrapped (programmed as zero), and
/// selects 150 / 60.
#[test]
fn the_search_averages_the_vendor_s_wrapped_requests_where_a_candidate_falls_below_zero() {
    let run = searched(2, &[], 0);
    let outcome = run.result.expect("done");
    let candidates = run.programmed();
    let per_direction = u16::from(CAP_SEARCH_SAMPLES_PER_DIRECTION);
    // Down: 2, 1, 0, then candidates below zero programmed as zero.
    assert_eq!(candidates.get(..4), Some(&[2, 1, 0, 0][..]));
    let down = (0..per_direction).fold(0_u16, |sum, k| sum.wrapping_add(2_u16.wrapping_sub(k)));
    let up: u16 = (3..3 + per_direction).sum();
    assert_eq!(
        outcome.accepted_cap_samples,
        2 * CAP_SEARCH_SAMPLES_PER_DIRECTION
    );
    assert_eq!(down.wrapping_add(up), 150);
    assert_eq!(outcome.final_cap, 2);
    assert_eq!(candidates.last(), Some(&2));
}

/// Two requests below zero accepted (-1 and -2) and nothing else: the
/// vendor's selection is 0xfffd / 2 = 0x7ffe, which the vendor programs as
/// 0x1fe with bit 7 of the byte beside; we program its nine bits, 0x1fe.
#[test]
fn a_selection_above_511_programs_its_nine_bits() {
    // Down from 0: 0 another status, -1 and -2 accepted, two boundaries;
    // up: thirty of another status.
    let statuses: &'static [u8] = &[
        3, 0, 0, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
        3, 3, 3, 3, 3,
    ];
    let run = searched(0, statuses, 3);
    let outcome = run.result.expect("done");
    assert_eq!(outcome.accepted_cap_samples, 2);
    assert_eq!(outcome.final_cap, 0x7ffe);
    assert_eq!(run.programmed().last(), Some(&0x1fe));
}

/// A selection of 0x8000 or more is negative as the vendor's signed
/// request: programmed as zero.
#[test]
fn a_selection_negative_as_a_request_programs_zero() {
    // Down from 0: -1 accepted alone, then two boundaries; up: none.
    let statuses: &'static [u8] = &[
        3, 0, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
        3, 3, 3, 3,
    ];
    let run = searched(0, statuses, 3);
    let outcome = run.result.expect("done");
    assert_eq!(outcome.accepted_cap_samples, 1);
    assert_eq!(outcome.final_cap, 0xffff);
    assert_eq!(run.programmed().last(), Some(&0));
}

#[test]
fn the_direct_frequency_stops_at_each_command_and_records_it() {
    let whole = direct(Synthesizer::SHORT.models(AT_ONCE));
    assert!(whole.result.is_ok());
    // The question is the n-th command: the script names it by its ordinal.
    for command in 0..whole.analog().commands() {
        let run = direct(Synthesizer::SHORT.models(HostScript::StuckFrom(command)));
        assert_eq!(run.result, Err(PhyFault), "{command}");
        assert_eq!(run.analog().commands(), command + 1, "{command}");
        assert_eq!(run.analog().busy_at_last_read(), Some(true), "{command}");
        assert!(
            matches!(
                run.record.last().map(|last| (last.site, last.transaction)),
                Some((SITE, Transaction::AnalogBus(_)))
            ),
            "{command}"
        );
    }
}

#[test]
fn the_direct_frequency_s_bound_is_its_longest_run_with_each_wait_at_its_longest() {
    let run = direct(LONGEST.models(AT_ONCE));
    assert!(run.result.is_ok());
    assert_eq!(
        longest_waits(&run.accesses(), 1),
        SET_FREQUENCY_BOUND.as_micros()
    );
}

#[test]
fn the_table_frequency_s_bound_is_its_switch_s_settles_and_one_between_each_two_samples() {
    // `phy_set_chan_freq_sw_start`'s 1 µs and 10 µs, then 1 µs between each
    // two of the poll's 10 000 samples (our count): written apart from the
    // bound's formula.
    assert_eq!(SET_TABLE_FREQUENCY_BOUND.as_micros(), 1 + 10 + 9_999);
    assert_eq!(FREQUENCY_READY.samples(), 10_000);
}

#[test]
fn the_lock_is_read_a_hundred_times_at_most() {
    // SOURCE: rev0 ROM `phy_wait_rfpll_cal_end`: 100 reads, each after its 20 µs.
    assert_eq!(LOCK_POLL.samples(), 100);
}

#[test]
fn the_direct_frequency_waits_at_most_its_bound() {
    // The longest runs: the lock never seen, both directions to their
    // bound, over every host answer. Each wait of the bus has its own
    // settle: a run ends done, or at the command whose wait a host busy past
    // its limit ran out, with its record.
    let waits =
        u64::from(LOCK_POLL.samples()) + 2 * u64::from(CAP_SEARCH_SAMPLES_PER_DIRECTION) + 1;
    let mut done = 0;
    for idle in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = direct(LONGEST.models(HostScript::Idle(idle)));
        // Each settle and each wait past its limit by its last sample.
        let commands = run.analog().commands() as u64;
        let commands = commands * crate::analog::i2c::COMMAND_WAITS;
        assert!(
            u64::from(run.micros)
                <= SET_FREQUENCY_BOUND.as_micros() + (waits + commands) * SAMPLE_PAST,
            "{idle:?}: {} µs",
            run.micros
        );
        match run.result {
            Ok(_) => done += 1,
            Err(fault) => {
                assert_eq!(fault, PhyFault, "{idle:?}");
                assert!(
                    matches!(
                        run.record.last().map(|last| (last.site, last.transaction)),
                        Some((SITE, Transaction::AnalogBus(_)))
                    ),
                    "{idle:?}"
                );
            }
        }
    }
    assert!(done > 1);
    // A host that never answers within a wait runs the first one out.
    let out = direct(
        Synthesizer::SHORT.models(HostScript::Idle(HostIdle::AfterEachCommand(PAST_LAST_READ))),
    );
    assert_eq!(out.result, Err(PhyFault));
}

/// What a table run ended in: its result, its record, the microseconds its
/// counter moved, and its accesses.
fn table(
    frequency: TableFrequency,
    ready: FrequencyReadiness,
) -> (Result<(), PhyFault>, PhyRecord, u32, Vec<Access>) {
    let mut log = JournalLog::new(ready_as(idle(), ready));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = &log;
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(&log, memories, |hardware| {
        set_table_frequency::<_>(
            counter,
            hardware,
            frequency,
            &mut record,
            WaitSite::RxGainFrequency,
        )
    })
    .expect("each memory holds its block's window");
    (result, record, counter.time().now(), log.accesses())
}

#[test]
fn the_table_frequency_polls_its_ready_samples_and_records_a_frequency_not_ready() {
    let samples = FREQUENCY_READY.samples();
    for (ready, done) in [
        (FrequencyReadiness::After(0), true),
        (FrequencyReadiness::After(3), true),
        (FrequencyReadiness::After(samples - 1), true),
        (FrequencyReadiness::After(samples), false),
        (FrequencyReadiness::Never, false),
    ] {
        let (result, record, micros, accesses) = table(table_frequency!(6), ready);
        if done {
            assert_eq!((result, record), (Ok(()), PhyRecord::CLEAN), "{ready:?}");
        } else {
            assert_eq!(result, Err(PhyFault), "{ready:?}");
            assert_eq!(
                record.last().map(|last| (last.site, last.transaction)),
                Some((WaitSite::RxGainFrequency, Transaction::FrequencyReady)),
                "{ready:?}"
            );
        }
        // The table's switch runs no analog command.
        assert!(bus_commands(&accesses).is_empty(), "{ready:?}");
        // The switch's two settles and a settle between each two samples,
        // each past its limit by its last sample.
        assert!(
            u64::from(micros)
                <= SET_TABLE_FREQUENCY_BOUND.as_micros() + u64::from(samples) * SAMPLE_PAST + 1,
            "{ready:?}: {micros} µs"
        );
    }
    // A frequency not ready leaves the NRX unset: fewer accesses than done.
    let done = table(table_frequency!(6), FrequencyReadiness::After(samples - 1)).3;
    let not = table(table_frequency!(6), FrequencyReadiness::After(samples)).3;
    assert!(done.len() > not.len());
}

/// The last access of a table run, or of the HAL's NRX write for `mhz`
/// alone, on a baseband whose initialization set the NRX's shift.
fn nrx_write(mhz: Option<u32>) -> Access {
    use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::{
        configure_nrx_frequency, initialize_nrx_baseband,
    };
    let mut log = JournalLog::new(ready_as(idle(), FrequencyReadiness::After(0)));
    let memories = RadioMemories::new(&mut log, 0);
    let counter = &log;
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(&log, memories, |hardware| {
        initialize_nrx_baseband(hardware);
        match mhz {
            None => set_table_frequency::<_>(
                counter,
                hardware,
                table_frequency!(6),
                &mut record,
                WaitSite::RxGainFrequency,
            ),
            Some(mhz) => {
                configure_nrx_frequency(hardware, mhz);
                Ok(())
            }
        }
    })
    .expect("each memory holds its block's window");
    assert_eq!(result, Ok(()));
    log.accesses()
        .last()
        .cloned()
        .expect("the NRX is written last")
}

#[test]
fn a_table_frequency_sets_the_nrx_to_its_own_mhz() {
    let mhz = u32::from(table_frequency!(6).mhz());
    assert_eq!(nrx_write(None), nrx_write(Some(mhz)));
    // The next frequency's NRX word differs: the test tells them apart.
    assert_ne!(nrx_write(None), nrx_write(Some(mhz + 1)));
}

#[test]
fn the_ready_poll_settles_a_microsecond_between_each_two_samples_and_none_before_the_first() {
    // On a counter a microsecond a sample each settle ends a sample past
    // its limit: the switch's 1 µs and 10 µs, then 1 µs a busy sample.
    let at_once = u64::from(table(table_frequency!(6), FrequencyReadiness::After(0)).2);
    assert_eq!(at_once, 1 + 10 + 2 * SAMPLE_PAST);
    for busy in [1, 5, 40] {
        let micros = u64::from(table(table_frequency!(6), FrequencyReadiness::After(busy)).2);
        assert_eq!(
            micros - at_once,
            u64::from(busy) * (1 + SAMPLE_PAST),
            "{busy}"
        );
    }
}

/// The accesses of a done table run, or a done direct run.
macro_rules! done_with {
    (table) => {
        done_with!(@whole table)
    };
    (direct) => {
        done_with!(@whole direct)
    };
    (@whole $($run:tt)*) => {{
        let mut log = JournalLog::new(ready_as(Synthesizer::SHORT.models(AT_ONCE), FrequencyReadiness::After(0)));
        let memories = RadioMemories::new(&mut log, 0);
        let counter = &log;
        let mut record = PhyRecord::CLEAN;
        let done = with_sensed_hardware(&log, memories, |hardware| {
            done_with!(@run counter, hardware, &mut record, $($run)*)
        })
        .expect("each memory holds its block's window");
        assert!(done);
        log.accesses()
    }};
    (@run $counter:expr, $hardware:expr, $record:expr, table) => {
        set_table_frequency(
            $counter,
            $hardware,
            table_frequency!(6),
            $record,
            WaitSite::RxGainFrequency,
        )
        .is_ok()
    };
    (@run $counter:expr, $hardware:expr, $record:expr, direct) => {
        set_frequency($counter, $hardware, REQUEST, $record, SITE).is_ok()
    };
}

#[test]
fn the_table_and_the_direct_run_end_with_their_settles_spun() {
    // The table's longest settle is 10 µs, the direct run's 20 µs: both are
    // spun (each a `SettleLimit`, which holds no longer one), and each run ends.
    let table = done_with!(table);
    assert!(!table.is_empty());
    let direct = done_with!(direct);
    assert!(!direct.is_empty());
}

#[test]
fn a_channel_and_its_mhz_select_the_same_table_frequency() {
    for (channel, mhz) in [(1, 2_412), (6, 2_437), (13, 2_472), (14, 2_484)] {
        let by_channel = TableFrequency::new(channel).expect("a channel of the table");
        let by_mhz = TableFrequency::new(mhz).expect("a frequency of the table");
        assert_eq!(by_channel, by_mhz);
        assert_eq!(by_mhz.mhz(), mhz);
        assert_eq!(
            table(by_channel, FrequencyReadiness::After(0)).3,
            table(by_mhz, FrequencyReadiness::After(0)).3
        );
    }
}

#[test]
fn a_table_frequency_is_one_of_the_table_s_eighty_five() {
    assert_eq!(
        TableFrequency::new(2_400).map(TableFrequency::mhz),
        Some(2_400)
    );
    assert_eq!(
        TableFrequency::new(2_484).map(TableFrequency::mhz),
        Some(2_484)
    );
    assert_eq!(TableFrequency::new(2_399), None);
    assert_eq!(TableFrequency::new(2_485), None);
    assert_eq!(TableFrequency::new(5_180), None);
}

type JournalHardware<'h, 'a, S> = oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
    'h,
    oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<
        'a,
        Devices<S>,
        oer_portable_machine_model::Unmarked,
    >,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// The vendor's direct run of [`REQUEST`] over [`Synthesizer::SHORT`]'s
/// bytes, as the HAL's operations with literal bytes and the vendor's
/// delays: the SDM image of 0x985 at the 40 MHz crystal is
/// `[0x05, 0xbb, 0x3b, 0x31]`; the lock is seen at its first read; the
/// calibrated capacitor is 0x1fe; the search samples 0x1fe and 0x1fd down
/// (two boundaries), 0x1ff up (the next is past nine bits), and programs
/// 0x1fe, the initial code, none being accepted.
///
/// SOURCE: the pinned archive's `phy_set_rf_freq_offset_new` over rev0 ROM
/// `phy_rfpll_set_freq` (the search's enable cleared, the initial
/// configuration's high bit set and its low field 0x3f),
/// `phy_write_rfpll_sdm` (the update off, the most significant, upper and
/// lower middle bytes, the low field, the update on), `phy_restart_cal`
/// (the restart's high bit cleared, its low bit cleared then set, its high
/// bit set), `phy_wait_rfpll_cal_end` (20 µs before each lock read),
/// `phy_read_pll_cap` (the low byte, then the ninth bit from the lock's
/// byte) and `phy_rfpll_cap_init_cal_new` (the search's enable set; each
/// candidate's low byte and ninth bit, 5 µs, its status; the final code,
/// 5 µs).
fn vendor_direct<S: AnalogSpace>(
    counter: &crate::journal_runs::RunCounter<'_, Devices<S>>,
    hardware: &mut JournalHardware<'_, '_, S>,
) {
    vendor_direct_frequency(counter, hardware, [0x31, 0x3b, 0xbb, 0x05]);
}

/// The answers' blocks over a journal.
pub(crate) type JournalOver<'h, 'a, A> =
    oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
        'h,
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<
            'a,
            A,
            oer_portable_machine_model::Unmarked,
        >,
        oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
    >;

/// [`vendor_direct`]'s order, the SDM's four values as `sdm` gives them
/// (its most significant, upper and lower middle bytes and its low
/// field), over the analog bytes of [`Synthesizer::SHORT`].
pub(crate) fn vendor_direct_frequency<A: oer_portable_machine_model::Answers>(
    counter: &crate::journal_runs::RunCounter<'_, A>,
    hardware: &mut JournalOver<'_, '_, A>,
    sdm: [u8; 4],
) {
    use crate::journal_runs::{poll, settle};
    use analog_i2c::{
        rfpll::{
            calibrated_capacitor_low,
            capacitor_high::{
                CAPACITOR_HIGH, INITIAL_CONFIGURATION_HIGH, INITIAL_CONFIGURATION_LOW,
            },
            capacitor_low,
            capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
            capacitor_search_status::CAPACITOR_SEARCH_STATUS,
            lock_status::{CALIBRATED_CAPACITOR_HIGH, LOCK_STATUS},
            restart_high::{RESTART_HIGH, RESTART_LOW},
        },
        sdm::{
            low::LOW, lower_middle_byte, most_significant_byte, update_enable::UPDATE_ENABLE,
            upper_middle_byte,
        },
    };
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
    let field = |hardware: &mut JournalOver<'_, '_, A>, written: analog_i2c::Field, value| {
        analog_bus::write_field(
            analog_master(hardware),
            routed_field(written)
                .expect("a host serves the block")
                .place(value)
                .expect("within the field"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    let byte = |hardware: &mut JournalOver<'_, '_, A>, address, value| {
        analog_bus::write_byte(
            analog_master(hardware),
            routed(address).expect("a host serves the block"),
            value,
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    let read = |hardware: &mut JournalOver<'_, '_, A>, read| {
        let _byte = analog_bus::read_field(
            analog_master(hardware),
            routed_field(read).expect("a host serves the block"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    counter.label("phy_rfpll_set_freq: the initial writes");
    field(hardware, CAPACITOR_SEARCH_ENABLE, 0);
    field(hardware, INITIAL_CONFIGURATION_HIGH, 1);
    field(hardware, INITIAL_CONFIGURATION_LOW, 0x3f);
    counter.label("phy_write_rfpll_sdm");
    field(hardware, UPDATE_ENABLE, 0);
    let [most, upper, lower, low] = sdm;
    byte(hardware, most_significant_byte::ADDRESS, most);
    byte(hardware, upper_middle_byte::ADDRESS, upper);
    byte(hardware, lower_middle_byte::ADDRESS, lower);
    field(hardware, LOW, low);
    field(hardware, UPDATE_ENABLE, 1);
    counter.label("phy_restart_cal");
    field(hardware, RESTART_HIGH, 0);
    field(hardware, RESTART_LOW, 0);
    field(hardware, RESTART_LOW, 1);
    field(hardware, RESTART_HIGH, 1);
    counter.label("phy_wait_rfpll_cal_end: 20 µs, the lock read");
    settle(counter, 20);
    read(hardware, LOCK_STATUS);
    counter.label("phy_read_pll_cap: the low byte, then the ninth bit");
    let _low = analog_bus::read_byte(
        analog_master(hardware),
        routed(calibrated_capacitor_low::ADDRESS).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    read(hardware, CALIBRATED_CAPACITOR_HIGH);
    counter.label("phy_rfpll_cap_init_cal_new: the search");
    field(hardware, CAPACITOR_SEARCH_ENABLE, 1);
    for candidate in short_candidates() {
        let [low, high] = candidate.to_le_bytes();
        byte(hardware, capacitor_low::ADDRESS, low);
        field(hardware, CAPACITOR_HIGH, high & 1);
        settle(counter, 5);
        read(hardware, CAPACITOR_SEARCH_STATUS);
    }
    counter.label("phy_rfpll_cap_init_cal_new: the final code");
    byte(hardware, capacitor_low::ADDRESS, 0xfe);
    field(hardware, CAPACITOR_HIGH, 1);
    settle(counter, 5);
}

#[test]
fn the_direct_frequency_s_order_is_the_vendor_s() {
    use crate::journal_runs::RunCounter;
    use oer_portable_machine_model::compare_runs_by;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
    fn journalled<S: AnalogSpace>(
        log: &mut JournalLog<Devices<S>>,
        body: impl FnOnce(&RunCounter<'_, Devices<S>>, &mut JournalHardware<'_, '_, S>),
    ) {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let counter = RunCounter::new(log);
        with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
            .expect("each memory holds its block's window");
    }
    let difference = compare_runs_by(
        || Synthesizer::SHORT.models(AT_ONCE),
        bus_view,
        |log| {
            journalled(log, |counter, hardware| {
                // The outcome is the other tests' subject; here the order.
                let mut record = PhyRecord::CLEAN;
                let _outcome = set_frequency::<_>(counter, hardware, REQUEST, &mut record, SITE);
            })
        },
        |log| journalled(log, vendor_direct),
    );
    assert_eq!(difference, None);
}

/// `phy_rfpll_cap_init_cal_track` written out as the bus's operations over
/// the analog bytes of [`Synthesizer::SHORT`] (SOURCE: libphy, Blobray
/// `function-records`, pin `esp32s31/libphy`): `phy_read_pll_cap` (the
/// low byte, then the ninth bit from the lock's byte), the search's
/// enable, each candidate's low byte and ninth bit, 5 µs, its status; the
/// final code, and no settle after it.
fn vendor_track<A: oer_portable_machine_model::Answers>(
    counter: &crate::journal_runs::RunCounter<'_, A>,
    hardware: &mut JournalOver<'_, '_, A>,
) {
    use crate::journal_runs::{poll, settle};
    use analog_i2c::rfpll::{
        calibrated_capacitor_low, capacitor_high::CAPACITOR_HIGH, capacitor_low,
        capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
        capacitor_search_status::CAPACITOR_SEARCH_STATUS, lock_status::CALIBRATED_CAPACITOR_HIGH,
    };
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
    let field = |hardware: &mut JournalOver<'_, '_, A>, written: analog_i2c::Field, value| {
        analog_bus::write_field(
            analog_master(hardware),
            routed_field(written)
                .expect("a host serves the block")
                .place(value)
                .expect("within the field"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    let read = |hardware: &mut JournalOver<'_, '_, A>, read| {
        let _byte = analog_bus::read_field(
            analog_master(hardware),
            routed_field(read).expect("a host serves the block"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    let low = |hardware: &mut JournalOver<'_, '_, A>, value| {
        analog_bus::write_byte(
            analog_master(hardware),
            routed(capacitor_low::ADDRESS).expect("a host serves the block"),
            value,
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    };
    counter.label("phy_read_pll_cap: the low byte, then the ninth bit");
    let _low = analog_bus::read_byte(
        analog_master(hardware),
        routed(calibrated_capacitor_low::ADDRESS).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    read(hardware, CALIBRATED_CAPACITOR_HIGH);
    counter.label("phy_rfpll_cap_init_cal_track: the search");
    field(hardware, CAPACITOR_SEARCH_ENABLE, 1);
    for candidate in short_candidates() {
        let [candidate_low, high] = candidate.to_le_bytes();
        low(hardware, candidate_low);
        field(hardware, CAPACITOR_HIGH, high & 1);
        settle(counter, 5);
        read(hardware, CAPACITOR_SEARCH_STATUS);
    }
    counter.label("phy_rfpll_cap_init_cal_track: the final code, no settle");
    low(hardware, 0xfe);
    field(hardware, CAPACITOR_HIGH, 1);
}

/// The tracking's search is the vendor's order: the direct search's
/// without the lock's poll before it and without the settle after its
/// final code.
#[test]
fn the_tracking_search_s_order_is_the_vendor_s() {
    use crate::journal_runs::RunCounter;
    use oer_portable_machine_model::compare_runs_by;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
    type Short = Devices<CountedSpace<fn(Address, u32) -> Option<u8>>>;
    type Log = JournalLog<Short>;
    fn short(address: Address, earlier: u32) -> Option<u8> {
        Synthesizer::SHORT.byte(address, earlier)
    }
    fn make() -> Short {
        models(
            AT_ONCE,
            CountedSpace::new(short as fn(Address, u32) -> Option<u8>),
        )
    }
    let searched = Cell::new(None);
    let difference = compare_runs_by(
        make,
        bus_view,
        |log: &mut Log| {
            let memories = RadioMemories::new(log, 0);
            let log = &*log;
            let counter = RunCounter::new(log);
            let mut record = PhyRecord::CLEAN;
            let search = with_sensed_hardware(log, memories, |hardware| {
                track_cap::<_>(&counter, hardware, &mut record, SITE)
            })
            .expect("each memory holds its block's window");
            searched.set(Some((search, record)));
        },
        |log: &mut Log| {
            let memories = RadioMemories::new(log, 0);
            let log = &*log;
            let counter = RunCounter::new(log);
            with_sensed_hardware(log, memories, |hardware| vendor_track(&counter, hardware))
                .expect("each memory holds its block's window");
        },
    );
    assert_eq!(difference, None);
    let Some((Ok(search), record)) = searched.take() else {
        panic!("the search ended done")
    };
    assert_eq!(record, PhyRecord::CLEAN);
    assert_eq!(search.initial_cap, 0x1fe);
    assert_eq!(search.selected_cap, 0x1fe);
    assert_eq!(search.accepted_samples, 0);
    assert_eq!(search.delta(), 0);
}

/// The tracking's search averages the codes it accepted, as the direct
/// one: down from the initial code and up from the one above it, the
/// selected code programmed last; its delta is the selected code's
/// distance from the initial one.
#[test]
fn the_tracking_search_selects_the_mean_of_the_accepted() {
    let mut log = JournalLog::new(
        Synthesizer {
            lock: Lock::SeenAt(0),
            calibrated: 100,
            statuses: &[0, 1, 2, 0, 1, 0, 2, 2],
            then: 3,
        }
        .models(AT_ONCE),
    );
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let search = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            track_cap::<_>(&log, hardware, &mut record, SITE)
        })
        .expect("each memory holds its block's window")
    }
    .expect("done");
    let mut codes = programmed(&bus_commands(&log.accesses()));
    assert_eq!(codes.pop(), Some(search.selected_cap));
    assert_eq!(codes, [100, 99, 98, 97, 96, 101, 102, 103]);
    assert_eq!(search.initial_cap, 100);
    assert_eq!(search.accepted_samples, 3);
    assert_eq!(search.selected_cap, (100 + 97 + 101) / 3);
    assert_eq!(search.delta(), -1);
    // No lock read: the tracking's search reads the lock's byte once, for
    // the initial code's ninth bit.
    assert_eq!(status_byte_reads(&bus_commands(&log.accesses())), 1);
}

/// A bus wait that runs out in the tracking's search ends it with the
/// bus's fault, its byte and the site given in the record.
#[test]
fn a_tracking_search_that_runs_out_is_recorded_at_its_site() {
    let mut log = JournalLog::new(Synthesizer::SHORT.models(HostScript::StuckFrom(0)));
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let search = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            track_cap::<_>(&log, hardware, &mut record, WaitSite::TrackingRfpll)
        })
        .expect("each memory holds its block's window")
    };
    assert_eq!(search, Err(PhyFault));
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::TrackingRfpll, crate::record::Cause::AnalogBus))
    );
}
