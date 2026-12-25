#![no_std]
#![forbid(unsafe_code)]

//! The ECC accelerator as an engine of `oer_portable_crypto_contracts_engine::curve`.
//!
//! [`EccCurve`] is the accelerator set up: its memories' power, its gate and
//! its reset, and it is a guard, whose destructor takes them down.
//! [`EccCurve::start`] accepts an operation and starts it, and
//! [`Running::ended`] is awaited to its end by the task that owns the engine.
//! What the driver waits with is its executor's: [`Waits`]. The accelerator it
//! is lent holds the right to its interrupt's handler
//! (`oer_ip_espressif_ecc_block::Right`): one without it makes no engine.
//!
//! - **A product, a sum and a check** are the block's own calculations. Their
//!   end is the interrupt's, whose handler clears the status and tells it
//!   ([`Waits::told`]). `START` says nothing: it reads what was stored.
//! - **A map and a decompression** are the contract's procedures over the
//!   block's multiplication modulo p, whose end is polled in a settle. After
//!   each turn, eight of them, the driver gives its executor's other tasks
//!   their turn ([`Waits::give_way`]).
//! - **Every way out** of an operation, its end, a stop or a future let go,
//!   resets the block by its clock's word and erases the memories: the reset
//!   alone leaves a scalar where it was
//!   (`ip/espressif/ecc/facts/sources.toml`, `HW718_S31_ECC_20261222`).

#[cfg(test)]
extern crate std;

use embassy_futures::select::{Either, select};
use oer_ip_espressif_ecc_block::{
    Calculation, Ecc, Memory, ModBase, Number, Raising, ResetLine, Right, SecurityMode,
    VerificationResult, WORDS, WorkMode,
};
use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{
    Add, Asked, Check, Completion, Decompress, FieldElement, LEN, Map, Multiply, Operation,
    Verdict,
    procedure::{Decompression, Mapping, Modular, Turn},
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, settle};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_ip_hp_sys_block::EccMemories;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CryptoSource, EccClock};
use zeroize::{Zeroize, Zeroizing};

/// The settle of one multiplication modulo p.
///
/// SOURCE: `HW742_S31_ECC_20261225` (`ip/espressif/ecc/facts/sources.toml`): it
/// takes 3.2 us from the reference and 17.3 us from the crystal, and ten chosen
/// pairs of operands, the field's borders among them, end at one moment. So the
/// poll tells nothing of a secret operand that these pairs would show.
pub const MODULAR_SETTLE: SettleLimit = SettleLimit::constant::<20>();

/// The longest a calculation that raises the interrupt may take, about twice
/// its longest, a product's.
///
/// SOURCE: `HW718_S31_ECC_20261222`: a product takes 7.44 ms from the
/// reference and 44.66 ms from the crystal.
const fn limit<P: Placement>(source: &CryptoSource<P>) -> Duration {
    match source {
        CryptoSource::Reference240(_) => Duration::from_millis(15),
        CryptoSource::Crystal => Duration::from_millis(90),
    }
}

/// What the driver waits with: the time of its executor, the interrupt's word
/// of an end, and its executor's other tasks.
pub trait Waits: Timer {
    /// Forget the ends told until now. The driver asks it before each
    /// calculation that raises the interrupt, while the interrupt is off.
    fn forget(&self);

    /// Until the interrupt's handler tells an end that was not forgotten. The
    /// handler clears the block's status first.
    fn told(&self) -> impl Future<Output = ()>;

    /// Let the executor's other tasks have their turn.
    fn give_way(&self) -> impl Future<Output = ()>;
}

/// Where the words lie that the driver writes.
pub trait Places {
    /// The accelerator's.
    type Ecc: Placement;
    /// The crypto clocks'.
    type Clocks: Placement;
    /// The memories' power.
    type Power: Placement;
}

