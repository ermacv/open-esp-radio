//! Hardware wait reasons and the PHY's waits on the image's monotonic time.
//!
//! A PHY wait is either a short minimum settle, which completes inside the
//! exclusive hardware transaction, spun ([`short_settle`]), or a wait on
//! the caller's [`oer_portable_time_contracts_clock::Timer`]: scheduling backoff, long settles and
//! readiness retries. [`delay`] chooses between them.

use core::future::Future;

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;

pub(crate) mod poll;

#[cfg(test)]
pub(crate) mod test_clock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// A wait before the next completion or readiness observation.
    /// A completion predicate alone does not require a delay before sampling.
    Completion,
    /// Minimum settling interval after a hardware state change.
    Settle,
}

/// The longest settle that is spun where it is asked: a settle of up to
/// this many microseconds is part of its hardware transaction and arms no
/// timer; a longer one, and every completion, waits on the timer.
///
/// SOURCE: `oer_portable_time_contracts_settle::SettleLimit::MAX`, the 20 µs a settle may
/// spin (CLAUDE.md, Execution: "a settle of up to 20 µs").
pub const SPUN_SETTLE_MICROS: u32 = {
    let micros = SettleLimit::MAX.as_micros();
    if micros > u32::MAX as u64 {
        panic!("a spun settle's length fits a u32");
    }
    oer_portable_values_bounded::bits::U32::<32>::field_u64::<0>(micros).get()
};

/// A short settle of `limit`, spun on `counter`: the vendor's blocking
/// `ets_delay_us` inside one admitted hardware transaction.
pub fn short_settle<K: SettleCounter + ?Sized>(counter: &K, limit: SettleLimit) {
    oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
        limit, counter,
    ));
}

/// What a counted wait was, by how it ran.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waited {
    /// A [`Kind::Settle`] short enough to complete synchronously: spun.
    SettleSpun,
    /// A [`Kind::Settle`] longer than a short settle: on the timer.
    SettleTimed,
    /// A [`Kind::Completion`] wait on the timer.
    Completion,
}

/// A read of readiness the PHY makes with no wait before it, by what it
/// reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Polled {
    /// The DC/IQ estimator's ready word.
    DcIqReadiness,
    /// A tone conversion's SAR ready word (`PollReady`).
    ToneSarReady,
    /// The power detector's SAR ready word in a reference measurement.
    PwdetReady,
    /// The TX DC comparators' ready bit.
    TxDcReady,
    /// The frequency control's ready word after a table frequency's switch
    /// (`phy_wait_freq_set_busy`): its samples.
    FrequencyReady,
    /// The RFPLL calibration's lock status (`phy_wait_rfpll_cal_end`): its
    /// reads, each after its settle.
    RfpllLock,
    /// One wait of an analog-bus command: before its start, or for its
    /// completion.
    BusCommand,
    /// A PBUS force test's wait.
    PbusForceTest,
    /// The SDM's stable value after the analog supply opens
    /// (`phy_wait_i2c_sdm_stable`): its samples, each a bus read.
    SdmStable,
    /// The charge pump calibration's lock status (`phy_rfpll_chgp_cal`): its
    /// reads, each after its settle.
    ChargePumpLock,
}

/// Whether a poll saw its hardware report ready before it ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seen {
    /// The hardware reported ready.
    Ready,
    /// The poll ended without the report.
    NotReady,
}

impl Seen {
    /// A poll's result: ready where it holds a value.
    pub(crate) const fn of<T, E>(result: &Result<T, E>) -> Self {
        match result {
            Ok(_) => Self::Ready,
            Err(_) => Self::NotReady,
        }
    }
}

/// Where a timer's waits are counted: each wait's kind, the time it asked
/// and the time it took, both in microseconds; and each poll of readiness
/// made with no wait: its kind, how many reads it made, whether it ended
/// ready, and the time it took.
pub trait WaitTally {
    /// Whether this tally counts: one that does not reads no clock.
    const COUNTS: bool;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64);
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken_micros: u64);
    /// A poll begins: its first read follows, and whatever was waited
    /// before it is no part of it. Only a tally that places a poll's start
    /// (a journal's) does anything here.
    fn poll_began(&self) {}
    /// A procedure whose departure from the vendor is of the kind "same
    /// result" begins or ends ([`Span`]): between its two edges a
    /// comparison with the vendor's run compares the result, not the
    /// accesses. Only a tally that marks a journal does anything here.
    fn span(&self, _span: Span, _edge: Edge) {}
    /// Here ours departs from the vendor's operations ([`Departure`]): a
    /// comparison with the vendor's run admits the accesses the variant
    /// names at this place, and nothing else. Only a tally that marks a
    /// journal does anything here.
    fn departed(&self, _departure: Departure) {}
}

