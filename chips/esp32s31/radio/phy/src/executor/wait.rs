//! Hardware wait reasons and the PHY's waits on the image's monotonic time.
//!
//! A PHY wait is either a short minimum settle, which completes inside the
//! exclusive hardware transaction through a [`PhyShortDelay`], or a wait on
//! the caller's [`oer_portable_clock::Timer`]: scheduling backoff, long settles and
//! readiness retries. [`delay`] chooses between them.

use core::future::Future;

use oer_portable_clock::Timer;
use oer_portable_settle::{SettleCounter, SettleLimit};
use oer_portable_time::Duration;

pub(crate) mod poll;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Executor backoff before retrying hardware-bus admission.
    /// This classification does not establish a vendor-required interval.
    BusBusy,
    /// Executor backoff before the next completion/readiness observation.
    /// A completion predicate alone does not require a delay before sampling.
    Completion,
    /// Minimum settling interval after a hardware state change.
    Settle,
}

/// Blocking settle used inside one already-admitted PHY hardware transaction.
///
/// Short analog settles are part of the transaction itself. They must not arm
/// an executor timer or return `Pending`: the radio cannot do useful work in
/// the interval and the vendor implementation uses the same blocking model.
pub trait PhyShortDelay {
    /// Largest minimum settle that the backend can complete synchronously.
    const MAX_MICROS: u32;

    /// Complete a short minimum settle of `limit` on `counter`, without
    /// constructing a future.
    fn settle<K: SettleCounter + ?Sized>(counter: &K, limit: SettleLimit);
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
    /// A [`Kind::BusBusy`] wait on the timer.
    BusBusy,
    /// A cooperative yield to the executor: nothing is asked, its time is
    /// until the engine is polled again.
    Yield,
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

/// Where a timer's waits are counted: each wait's kind, the time it asked
/// and the time it took, both in microseconds; and each poll of readiness
/// made with no wait: its kind, how many reads it made, whether it ended
/// ready, and the time it took.
pub trait WaitTally {
    /// Whether this tally counts: one that does not reads no clock.
    const COUNTS: bool;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64);
    fn polled(&self, kind: Polled, reads: u32, ready: bool, taken_micros: u64);
    /// A poll begins: its first read follows, and whatever was waited
    /// before it is no part of it. Only a tally that places a poll's start
    /// (a journal's) does anything here.
    fn poll_began(&self) {}
    /// A procedure whose departure from the vendor is of the kind "same
    /// result" begins or ends ([`Span`]): between its two edges a
    /// comparison with the vendor's run compares the result, not the
    /// accesses. Only a tally that marks a journal does anything here.
    fn span(&self, _span: Span, _edge: Edge) {}
    /// Here the vendor makes an operation ours leaves out by decision
    /// ([`Omitted`]): a comparison with the vendor's run admits the
    /// vendor's accesses at this place, in the function the variant names,
    /// and nothing else. Only a tally that marks a journal does anything
    /// here.
    fn omitted(&self, _omitted: Omitted) {}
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

/// An operation of the vendor's that ours leaves out by decision: a
/// departure under the `REDUNDANT:` rule, each variant with the vendor's
/// function that makes it, the stand record that shows the hardware
/// without it, and the owner's word that ours leaves it out, or that the
/// word is awaited ([`OwnersWord`]). Our code says where with
/// [`WaitTally::omitted`], at the place the vendor makes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Omitted {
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
    /// The read of `PMU.IMM_HP_CK_POWER_0` and the write of the word with
    /// its baseband I2C power tie (bit 28) zero that the vendor's
    /// `phy_open_i2c_xpd_new` makes before its delay; ours writes nothing
    /// there, the tie being a write trigger
    /// (`oer_chips_esp32s31_hal::radio::phy::analog_i2c`, its `REDUNDANT:`
    /// mark).
    ///
    /// SOURCE: the stand record HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212
    /// (the word read zero after a write of bit 28 and after the vendor's
    /// clearing write); the owner's word is awaited; the comparison that
    /// shows it: `cargo vendor-run registration`.
    BbI2cTieReleasedBeforeOpen,
    /// The read of the same word that the vendor's `phy_open_i2c_xpd_new`
    /// makes before it writes the tie set; ours writes the trigger without
    /// reading the word.
    ///
    /// SOURCE: as [`Self::BbI2cTieReleasedBeforeOpen`].
    BbI2cTieReadBeforeSet,
}

/// The accesses an [`Omitted`] operation is made of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeftOut {
    Reads,
    ReadsAndWrites,
}

/// Whether the owner has given the word that ours leaves an [`Omitted`]
/// operation out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnersWord {
    /// Given: the variant cites where.
    Given,
    /// Awaited: ours departs, and the departure waits for the word.
    Awaited,
}