/// What stopped the engine: the driver's record. Its asker sees that it
/// stopped and no more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EccStop {
    /// The end of a calculation was not told within its limit.
    Overdue { work: WorkMode, status: RawStatus },
    /// A multiplication modulo p did not end within its settle.
    Unsettled,
    /// The memories held no number of the field after an end.
    NoNumber { work: WorkMode },
}

/// The raw status of a calculation that is overdue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawStatus {
    /// It does not stand: the calculation did not end.
    Clear,
    /// It stands: the calculation ended, and its interrupt did not run.
    Raised,
}

/// The accelerator, on.
pub struct EccCurve<'h, H: Places, L: Right, W: Waits, K: SettleCounter> {
    accelerator: &'h mut Ecc<H::Ecc, L>,
    clock: EccClock<'h, H::Clocks>,
    memories: &'h mut EccMemories<H::Power>,
    waits: W,
    counter: K,
    /// What stopped it last; absent until it first stops.
    last_stop: Option<EccStop>,
}

impl<'h, H: Places, L: Right, W: Waits, K: SettleCounter> EccCurve<'h, H, L, W, K> {
    /// Switch the accelerator on: its memories' power, its gate and its
    /// reset, which leaves the interrupt off; and erase what its memories
    /// hold. Its destructor switches it off.
    pub fn new(
        accelerator: &'h mut Ecc<H::Ecc, L>,
        clock: EccClock<'h, H::Clocks>,
        memories: &'h mut EccMemories<H::Power>,
        waits: W,
        counter: K,
    ) -> Self {
        let curve = Self {
            accelerator,
            clock,
            memories,
            waits,
            counter,
            last_stop: None,
        };
        curve.memories.power_up();
        curve.clock.run_from_reset();
        curve.accelerator.erase();
        curve
    }

    /// What stopped the engine last, if it ever stopped.
    pub const fn last_stop(&self) -> Option<EccStop> {
        self.last_stop
    }

    /// Accept `operation` and start it: its operands are in the block's
    /// memories, or in the procedure's, when this returns. It refuses
    /// nothing; a block that does not run shows itself at the end.
    pub fn start<A>(&mut self, operation: Operation<'_, A>) -> Running<'_, A, H, L, W, K> {
        let limit = limit(self.clock.source());
        // The ECDSA block takes the accelerator from no operation. The reset
        // that ended the last one may have let it go.
        self.accelerator.hold();
        let mut memories = Loading {
            accelerator: self.accelerator,
            clock: &self.clock,
        };
        let work = match operation {
            Operation::Multiply {
                scalar,
                point,
                asked,
            } => {
                memories.load(Memory::K, scalar.octets());
                memories.load_p(point.x(), point.y());
                Work::Product(memories.raise(&self.waits, WorkMode::PointMultiply), asked)
            }
            Operation::Check { x, y, asked } => {
                memories.load_p(x, y);
                Work::Check(memories.raise(&self.waits, WorkMode::PointVerify), asked)
            }
            Operation::Add {
                first,
                second,
                asked,
            } => {
                memories.load_p(first.x(), first.y());
                memories.load(Memory::Qx, second.x().octets());
                memories.load(Memory::Qy, second.y().octets());
                memories.load(Memory::Qz, &ONE);
                Work::Sum(memories.raise(&self.waits, WorkMode::PointAdd), asked)
            }
            Operation::Map { value, asked } => {
                Work::Map(memories.poll(), Mapping::new(value), asked)
            }
            Operation::Decompress { x, y, asked } => {
                Work::Decompress(memories.poll(), Decompression::new(x, y), asked)
            }
        };
        Running {
            work,
            waits: &self.waits,
            counter: &self.counter,
            limit,
            last_stop: &mut self.last_stop,
        }
    }
}

/// The accelerator while an operation's operands go into it.
struct Loading<'e, P: Placement, L, C: Placement> {
    accelerator: &'e mut Ecc<P, L>,
    clock: &'e EccClock<'e, C>,
}

