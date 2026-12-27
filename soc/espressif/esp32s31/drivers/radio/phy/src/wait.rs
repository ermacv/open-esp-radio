//! Hardware wait reasons and the PHY's waits on the image's monotonic time.
//!
//! A PHY wait is either a short minimum settle, which completes inside the
//! exclusive hardware transaction, spun ([`short_settle`]), or a wait on
//! the caller's [`oer_portable_time_contracts_clock::Timer`]: scheduling backoff, long settles and
//! readiness retries. [`delay`] chooses between them.

use core::future::Future;

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::{DomainDuration, Duration};

#[cfg(test)]
pub(crate) mod bound;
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

/// The time a settle's counter tells ([`SettleCounter`]): of a chip's, the cycles of
/// its hart. No instant or span of it compares with the image's time.
pub enum SettleTime {}

/// How long a poll took by the settle's counter, in whole microseconds, rounded
/// down.
pub type PollSpan = DomainDuration<SettleTime>;

/// Where a timer's waits are counted: each wait's kind, the time it asked
/// and the time it took, by the image's clock; and each poll of readiness
/// made with no wait: its kind, how many reads it made, whether it ended
/// ready, and the time it took, by the settle's counter.
pub trait WaitTally {
    /// Whether this tally counts: one that does not reads no clock.
    const COUNTS: bool;
    fn waited(&self, kind: Waited, asked: Duration, taken: Duration);
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken: PollSpan);
}

/// A tally that counts nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Uncounted;

impl WaitTally for Uncounted {
    const COUNTS: bool = false;
    fn waited(&self, _kind: Waited, _asked: Duration, _taken: Duration) {}
    fn polled(&self, _kind: Polled, _reads: u32, _ready: Seen, _taken: PollSpan) {}
}

impl<W: WaitTally + ?Sized> WaitTally for &W {
    const COUNTS: bool = W::COUNTS;
    fn waited(&self, kind: Waited, asked: Duration, taken: Duration) {
        (**self).waited(kind, asked, taken);
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken: PollSpan) {
        (**self).polled(kind, reads, ready, taken);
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
    fn waited(&self, kind: Waited, asked: Duration, taken: Duration) {
        self.tally.waited(kind, asked, taken);
    }
    fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken: PollSpan) {
        self.tally.polled(kind, reads, ready, taken);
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
    type Counter = K::Counter;
    fn begin(
        &self,
        ask: oer_portable_time_contracts_settle::Ask,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.counter.begin(ask)
    }

    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.counter.cycles(limit)
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.counter.sample()
    }
}

/// The vendor's one-microsecond settle.
pub(crate) const SETTLE_ONE_MICRO: SettleLimit = SettleLimit::constant::<1>();

/// The vendor's two-microsecond settle.
pub(crate) const SETTLE_TWO_MICROS: SettleLimit = SettleLimit::constant::<2>();

/// The settle of a wait of `kind` and `length`, if it is a short settle, spun: one of
/// up to [`SettleLimit::MAX`], which is part of its hardware transaction and arms no
/// timer. A longer one waits on the timer, and so does a readiness retry of any length,
/// which keeps its cadence.
const fn synchronous_settle(kind: Kind, length: Duration) -> Option<SettleLimit> {
    match kind {
        Kind::Settle => SettleLimit::new(length),
        Kind::Completion => None,
    }
}

/// A short settle of `limit`, spun at once through `S` on `timer`'s
/// counter and tallied as [`Waited::SettleSpun`] where the tally counts,
/// as [`delay`] tallies one. It takes no deadline, so nothing refuses it.
pub(crate) fn settle<T: Timer + SettleCounter + WaitTally + ?Sized>(timer: &T, limit: SettleLimit) {
    let start = T::COUNTS.then(|| timer.now());
    short_settle(timer, limit);
    if let Some(start) = start {
        let taken = timer.now().saturating_duration_since(start);
        timer.waited(Waited::SettleSpun, limit.limit(), taken);
    }
}

/// Wait at least `length` for `kind`.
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
    length: Duration,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> impl Future<Output = Result<(), crate::fault::PhyFault>> + 'a {
    let settle = synchronous_settle(kind, length);
    // A spun settle reads the clock only for a tally that counts.
    let start = (T::COUNTS || settle.is_none()).then(|| timer.now());
    let deadline = match (settle, start) {
        (None, Some(start)) => Some(start.checked_add(length)),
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
            let taken = timer.now().saturating_duration_since(start);
            timer.waited(waited, length, taken);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