impl Omitted {
    /// The vendor's function that makes the operation.
    pub const fn vendor_function(self) -> &'static str {
        match self {
            Self::RxDcoControlSavedByRxGainTable => "phy_set_rx_gain_table",
            Self::RxDcoControlSavedByDcoStep => "phy_pbus_rx_dco_cal_1step_new",
            Self::BbI2cTieReleasedBeforeOpen | Self::BbI2cTieReadBeforeSet => {
                "phy_open_i2c_xpd_new"
            }
        }
    }

    /// The accesses the operation is made of.
    pub const fn left_out(self) -> LeftOut {
        match self {
            Self::RxDcoControlSavedByRxGainTable
            | Self::RxDcoControlSavedByDcoStep
            | Self::BbI2cTieReadBeforeSet => LeftOut::Reads,
            Self::BbI2cTieReleasedBeforeOpen => LeftOut::ReadsAndWrites,
        }
    }

    /// Whether the owner's word for the departure is given.
    pub const fn owners_word(self) -> OwnersWord {
        match self {
            Self::RxDcoControlSavedByRxGainTable | Self::RxDcoControlSavedByDcoStep => {
                OwnersWord::Given
            }
            Self::BbI2cTieReleasedBeforeOpen | Self::BbI2cTieReadBeforeSet => OwnersWord::Awaited,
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
    seen: impl FnOnce(&R) -> Option<(u32, bool)>,
) -> R
where
    T: oer_portable_clock::Clock + WaitTally + ?Sized,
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
    fn polled(&self, _kind: Polled, _reads: u32, _ready: bool, _taken_micros: u64) {}
}

impl<W: WaitTally + ?Sized> WaitTally for &W {
    const COUNTS: bool = W::COUNTS;
    fn waited(&self, kind: Waited, asked_micros: u64, taken_micros: u64) {
        (**self).waited(kind, asked_micros, taken_micros);
    }
    fn polled(&self, kind: Polled, reads: u32, ready: bool, taken_micros: u64) {
        (**self).polled(kind, reads, ready, taken_micros);
    }
    fn poll_began(&self) {
        (**self).poll_began();
    }
    fn span(&self, span: Span, edge: Edge) {
        (**self).span(span, edge);
    }
    fn omitted(&self, omitted: Omitted) {
        (**self).omitted(omitted);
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
    fn polled(&self, kind: Polled, reads: u32, ready: bool, taken_micros: u64) {
        self.tally.polled(kind, reads, ready, taken_micros);
    }
    fn poll_began(&self) {
        self.tally.poll_began();
    }
    fn span(&self, span: Span, edge: Edge) {
        self.tally.span(span, edge);
    }
    fn omitted(&self, omitted: Omitted) {
        self.tally.omitted(omitted);
    }
}

impl<T: oer_portable_clock::Clock + ?Sized, K, W> oer_portable_clock::Clock
    for PhyTimer<'_, T, K, W>
{
    fn now(&self) -> oer_portable_time::Instant {
        self.timer.now()
    }
}

impl<T: Timer + ?Sized, K, W> Timer for PhyTimer<'_, T, K, W> {
    fn wait_until(&self, deadline: oer_portable_time::Instant) -> impl Future<Output = ()> {
        self.timer.wait_until(deadline)
    }
}

impl<T: oer_portable_cooperate::CooperativeTimer + ?Sized, K, W>
    oer_portable_cooperate::CooperativeTimer for PhyTimer<'_, T, K, W>
{
    fn should_yield(&self) -> bool {
        self.timer.should_yield()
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

/// The settle of a table's `micros`, if `S` completes it synchronously: not
/// zero and at most [`PhyShortDelay::MAX_MICROS`].
pub(crate) const fn short_limit<S: PhyShortDelay>(micros: u64) -> Option<SettleLimit> {
    if micros == 0 || micros > S::MAX_MICROS as u64 {
        None
    } else {
        SettleLimit::new(Duration::from_micros(micros))
    }
}

/// The settle of a wait of `kind` and `micros`, if it is a short settle `S`
/// completes synchronously. Readiness retries keep their timer cadence at any
/// size.
const fn synchronous_settle<S: PhyShortDelay>(kind: Kind, micros: u64) -> Option<SettleLimit> {
    if matches!(kind, Kind::Settle) {
        short_limit::<S>(micros)
    } else {
        None
    }
}

/// Why a wait could not run its full length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyWaitRefused {
    /// The deadline is past the timer's range.
    Deadline,
}

/// Wait at least `micros` for `kind`.
///
/// A short settle completes at its first poll through `S`, counted on
/// `timer`'s counter; every other wait ends on `timer` at the deadline taken
/// when this is called, so the time before the first poll counts.
///
/// # Errors
///
/// The wait did not run its length; the caller must not act as if it had.
pub fn delay<S: PhyShortDelay, T: Timer + SettleCounter + WaitTally + ?Sized>(
    timer: &T,
    kind: Kind,
    micros: u64,
) -> impl Future<Output = Result<(), PhyWaitRefused>> + '_ {
    let settle = synchronous_settle::<S>(kind, micros);
    // A spun settle reads the clock only for a tally that counts.
    let start = (T::COUNTS || settle.is_none()).then(|| timer.now());
    let deadline = match (settle, start) {
        (None, Some(start)) => Some(start.checked_add(Duration::from_micros(micros))),
        _ => None,
    };
    async move {
        let waited = match (settle, deadline) {
            (Some(limit), _) => {
                S::settle(timer, limit);
                Waited::SettleSpun
            }
            (None, Some(Some(deadline))) => {
                timer.wait_until(deadline).await;
                match kind {
                    Kind::Settle => Waited::SettleTimed,
                    Kind::Completion => Waited::Completion,
                    Kind::BusBusy => Waited::BusBusy,
                }
            }
            (None, _) => return Err(PhyWaitRefused::Deadline),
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