impl<'e, P: Placement, L: Right, C: Placement> Loading<'e, P, L, C> {
    fn load(&mut self, memory: Memory, octets: &[u8; LEN]) {
        self.accelerator.load(memory, &words(octets));
    }

    /// The operand P.
    fn load_p(&mut self, x: &FieldElement, y: &FieldElement) {
        self.load(Memory::Px, x.octets());
        self.load(Memory::Py, y.octets());
    }

    /// Start `work` over the memories, whose end the interrupt tells.
    fn raise(self, waits: &impl Waits, work: WorkMode) -> Told<'e, P, L, C> {
        // The interrupt is off until `raise` turns it on.
        waits.forget();
        Told {
            raising: self
                .accelerator
                .raise(calculation(work), ClockWord(self.clock)),
            work,
        }
    }

    /// Calculate with the end polled each time.
    const fn poll(self) -> Settled<'e, P, L, C> {
        Settled {
            accelerator: self.accelerator,
            clock: self.clock,
        }
    }
}

/// `work` on P-256, modulo p.
///
/// SOURCE: `TRM_S31_V02_ECC`, 14.4.3: the constant-time mode is a
/// multiplication's of a point.
const fn calculation(work: WorkMode) -> Calculation {
    Calculation {
        work,
        base: ModBase::Prime,
        security: match work {
            WorkMode::PointMultiply => SecurityMode::ConstantTime,
            _ => SecurityMode::Plain,
        },
    }
}

/// The block's reset in the crypto clocks' word.
struct ClockWord<'e, C: Placement>(&'e EccClock<'e, C>);

impl<C: Placement> ResetLine for ClockWord<'_, C> {
    fn pulse(&self) {
        self.0.reset();
    }
}

/// A calculation of the kind `work`, whose end the interrupt tells. The block's
/// guard ends it, whatever the block does, and erases what it leaves.
struct Told<'e, P: Placement, L: Right, C: Placement> {
    raising: Raising<'e, P, L, ClockWord<'e, C>>,
    work: WorkMode,
}

/// Multiplications modulo p, whose ends are polled. Its destructor ends them as
/// that of [`Raising`] does, with no interrupt to end.
struct Settled<'e, P: Placement, L, C: Placement> {
    accelerator: &'e mut Ecc<P, L>,
    clock: &'e EccClock<'e, C>,
}

impl<P: Placement, L, C: Placement> Drop for Settled<'_, P, L, C> {
    fn drop(&mut self) {
        self.clock.reset();
        self.accelerator.erase();
    }
}

