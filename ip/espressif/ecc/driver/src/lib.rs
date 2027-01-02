#![no_std]
#![forbid(unsafe_code)]

//! The ECC accelerator as an engine of `oer_portable_crypto_contracts_engine::curve`.
//!
//! [`EccCurve`] is the accelerator set up, and it is a guard, whose destructor takes it down.
//! What it is set up with is its chip's: the memories' power, the gate and the reset lie in words
//! of other blocks, which the chip gives as one [`Supply`].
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
//!   block's multiplication modulo p, whose end is polled in looks of a settle each. After
//!   each turn, eight of them, the driver gives its executor's other tasks
//!   their turn ([`Waits::give_way`]).
//! - **Every way out** of an operation, its end, a stop or a future let go,
//!   resets the block by its chip's line and erases the memories: the reset
//!   alone leaves a scalar where it was
//!   (`ip/espressif/ecc/facts/sources.toml`, `HW718_S31_ECC_20261222`).

#[cfg(test)]
extern crate std;

use oer_ip_espressif_ecc_block::{
    Calculation, Clocked, Ecc, Memory, ModBase, Number, Raising, Right, SecurityMode, Supplied,
    Supply, VerificationResult, WORDS, WorkMode, registers::resets,
};
use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{
    Add, Asked, Check, Completion, Decompress, Engine, FieldElement, LEN, Map, Multiply, Operation,
    Verdict,
    procedure::{Decompression, Mapping, Modular, Turn},
};
use oer_portable_machine_mmio::{Placement, ResetBy, ResetLine};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, settle};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::{Hertz, Ticks};
use zeroize::{Zeroize, Zeroizing};

/// One look for the end of a multiplication modulo p: a settle.
const MODULAR_LOOK: SettleLimit = SettleLimit::constant::<20>();

/// How many looks a multiplication modulo p has: 100 us together, twice the longest that was
/// measured.
///
/// SOURCE: `HW742_S31_ECC_20261225` (`ip/espressif/ecc/facts/sources.toml`): it
/// takes 3.2 us from the reference and 17.3 us from the crystal, and ten chosen
/// pairs of operands, the field's borders among them, end at one moment. So the
/// poll tells nothing of a secret operand that these pairs would show.
/// `HW734_S31_ECC_LEVELS_20261227`: a chip may protect the block's clock, which slows and varies
/// it. At the highest level it took up to 8.5 us from the reference and 49.9 us from the crystal,
/// on one board at one temperature. The driver does not ask for the level.
///
/// It holds for a clock of [`SLOWEST`] and above, which [`EccCurve::new`] asks of a chip at build.
const MODULAR_LOOKS: usize = 5;

/// The slowest clock that a multiplication modulo p was measured from.
pub const SLOWEST: Hertz = Hertz::constant::<40_000_000>();

/// The steps of the source that the block's clock comes from.
enum Cycles {}

/// The most of them that a calculation which raises the interrupt may take, about twice its
/// longest, a product's.
///
/// SOURCE: `HW718_S31_ECC_20261222`: a product takes 7.44 ms from 240 MHz and 44.66 ms from
/// 40 MHz, which is 1.79 million of them from either. `HW734_S31_ECC_LEVELS_20261227`: at the
/// highest protection level of the clock up to 19.3 ms and 122.4 ms, 4.6 and 4.9 million of them,
/// on one board at one temperature.
const LONGEST: Ticks<Cycles, u64> = Ticks::<Cycles, u64>::new(10_000_000);

/// The longest a calculation that raises the interrupt may take from a clock of `rate`.
const fn limit(rate: Hertz) -> Duration {
    CounterRate::new(rate).time_up(LONGEST)
}

/// No end was told within its limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Overdue;

/// What the driver waits with: the interrupt's word
/// of an end or the time of its executor, and its executor's other tasks.
pub trait Waits {
    /// Forget the ends told until now. The driver asks it before each
    /// calculation that raises the interrupt, while the interrupt is off.
    fn forget(&mut self);

    /// Until the interrupt's handler tells an end that was not forgotten, or `limit` has passed. The
    /// handler clears the block's status first. An end that is told as the limit passes counts.
    fn told(&mut self, limit: Duration) -> impl Future<Output = Result<(), Overdue>>;

    /// Let the executor's other tasks have their turn.
    fn give_way(&self) -> impl Future<Output = ()>;
}

/// What stopped the engine: the driver's record. Its asker sees that it
/// stopped and no more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EccStop {
    /// The end of a calculation was not told within its limit.
    Overdue { work: WorkMode, status: RawStatus },
    /// A multiplication modulo p did not end within its looks.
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
pub struct EccCurve<'h, S: Supply, L: Right, W: Waits, K: SettleCounter> {
    accelerator: &'h mut Ecc<S::Place, L>,
    on: S::On,
    waits: W,
    counter: K,
    /// What stopped it last; absent until it first stops.
    last_stop: Option<EccStop>,
}

