//! RFPLL checkpoints retain the physical envelope owned by the caller.
use super::{Failure, io::Io};
use crate::{
    calibration::cold::{PhyColdI2cAction, PhyColdI2cObservation, PhyColdI2cTransaction},
    tracking::rfpll::Correction,
};
use oer_portable_clock::Clock;
use oer_portable_time::Instant;

/// Outline the platform clock conversion once without changing its identity,
/// read count or time semantics in the direct observation loop.
pub(crate) struct OutlinedClock<'a, C: ?Sized>(pub(crate) &'a C);
#[inline(never)]
pub(super) fn clock_now<C: Clock + ?Sized>(clock: &C) -> Instant {
    clock.now()
}
impl<C: Clock + ?Sized> Clock for OutlinedClock<'_, C> {
    #[inline(always)]
    fn now(&self) -> Instant {
        clock_now(self.0)
    }
}
impl<C: oer_portable_settle::SettleCounter + ?Sized> oer_portable_settle::SettleCounter
    for OutlinedClock<'_, C>
{
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.0.cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.0.sample()
    }
}

impl<C: crate::executor::wait::WaitTally + ?Sized> crate::executor::wait::WaitTally
    for OutlinedClock<'_, C>
{
    const COUNTS: bool = C::COUNTS;
    fn waited(&self, kind: crate::executor::wait::Waited, asked: u64, taken: u64) {
        self.0.waited(kind, asked, taken);
    }
    fn polled(&self, kind: crate::executor::wait::Polled, reads: u32, ready: bool, taken: u64) {
        self.0.polled(kind, reads, ready, taken);
    }
}

pub(crate) enum Cursor<'a> {
    #[cfg(test)]
    Search(&'a mut crate::tracking::rfpll::search::Search),
    Correction(&'a mut Correction),
}
impl Cursor<'_> {
    #[inline(never)]
    pub(super) fn action(&self) -> crate::tracking::rfpll::Action {
        match self {
            #[cfg(test)]
            Self::Search(search) => crate::tracking::rfpll::Action::Search(search.action()),
            Self::Correction(correction) => correction.action(),
        }
    }

    #[inline(always)]
    pub(super) fn advance(
        &mut self,
        completion: crate::tracking::rfpll::Completion,
    ) -> Result<(), Failure> {
        match self {
            #[cfg(test)]
            Self::Search(search) => {
                let crate::tracking::rfpll::Completion::Search(completion) = completion else {
                    return Err(Failure::Binding);
                };
                search.advance(completion).map_err(|_| Failure::Binding)
            }
            Self::Correction(correction) => {
                correction.advance(completion).map_err(|_| Failure::Binding)
            }
        }
    }
}

/// Partial helper data and the identity-bound masked transaction survive
/// command checkpoints under the caller's exclusive analog owner.
pub(super) struct Run<'a> {
    pub(super) cursor: Cursor<'a>,
    pub(super) transaction: Option<PhyColdI2cTransaction>,
    pub(super) phase: u8,
    pub(super) low: u8,
}
impl<'a> Run<'a> {
    pub(super) fn new(cursor: Cursor<'a>) -> Self {
        Self {
            cursor,
            transaction: None,
            phase: 0,
            low: 0,
        }
    }
}

/// One direct observation policy: a call stops at one byte's completion
/// edge; a masked write's retained transaction publishes its write on the
/// next call.
#[inline(never)]
pub(super) fn direct_i2c<
    C: Clock + ?Sized + oer_portable_settle::SettleCounter,
    P: oer_chips_esp32s31_hal::radio::phy::registers::RadioPlacement,
>(
    io: &mut Io<'_, P>,
    clock: &C,
    transaction: &mut PhyColdI2cTransaction,
    command: Option<crate::tracking::observation::RfpllCommand>,
    observed: bool,
) -> Result<crate::tracking::observation::RfpllCommandSample, Failure> {
    let clock = &OutlinedClock(clock);
    use crate::tracking::observation::{RfpllCommand, RfpllCommandSample};
    let kind = command.unwrap_or(RfpllCommand::InitialLow);
    let started = if observed {
        clock.now()
    } else {
        Instant::EPOCH
    };
    let mut published = started;
    let complete = crate::executor::wait::poll::bounded(clock, || {
        let next = transaction.action();
        if matches!(next, PhyColdI2cAction::Complete(_)) {
            return Ok(true);
        }
        let start = matches!(
            next,
            PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. }
        );
        let consumed = io.i2c(transaction, start)? == PhyColdI2cObservation::EdgeConsumed;
        if consumed && start && observed {
            published = clock.now();
        }
        // Publication and its first readiness observation are one attempt.
        // The common settle deadline is unchanged: busy still expires, but
        // an already-ready write cannot be lost immediately after starting it.
        let completed = if consumed && start {
            io.i2c(transaction, false)? == PhyColdI2cObservation::EdgeConsumed
        } else {
            consumed
        };
        Ok(completed)
    })?;
    if !complete {
        return Err(Failure::TimedOut);
    }
    Ok(if observed {
        RfpllCommandSample::intervals(kind, started, published, clock.now())
    } else {
        RfpllCommandSample {
            command: kind,
            publication_micros: 0,
            readiness_micros: 0,
            invalid: false,
        }
    })
}