/// A procedure that departs from the vendor's order but not from its
/// result: the kind "same result" of the departures. Each names the
/// vendor's function whose place it takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Span {
    /// The TX DC search through the power detector,
    /// `crate::tx::dc_power_detector::tx_dc_pwdet_search`, in the place of
    /// the vendor's `phy_txdc_cal_pwdet_new`. SOURCE: tasks/657 and the
    /// stand record of tasks/653 (oer-notes
    /// `research/653-dense-scan-2026-12-12.md`): the leakage left by the
    /// vendor's code and by a parabola's is the same within the noise.
    TxDcPowerDetector,
}

/// A departure of ours from the vendor's operations, accepted by the
/// owner: at the place marked, the vendor makes accesses ours does not
/// make, ours makes accesses in their place, or both. Each variant names
/// the vendor's function (or the procedure it is made in), the stand record
/// that shows the hardware with ours, and the owner's word; its
/// [`Departure::accesses`] say what a comparison with the vendor's run
/// admits there. Our code says where with [`WaitTally::departed`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Departure {
    /// The read of the RX DCO's control word (`fe+0x434`) that the
    /// vendor's `phy_set_rx_gain_table` makes to write the word back after
    /// its calibration; ours writes back the value every calibration
    /// leaves, without reading it first.
    ///
    /// SOURCE: the stand record HW_S31_RX_DCO_CONTROL_ZERO_20261203 (the
    /// field is 0 at every point a stand run read it, a calibration's own
    /// included); the owner's word: `CLAUDE.md`, "Set up, take down" (a
    /// stop keeps nothing a set-up read in order to write it back), and
    /// oer-notes `tasks/648` ("no as found"); the comparison that shows the
    /// read: `cargo vendor-run track-calibration-forced`.
    RxDcoControlSavedByRxGainTable,
    /// The same read, made by the vendor's
    /// `phy_pbus_rx_dco_cal_1step_new` before each of its searches.
    ///
    /// SOURCE: as [`Self::RxDcoControlSavedByRxGainTable`].
    RxDcoControlSavedByDcoStep,
    /// The same read, made by the vendor's `phy_xtal_duty_cal` at its
    /// entry, to write the field's bits back at its end; ours writes the
    /// known value (`oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco`'s
    /// `CONTROL_LEFT`). The PHY line's reading: oer-notes
    /// `research/671-access-blocks-2026-12-13.md`, family 6.
    ///
    /// SOURCE: as [`Self::RxDcoControlSavedByRxGainTable`].
    RxDcoControlSavedByCrystalDuty,
}

/// The accesses a comparison admits at a [`Departure`]'s place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admits {
    /// The vendor's function, or the procedure, its accesses are made in.
    pub vendor_function: &'static str,
    /// The kinds of the vendor's accesses.
    pub vendor_kinds: Kinds,
    /// The vendor's accesses, at most.
    pub vendor_at_most: u8,
    /// Our accesses in their place, at most.
    pub ours_at_most: u8,
    /// Our accesses between the mark and that place.
    pub ours_before: u8,
}

/// The kinds of access a [`Departure`] admits of the vendor's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kinds {
    Reads,
    ReadsAndWrites,
}

impl Departure {
    /// What a comparison admits at the departure's place: the accesses of
    /// the operations named, each a bus transaction or a word's access.
    pub const fn accesses(self) -> Admits {
        let (vendor_function, vendor_kinds, vendor_at_most, ours_at_most, ours_before) = match self
        {
            // One read of the word, before ours reads it.
            Self::RxDcoControlSavedByRxGainTable => {
                ("phy_set_rx_gain_table", Kinds::Reads, 1, 0, 0)
            }
            Self::RxDcoControlSavedByDcoStep => {
                ("phy_pbus_rx_dco_cal_1step_new", Kinds::Reads, 1, 0, 0)
            }
            Self::RxDcoControlSavedByCrystalDuty => ("phy_xtal_duty_cal", Kinds::Reads, 1, 0, 0),
        };
        Admits {
            vendor_function,
            vendor_kinds,
            vendor_at_most,
            ours_at_most,
            ours_before,
        }
    }
}