/// The calculations of one operation, and the maker of its completion.
enum Work<'e, A, P: Placement, L: Right, C: Placement> {
    Product(Told<'e, P, L, C>, Asked<A, Multiply>),
    Check(Told<'e, P, L, C>, Asked<A, Check>),
    Sum(Told<'e, P, L, C>, Asked<A, Add>),
    Map(Settled<'e, P, L, C>, Mapping, Asked<A, Map>),
    Decompress(Settled<'e, P, L, C>, Decompression, Asked<A, Decompress>),
}

/// An operation that was started. Let go, it is stopped, and nobody is
/// answered: its owner awaits [`Self::ended`].
#[must_use = "await its end"]
pub struct Running<'e, A, H: Places, L: Right, W: Waits, K: SettleCounter> {
    work: Work<'e, A, H::Ecc, L, H::Clocks>,
    waits: &'e W,
    counter: &'e K,
    limit: Duration,
    last_stop: &'e mut Option<EccStop>,
}

impl<A, H: Places, L: Right, W: Waits, K: SettleCounter> Running<'_, A, H, L, W, K> {
    /// The operation's end. The task that owns the engine awaits it.
    ///
    /// The calculations and the procedure stay where they are in this future,
    /// which holds them once: an `async fn` would move its argument into a
    /// second place of the future, and a binding by value into a third.
    pub fn ended(mut self) -> impl Future<Output = Completion<A>> {
        let (waits, counter, limit) = (self.waits, self.counter, self.limit);
        async move {
            // The interrupt's end is waited for by a reference, before a question is
            // moved out of its place: across the wait it would lie twice. The ends of a
            // procedure are polled, below.
            let ended = match &self.work {
                Work::Product(told, _) | Work::Check(told, _) | Work::Sum(told, _) => {
                    told.end(waits, limit).await
                }
                Work::Map(..) | Work::Decompress(..) => Ok(()),
            };
            match self.work {
                Work::Product(ref product, asked) => match ended {
                    Ok(()) => match product.point() {
                        Ok((x, y)) => asked.product(x, y),
                        Err(stop) => asked.stopped(recorded(self.last_stop, stop)),
                    },
                    Err(stop) => asked.stopped(recorded(self.last_stop, stop)),
                },
                Work::Check(ref check, asked) => match ended {
                    Ok(()) => asked.verdict(match check.raising.verdict() {
                        VerificationResult::OnCurve => Verdict::OnCurve,
                        VerificationResult::OffCurve => Verdict::Off,
                    }),
                    Err(stop) => asked.stopped(recorded(self.last_stop, stop)),
                },
                Work::Sum(ref sum, asked) => match ended {
                    Ok(()) => match sum.point() {
                        Ok((x, y)) => asked.sum(finite(x, y)),
                        Err(stop) => asked.stopped(recorded(self.last_stop, stop)),
                    },
                    Err(stop) => asked.stopped(recorded(self.last_stop, stop)),
                },
                Work::Map(ref mut settled, ref mut mapping, asked) => loop {
                    match mapping.turn(&mut settled.products(counter, self.last_stop)) {
                        Ok(Turn::Going) => {}
                        Ok(Turn::Ended(point)) => break asked.mapped(&point),
                        Err(stopped) => break asked.stopped(stopped),
                    }
                    // Behind the match: an arm that waits keeps the turn's result.
                    waits.give_way().await;
                },
                Work::Decompress(ref mut settled, ref mut search, asked) => loop {
                    match search.turn(&mut settled.products(counter, self.last_stop)) {
                        Ok(Turn::Going) => {}
                        Ok(Turn::Ended(candidate)) => break asked.decompressed(candidate),
                        Err(stopped) => break asked.stopped(stopped),
                    }
                    waits.give_way().await;
                },
            }
        }
    }
}

/// Record `stop`, and answer that the engine stopped.
const fn recorded(last_stop: &mut Option<EccStop>, stop: EccStop) -> EngineStopped {
    *last_stop = Some(stop);
    EngineStopped
}

/// The coordinates of a sum, or none: it is infinity, whose coordinates the
/// block gives as zeros. No point of the curve has them.
///
/// SOURCE: `HW718_S31_ECC_20261222`.
fn finite(x: FieldElement, y: FieldElement) -> Option<(FieldElement, FieldElement)> {
    let any = x
        .octets()
        .iter()
        .chain(y.octets())
        .fold(0, |any, octet| any | octet);
    (any != 0).then_some((x, y))
}

impl<P: Placement, L: Right, C: Placement> Told<'_, P, L, C> {
    /// Wait for the end that the interrupt's handler tells.
    async fn end(&self, waits: &impl Waits, limit: Duration) -> Result<(), EccStop> {
        match select(waits.told(), waits.wait_for(limit)).await {
            Either::First(()) => Ok(()),
            Either::Second(_) => Err(EccStop::Overdue {
                work: self.work,
                status: if self.raising.is_untold() {
                    RawStatus::Raised
                } else {
                    RawStatus::Clear
                },
            }),
        }
    }

    /// The point the calculation left in the memories of P.
    fn point(&self) -> Result<(FieldElement, FieldElement), EccStop> {
        let coordinate = |memory| {
            let mut number = Zeroizing::new(ZERO);
            self.raising.read(memory, &mut number);
            element(&number).ok_or(EccStop::NoNumber { work: self.work })
        };
        Ok((coordinate(Memory::Px)?, coordinate(Memory::Py)?))
    }
}

impl<P: Placement, L, C: Placement> Settled<'_, P, L, C> {
    /// The block's multiplication for one turn of a procedure.
    const fn products<'t, K: SettleCounter>(
        &'t mut self,
        counter: &'t K,
        last_stop: &'t mut Option<EccStop>,
    ) -> Products<'t, P, L, K> {
        Products {
            accelerator: self.accelerator,
            counter,
            last_stop,
        }
    }
}