impl<'h, S: Supply, L: Right, W: Waits, K: SettleCounter> EccCurve<'h, S, L, W, K> {
    /// Switch the accelerator on by `supply`, whose reset leaves the interrupt off, and erase what
    /// its memories hold. Its destructor switches it off.
    ///
    /// A chip whose clocks for it go below [`SLOWEST`] does not build.
    pub fn new(accelerator: &'h mut Ecc<S::Place, L>, supply: S, waits: W, counter: K) -> Self {
        const {
            if S::SLOWEST.get() < SLOWEST.get() {
                panic!("the wait of a multiplication holds for the chip's slowest clock");
            }
        };
        let curve = Self {
            accelerator,
            on: supply.on(),
            waits,
            counter,
            last_stop: None,
        };
        curve.accelerator.clocked(curve.on.clocked()).erase();
        curve
    }

    /// What stopped the engine last, if it ever stopped.
    pub const fn last_stop(&self) -> Option<EccStop> {
        self.last_stop
    }

    /// Accept `operation` and start it: its operands are in the block's
    /// memories, or in the procedure's, when this returns. It refuses
    /// nothing; a block that does not run shows itself at the end.
    // Into its caller, whose future the operation lies in: as a call of its own it is moved there, 404 octets.
    #[inline(always)]
    pub fn start<A>(&mut self, operation: Operation<'_, A>) -> Running<'_, A, S, L, W, K> {
        let limit = limit(self.on.rate());
        // The ECDSA block takes the accelerator from no operation. The reset
        // that ended the last one may have let it go.
        let mut accelerator = self.accelerator.clocked(self.on.clocked());
        accelerator.hold();
        let mut memories = Loading {
            accelerator,
            reset: self.on.reset_line(),
        };
        let work = match operation {
            Operation::Multiply {
                scalar,
                point,
                asked,
            } => {
                memories.load(Memory::K, scalar.octets());
                memories.load_p(point.x(), point.y());
                Work::Product(
                    memories.raise(&mut self.waits, WorkMode::PointMultiply),
                    asked,
                )
            }
            Operation::Check { x, y, asked } => {
                memories.load_p(x, y);
                Work::Check(
                    memories.raise(&mut self.waits, WorkMode::PointVerify),
                    asked,
                )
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
                Work::Sum(memories.raise(&mut self.waits, WorkMode::PointAdd), asked)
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
            waits: &mut self.waits,
            counter: &self.counter,
            limit,
            last_stop: &mut self.last_stop,
        }
    }
}

impl<'h, S: Supply, L: Right, W: Waits, K: SettleCounter> Engine for EccCurve<'h, S, L, W, K> {
    fn start<'e, A>(
        &'e mut self,
        operation: Operation<'_, A>,
    ) -> impl Future<Output = Completion<A>> + use<'e, 'h, S, L, W, K, A> {
        EccCurve::start(self, operation).ended()
    }
}

/// The accelerator while an operation's operands go into it.
struct Loading<'e, P: Placement, L, R> {
    accelerator: Clocked<'e, P, L>,
    reset: &'e R,
}

impl<'e, P, L: Right, R: ResetLine<resets::Block>> Loading<'e, P, L, R>
where
    P: Placement + ResetBy<resets::Block, R>,
{
    fn load(&mut self, memory: Memory, octets: &[u8; LEN]) {
        self.accelerator.load(memory, &words(octets));
    }

    /// The operand P.
    fn load_p(&mut self, x: &FieldElement, y: &FieldElement) {
        self.load(Memory::Px, x.octets());
        self.load(Memory::Py, y.octets());
    }

    /// Start `work` over the memories, whose end the interrupt tells.
    fn raise(self, waits: &mut impl Waits, work: WorkMode) -> Told<'e, P, L, R> {
        // The interrupt is off until `raise` turns it on.
        waits.forget();
        Told {
            raising: self.accelerator.raise(calculation(work), self.reset),
            work,
        }
    }

    /// Calculate with the end polled each time.
    fn poll(self) -> Settled<'e, P, L, R> {
        Settled {
            accelerator: self.accelerator,
            reset: self.reset,
        }
    }
}

/// `work` on P-256, modulo p.
///
/// SOURCE: `TRM_S31_V02_ECC`, 14.4.3: the constant-time mode is a
/// multiplication's of a point. `HW730_S31_ECC_SCALARS_20261228`: its time still tells of the scalar
/// by up to some 3 us of 7.4 ms, the same each time. `HW730_S31_ECC_POINTS_20261228`: it told nothing
/// of the point.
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