/// An edge of a [`Span`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edge {
    /// Its first access follows.
    Began,
    /// Its last access is made; it answers next, with a result or a fault.
    Ended,
}

/// A tally that counts nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Uncounted;

/// Make one poll of readiness with no wait before it, and tell `timer`'s
/// tally of it: the reads and readiness `seen` finds in its result, and
/// the time it took. A poll whose result `seen` does not name is not
/// counted; a tally that does not count reads no clock.
pub fn polled<T, R>(
    timer: &T,
    kind: Polled,
    poll: impl FnOnce() -> R,
    seen: impl FnOnce(&R) -> Option<(u32, Seen)>,
) -> R
where
    T: oer_portable_time_contracts_clock::Clock + WaitTally + ?Sized,
{
    if !T::COUNTS {
        return poll();
    }
    let start = timer.now();
    let result = poll();
    if let Some((reads, ready)) = seen(&result) {
        let taken = timer.now().saturating_duration_since(start).as_micros();
        timer.polled(kind, reads, ready, taken);
    }
    result
}

impl WaitTally for Uncounted {
    const COUNTS: bool = false;
    fn waited(&self, _kind: Waited, _asked_micros: u64, _taken_micros: u64) {}
    fn polled(&self, _kind: Polled, _reads: u32, _ready: Seen, _taken_micros: u64) {}
}

impl<W: WaitTally + ?Sized> WaitTally for &W {
    const COUNTS: bool = W::COUNTS;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64) {
        (**self).waited(kind, asked_micros, taken_micros);
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken_micros: u64) {
        (**self).polled(kind, reads, ready, taken_micros);
    }
    fn poll_began(&self) {
        (**self).poll_began();
    }
    fn span(&self, span: Span, edge: Edge) {
        (**self).span(span, edge);
    }
    fn departed(&self, departure: Departure) {
        (**self).departed(departure);
    }
}

/// The PHY's timer beside its settle counter: what an executor gives the
/// PHY's operations, so that a short settle counts cycles at the adopted CPU
/// rate and every other wait ends on the timer.
///
/// `W` is where its waits are counted: [`Uncounted`] unless an image asks
/// what its operations waited for ([`PhyTimer::counted`]).
#[derive(Clone, Copy, Debug)]
pub struct PhyTimer<'t, T: ?Sized, K, W = Uncounted> {
    timer: &'t T,
    counter: K,
    tally: W,
}

impl<'t, T: ?Sized, K> PhyTimer<'t, T, K> {
    pub const fn new(timer: &'t T, counter: K) -> Self {
        Self {
            timer,
            counter,
            tally: Uncounted,
        }
    }
}

impl<'t, T: ?Sized, K, W: WaitTally> PhyTimer<'t, T, K, W> {
    /// The timer whose every wait is counted in `tally`.
    pub const fn counted(timer: &'t T, counter: K, tally: W) -> Self {
        Self {
            timer,
            counter,
            tally,
        }
    }
}

impl<T: ?Sized, K, W> PhyTimer<'_, T, K, W> {
    /// Where this timer's waits are counted.
    pub const fn tally(&self) -> &W {
        &self.tally
    }
}

impl<T: ?Sized, K, W: WaitTally> WaitTally for PhyTimer<'_, T, K, W> {
    const COUNTS: bool = W::COUNTS;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64) {
        self.tally.waited(kind, asked_micros, taken_micros);
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken_micros: u64) {
        self.tally.polled(kind, reads, ready, taken_micros);
    }
    fn poll_began(&self) {
        self.tally.poll_began();
    }
    fn span(&self, span: Span, edge: Edge) {
        self.tally.span(span, edge);
    }
    fn departed(&self, departure: Departure) {
        self.tally.departed(departure);
    }
}