/// The block's multiplication modulo p.
struct Products<'t, P: Placement, L, K: SettleCounter> {
    accelerator: &'t mut Ecc<P, L>,
    counter: &'t K,
    last_stop: &'t mut Option<EccStop>,
}

impl<P: Placement, L, K: SettleCounter> Products<'_, P, L, K> {
    fn product(
        &mut self,
        value: &FieldElement,
        by: &FieldElement,
    ) -> Result<FieldElement, EccStop> {
        self.accelerator.load(Memory::Px, &words(value.octets()));
        self.accelerator.load(Memory::Py, &words(by.octets()));
        let polled = self.accelerator.poll(calculation(WorkMode::ModMultiply));
        settle(Settle::new(MODULAR_SETTLE, self.counter), || {
            polled.is_ended().then_some(())
        })
        .map_err(|_| EccStop::Unsettled)?;
        let mut number = Zeroizing::new(ZERO);
        self.accelerator.read(Memory::Py, &mut number);
        element(&number).ok_or(EccStop::NoNumber {
            work: WorkMode::ModMultiply,
        })
    }
}

impl<P: Placement, L, K: SettleCounter> Modular for Products<'_, P, L, K> {
    fn multiply(
        &mut self,
        value: &mut FieldElement,
        by: &FieldElement,
    ) -> Result<(), EngineStopped> {
        match self.product(value, by) {
            Ok(product) => {
                *value = product;
                Ok(())
            }
            Err(stop) => Err(recorded(self.last_stop, stop)),
        }
    }
}

/// The accelerator goes off: reset, its memories erased, its gate closed and
/// its memories without power.
impl<H: Places, L: Right, W: Waits, K: SettleCounter> Drop for EccCurve<'_, H, L, W, K> {
    fn drop(&mut self) {
        self.clock.reset();
        self.accelerator.erase();
        self.clock.close();
        self.memories.power_down();
    }
}

/// Zero, as the memories hold a number.
const ZERO: Number = [0; WORDS];

/// One, most significant octet first: the third coordinate of a point that is
/// given by its two.
const ONE: [u8; LEN] = {
    let mut one = [0; LEN];
    one[LEN - 1] = 1;
    one
};

/// The number of `octets`, most significant first, as the memories hold it:
/// its least significant word first.
fn words(octets: &[u8; LEN]) -> Zeroizing<Number> {
    let mut number = Zeroizing::new(ZERO);
    let mut octets = octets.iter().rev();
    for word in number.iter_mut() {
        // The least significant octet first: each next one pushes it down.
        *word = octets
            .by_ref()
            .take(4)
            .fold(0, |word, octet| word >> 8 | u32::from(*octet) << 24);
    }
    number
}

/// The field's element that a memory holds as `number`; `None` from p on.
fn element(number: &Number) -> Option<FieldElement> {
    let mut octets = [0; LEN];
    let given = number.iter().flat_map(|word| word.to_le_bytes());
    for (octet, given) in octets.iter_mut().rev().zip(given) {
        *octet = given;
    }
    let element = FieldElement::new(&octets);
    octets.zeroize();
    element
}

#[cfg(test)]
mod tests;
