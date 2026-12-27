//! A level task's pend: the store of its line's pending byte by the two
//! raisers its type names, a handler above the task and a task of an
//! executor below it, all on one hart, checked at build.
//!
//! A wake from the same hart is the CLIC's pend of the woken line: the
//! chip's handle ([`PendLine`]) stores the line's pending byte with the
//! proof of the hart. The handler's raise is proven by its entry's witness
//! ([`Here`]); the task's is named by the pend's type and takes the proof
//! its hart's runtime gives it.

use core::marker::PhantomData;

use oer_portable_machine_riscv::OnHart;

use crate::{Class, Entry, Here, Line, PendFromHart1, TaskBound};

/// The pending byte of one line of hart `H`, fixed at build: the chip's
/// handle, which stores it pended with the hart's proof and reaches no
/// other line.
pub trait PendLine<const H: u8>: Sync {
    /// The line whose pending byte the handle stores.
    const LINE: u8;
    /// Store the line's pending byte as pended.
    fn pend(&self, hart: &OnHart<H>);
}

/// A handler pends the task through its witness, and a task of the
/// executor with its hart's proof:
///
/// ```
/// # oer_soc_espressif_family_interrupt_table::__fake_pend!(executor 2, keeper 3, handler 4, line 34);
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// # let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// # let timer = router.bind(tokens.timer, TimerIrq::default());
/// use core::sync::atomic::Ordering::Relaxed;
/// PEND.set(KeeperPend::new(&keeper, FakePendLine)).unwrap();
/// // The timer's vector lends its part and its witness; its handler pends.
/// let vector = INTERRUPT_TABLE.iter().find(|binding| binding.line == 21).unwrap().handler.unwrap();
/// // SAFETY: the example stands in for the timer's line.
/// unsafe { vector.enter() };
/// assert_eq!(PENDS.load(Relaxed), 1);
/// PEND.get().unwrap().from_task(&oer_portable_machine_riscv::OnHart::host());
/// assert_eq!(PENDS.load(Relaxed), 2);
/// # let _ = timer;
/// ```
///
/// The build refuses a handler that does not sit above the task:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_pend!(executor 2, keeper 3, handler 1, line 34);
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// # let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// # let timer = router.bind(tokens.timer, TimerIrq::default());
/// let _ = KeeperPend::new(&keeper, FakePendLine);
/// # let _ = timer;
/// ```
///
/// an executor that does not sit below it:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_pend!(executor 5, keeper 3, handler 4, line 34);
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// # let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// # let timer = router.bind(tokens.timer, TimerIrq::default());
/// let _ = KeeperPend::new(&keeper, FakePendLine);
/// # let _ = timer;
/// ```
///
/// a handle of another line:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_pend!(executor 2, keeper 3, handler 4, line 35);
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// # let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// # let timer = router.bind(tokens.timer, TimerIrq::default());
/// let _ = KeeperPend::new(&keeper, FakePendLine);
/// # let _ = timer;
/// ```
///
/// the pend of an entry that is no level task:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
/// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
/// # pub struct FakePendLine;
/// # impl oer_soc_espressif_family_interrupt_table::PendLine<0> for FakePendLine {
/// #     const LINE: u8 = 18;
/// #     fn pend(&self, _: &oer_portable_machine_riscv::OnHart<0>) {}
/// # }
/// # pub fn on_keeper(_: &mut KeeperPart) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// # pub fn on_pair(_: &mut PairIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// oer_soc_espressif_family_interrupt_table::interrupt_table! {
///     lines: FAKE_LINES,
///     handler_attributes: [];
///     byte: [FakeByte];
///     contexts { radio_executor: 2; keeper: 3; radio: 4; }
///     radio: RadioToken = RadioIrq => on_executor, line 17, context radio_executor, hart 0, Hardware;
///     timer: TimerToken = TimerIrq => on_timer, line 21, context radio, hart 0, Hardware;
///     // A hardware entry, not a level task, between them.
///     pair: PairToken = PairIrq => on_pair, line 18, context keeper, hart 0, Hardware;
/// }
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// let pair = router.bind(tokens.pair, PairIrq::default());
/// let _ = oer_soc_espressif_family_interrupt_table::Pend::<PairToken, TimerToken, RadioToken, FakePendLine, 0>::new(&pair, FakePendLine);
/// ```
///
/// or a raiser on another hart:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
/// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
/// # pub struct FakePendLine;
/// # impl oer_soc_espressif_family_interrupt_table::PendLine<0> for FakePendLine {
/// #     const LINE: u8 = 34;
/// #     fn pend(&self, _: &oer_portable_machine_riscv::OnHart<0>) {}
/// # }
/// # pub fn on_keeper(_: &mut KeeperPart) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// # pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// # pub fn on_pair(_: &mut PairIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// oer_soc_espressif_family_interrupt_table::interrupt_table! {
///     lines: FAKE_LINES,
///     handler_attributes: [];
///     byte: [FakeByte];
///     contexts { radio_executor: 2; keeper: 3; radio: 4; }
///     radio: RadioToken = RadioIrq => on_executor, line 17, context radio_executor, hart 1, Hardware;
///     timer: TimerToken = TimerIrq => on_timer, line 21, context radio, hart 0, Hardware;
///     keeper: KeeperToken = KeeperPart => on_keeper, line 34, context keeper, hart 0, LevelTask;
/// }
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// // The radio executor's tasks run on hart 1.
/// let _ = oer_soc_espressif_family_interrupt_table::Pend::<KeeperToken, TimerToken, RadioToken, FakePendLine, 0>::new(&keeper, FakePendLine);
/// ```
///
/// A level task above pends the level task below it from its task, with its
/// hart's proof; its entry is the pend's raiser above:
///
/// ```
/// # oer_soc_espressif_family_interrupt_table::__fake_parts!();
/// # oer_soc_espressif_family_interrupt_table::__fake_controller!();
/// # pub struct FakePendLine;
/// # pub static PENDS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// # impl oer_soc_espressif_family_interrupt_table::PendLine<0> for FakePendLine {
/// #     const LINE: u8 = 34;
/// #     fn pend(&self, _: &oer_portable_machine_riscv::OnHart<0>) {
/// #         PENDS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
/// #     }
/// # }
/// # #[derive(Default)]
/// # pub struct UpperPart;
/// # impl oer_soc_espressif_family_interrupt_table::InterruptSources for UpperPart {
/// #     const SOURCES: &'static [oer_soc_espressif_family_interrupt_table::SourceNumber] = &[];
/// # }
/// # pub fn on_keeper(_: &mut KeeperPart) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// # pub fn on_upper(_: &mut UpperPart) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
/// oer_soc_espressif_family_interrupt_table::interrupt_table! {
///     lines: FAKE_LINES,
///     handler_attributes: [];
///     byte: [FakeByte];
///     contexts { radio_executor: 2; keeper: 3; upper: 4; }
///     radio: RadioToken = RadioIrq => on_executor, line 17, context radio_executor, hart 0, Hardware;
///     keeper: KeeperToken = KeeperPart => on_keeper, line 34, context keeper, hart 0, LevelTask;
///     upper: UpperToken = UpperPart => on_upper, line 35, context upper, hart 0, LevelTask;
/// }
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// let pend = oer_soc_espressif_family_interrupt_table::Pend::<KeeperToken, UpperToken, RadioToken, FakePendLine, 0>::new(&keeper, FakePendLine);
/// pend.from_level(&oer_portable_machine_riscv::OnHart::host());
/// assert_eq!(PENDS.load(core::sync::atomic::Ordering::Relaxed), 1);
/// ```
///
/// and the build refuses the raise from a level when the raiser above is
/// a handler:
///
/// ```compile_fail,E0080
/// # oer_soc_espressif_family_interrupt_table::__fake_pend!(executor 2, keeper 3, handler 4, line 34);
/// # let mut router = oer_soc_espressif_family_interrupt_table::Router::<_, 0, _>::install(FakeController::<0>::new(), InterruptTable);
/// # let (tokens, _) = oer_soc_espressif_family_interrupt_table::__tokens!();
/// # let keeper = router.bind(tokens.keeper, KeeperPart::default());
/// # let timer = router.bind(tokens.timer, TimerIrq::default());
/// // The timer's entry is a handler: it raises through its witness alone.
/// KeeperPend::new(&keeper, FakePendLine).from_level(&oer_portable_machine_riscv::OnHart::host());
/// # let _ = timer;
/// ```
///
/// Level task `T`'s pend, by its two raisers: entry `R` above `T` (a
/// handler, its raise proven by its witness, [`Pend::from_handler`], or a
/// level task, its raise from its task, [`Pend::from_level`]) and a task of
/// the executor whose entry is `X`, below `T` (its raise named here,
/// [`Pend::from_task`]). A task of hart 1 pends it too ([`Pend::from_hart_1`]). `T`, `R` and `X` on hart `H`, and `L` the handle
/// of `T`'s line. Checked at build ([`Pend::new`]).
pub struct Pend<T, R, X, L, const H: u8> {
    line: L,
    _raisers: PhantomData<Raisers<T, R, X>>,
}