impl<T: oer_portable_time_contracts_clock::Clock + ?Sized, K, W>
    oer_portable_time_contracts_clock::Clock for PhyTimer<'_, T, K, W>
{
    fn now(&self) -> oer_portable_time_values::Instant {
        self.timer.now()
    }
}

impl<T: Timer + ?Sized, K, W> Timer for PhyTimer<'_, T, K, W> {
    fn wait_until(&self, deadline: oer_portable_time_values::Instant) -> impl Future<Output = ()> {
        self.timer.wait_until(deadline)
    }
}

impl<T: ?Sized, K: SettleCounter, W> SettleCounter for PhyTimer<'_, T, K, W> {
    fn cycles(&self, limit: SettleLimit) -> u32 {
        self.counter.cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.counter.sample()
    }
}

/// The vendor's one-microsecond settle.
pub(crate) const SETTLE_ONE_MICRO: SettleLimit = SettleLimit::constant::<1>();

/// The vendor's two-microsecond settle.
pub(crate) const SETTLE_TWO_MICROS: SettleLimit = SettleLimit::constant::<2>();

/// The settle of a table's `micros`, if it is spun: not zero and at most
/// [`SPUN_SETTLE_MICROS`].
pub(crate) const fn short_limit(micros: u64) -> Option<SettleLimit> {
    if micros == 0 || micros > SPUN_SETTLE_MICROS as u64 {
        None
    } else {
        SettleLimit::new(Duration::from_micros(micros))
    }
}

/// The settle of a wait of `kind` and `micros`, if it is a short settle,
/// spun. Readiness retries keep their timer cadence at any
/// size.
const fn synchronous_settle(kind: Kind, micros: u64) -> Option<SettleLimit> {
    if matches!(kind, Kind::Settle) {
        short_limit(micros)
    } else {
        None
    }
}

/// A short settle of `limit`, spun at once through `S` on `timer`'s
/// counter and tallied as [`Waited::SettleSpun`] where the tally counts,
/// as [`delay`] tallies one. It takes no deadline, so nothing refuses it.
pub(crate) fn settle<T: Timer + SettleCounter + WaitTally + ?Sized>(timer: &T, limit: SettleLimit) {
    let start = T::COUNTS.then(|| timer.now());
    short_settle(timer, limit);
    if let Some(start) = start {
        let taken = timer.now().saturating_duration_since(start).as_micros();
        timer.waited(Waited::SettleSpun, u64::from(limit.micros()), taken);
    }
}

/// Wait at least `micros` for `kind`.
///
/// A short settle completes at its first poll, spun on
/// `timer`'s counter; every other wait ends on `timer` at the deadline taken
/// when this is called, so the time before the first poll counts.
///
/// # Errors
///
/// [`crate::fault::PhyFault`]: the wait did not run its length (its
/// deadline is past the timer's range); the caller must not act as if it
/// had. `record` keeps the refusal at `site` before it is returned.
pub fn delay<'a, T: Timer + SettleCounter + WaitTally + ?Sized>(
    timer: &'a T,
    kind: Kind,
    micros: u64,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> impl Future<Output = Result<(), crate::fault::PhyFault>> + 'a {
    let settle = synchronous_settle(kind, micros);
    // A spun settle reads the clock only for a tally that counts.
    let start = (T::COUNTS || settle.is_none()).then(|| timer.now());
    let deadline = match (settle, start) {
        (None, Some(start)) => Some(start.checked_add(Duration::from_micros(micros))),
        _ => None,
    };
    async move {
        let waited = match (settle, deadline) {
            (Some(limit), _) => {
                short_settle(timer, limit);
                Waited::SettleSpun
            }
            (None, Some(Some(deadline))) => {
                timer.wait_until(deadline).await;
                match kind {
                    Kind::Settle => Waited::SettleTimed,
                    Kind::Completion => Waited::Completion,
                }
            }
            (None, _) => {
                record.exhausted(site, crate::record::Transaction::DeadlineRefused);
                return Err(crate::fault::PhyFault);
            }
        };
        if let (true, Some(start)) = (T::COUNTS, start) {
            let taken = timer.now().saturating_duration_since(start).as_micros();
            timer.waited(waited, micros, taken);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