/// A calculation of the kind `work`, whose end the interrupt tells. The block's
/// guard ends it, whatever the block does, and erases what it leaves.
struct Told<'e, P: Placement, L: Right, R: ResetLine<resets::Block>> {
    raising: Raising<'e, P, L, R>,
    work: WorkMode,
}

/// Multiplications modulo p, whose ends are polled. Its destructor ends them as
/// that of [`Raising`] does, with no interrupt to end.
struct Settled<'e, P: Placement, L, R: ResetLine<resets::Block>> {
    accelerator: Clocked<'e, P, L>,
    reset: &'e R,
}

impl<P: Placement, L, R: ResetLine<resets::Block>> Drop for Settled<'_, P, L, R> {
    fn drop(&mut self) {
        self.reset.assert();
        self.reset.release();
        self.accelerator.erase();
    }
}

/// The calculations of one operation, and the maker of its completion.
enum Work<'e, A, P: Placement, L: Right, R: ResetLine<resets::Block>> {
    Product(Told<'e, P, L, R>, Asked<A, Multiply>),
    Check(Told<'e, P, L, R>, Asked<A, Check>),
    Sum(Told<'e, P, L, R>, Asked<A, Add>),
    Map(Settled<'e, P, L, R>, Mapping, Asked<A, Map>),
    Decompress(Settled<'e, P, L, R>, Decompression, Asked<A, Decompress>),
}

/// An operation that was started. Let go, it is stopped, and nobody is
/// answered: its owner awaits [`Self::ended`].
#[must_use = "await its end"]
pub struct Running<'e, A, S: Supply, L: Right, W: Waits, K: SettleCounter> {
    work: Work<'e, A, S::Place, L, S::Reset>,
    waits: &'e mut W,
    counter: &'e K,
    limit: Duration,
    last_stop: &'e mut Option<EccStop>,
}

impl<A, S: Supply, L: Right, W: Waits, K: SettleCounter> Running<'_, A, S, L, W, K> {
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

impl<P: Placement, L: Right, R: ResetLine<resets::Block>> Told<'_, P, L, R> {
    /// Wait for the end that the interrupt's handler tells.
    async fn end(&self, waits: &mut impl Waits, limit: Duration) -> Result<(), EccStop> {
        waits.told(limit).await.map_err(|Overdue| EccStop::Overdue {
            work: self.work,
            status: if self.raising.is_untold() {
                RawStatus::Raised
            } else {
                RawStatus::Clear
            },
        })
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

impl<'e, P: Placement, L, R: ResetLine<resets::Block>> Settled<'e, P, L, R> {
    /// The block's multiplication for one turn of a procedure.
    const fn products<'t, K: SettleCounter>(
        &'t mut self,
        counter: &'t K,
        last_stop: &'t mut Option<EccStop>,
    ) -> Products<'t, 'e, P, L, K> {
        Products {
            accelerator: &mut self.accelerator,
            counter,
            last_stop,
        }
    }
}

/// The block's multiplication modulo p.
struct Products<'t, 'e, P: Placement, L, K: SettleCounter> {
    accelerator: &'t mut Clocked<'e, P, L>,
    counter: &'t K,
    last_stop: &'t mut Option<EccStop>,
}

impl<P: Placement, L, K: SettleCounter> Products<'_, '_, P, L, K> {
    fn product(
        &mut self,
        value: &FieldElement,
        by: &FieldElement,
    ) -> Result<FieldElement, EccStop> {
        self.accelerator.load(Memory::Px, &words(value.octets()));
        self.accelerator.load(Memory::Py, &words(by.octets()));
        let polled = self.accelerator.poll(calculation(WorkMode::ModMultiply));
        let ended = (0..MODULAR_LOOKS).any(|_| {
            settle(Settle::new(MODULAR_LOOK, self.counter), || {
                polled.is_ended().then_some(())
            })
            .is_ok()
        });
        if !ended {
            return Err(EccStop::Unsettled);
        }
        let mut number = Zeroizing::new(ZERO);
        self.accelerator.read(Memory::Py, &mut number);
        element(&number).ok_or(EccStop::NoNumber {
            work: WorkMode::ModMultiply,
        })
    }
}

impl<P: Placement, L, K: SettleCounter> Modular for Products<'_, '_, P, L, K> {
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

/// The accelerator goes off: reset, its memories erased, and switched off behind it, with the guard of its supply.
impl<S: Supply, L: Right, W: Waits, K: SettleCounter> Drop for EccCurve<'_, S, L, W, K> {
    fn drop(&mut self) {
        let reset = self.on.reset_line();
        reset.assert();
        reset.release();
        self.accelerator.clocked(self.on.clocked()).erase();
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