/// A pend's three entries: the task it wakes, the handler above it and the
/// executor below it.
type Raisers<T, R, X> = fn() -> (T, R, X);

impl<T, R, X, L, const H: u8> core::fmt::Debug for Pend<T, R, X, L, H> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Pend")
    }
}

impl<T: Entry, R: Entry, X: Entry, L: PendLine<H>, const H: u8> Pend<T, R, X, L, H> {
    /// The pend of `T`'s line through `line`, with the proof that `T` is
    /// bound. The build checks that `T` is a level task of hart `H` on
    /// `line`'s line, the handler `R` sits strictly above it and the
    /// executor `X` strictly below it, both on hart `H`.
    pub const fn new(_bound: &Line<T>, line: L) -> Self {
        Self::checked(line)
    }

    /// The pend of `T`'s line through `line`, with the proof that the
    /// router bound `T`'s line as a task's ([`TaskBound`]); the same build
    /// checks as [`Self::new`].
    pub const fn of_task(_bound: &TaskBound<T>, line: L) -> Self {
        Self::checked(line)
    }

    const fn checked(line: L) -> Self {
        const {
            if !matches!(T::CLASS, Class::LevelTask) {
                panic!("a pend wakes a level task's line")
            }
            if T::HART != H || R::HART != H || X::HART != H {
                panic!("a level task and its raisers share its hart")
            }
            if L::LINE != T::LINE {
                panic!("a pend's handle stores its task's line")
            }
            if R::LEVEL <= T::LEVEL {
                panic!("a pending handler sits above its level task")
            }
            if X::LEVEL >= T::LEVEL {
                panic!("a pending task's executor sits below its level task")
            }
        };
        Self {
            line,
            _raisers: PhantomData,
        }
    }

    /// Pend the task from its handler, the raise its entry's witness
    /// proves.
    #[inline(always)]
    pub fn from_handler(&self, here: &Here<'_, R>) {
        self.line.pend(&here.on_hart::<H>());
    }

    /// Pend the task from the task of the level task `R` above it, with
    /// its hart's proof. The build checks that `R` is a level task; that it
    /// sits above `T` on hart `H` is [`Self::new`]'s check.
    #[inline(always)]
    pub fn from_level(&self, hart: &OnHart<H>) {
        const {
            if !matches!(R::CLASS, Class::LevelTask) {
                panic!("a raise from a level is a level task's")
            }
        };
        self.line.pend(hart);
    }

    /// Pend the task from a task of the executor `X`, with its hart's
    /// proof.
    #[inline(always)]
    pub fn from_task(&self, hart: &OnHart<H>) {
        self.line.pend(hart);
    }
}

impl<T: Entry, R: Entry, X: Entry, L: PendFromHart1> Pend<T, R, X, L, 0> {
    /// Pend the task of hart 0 from a task of hart 1, whose level there holds nothing off here.
    #[inline(always)]
    pub fn from_hart_1(&self, hart: &OnHart<1>) {
        self.line.pend_from_hart_1(hart);
    }
}
