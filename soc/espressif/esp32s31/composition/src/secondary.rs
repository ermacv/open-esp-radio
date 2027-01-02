//! Hart 1: its bring-up by the image's start, and the runs a program lends it.
//!
//! Two levels with two owners. **Hart 1 is up** for as long as the image lives: the
//! image's start brings it up ([`Chip::adopt_both`](crate::start::Chip::adopt_both)), under
//! a boot deadline, and whatever the hardware may refuse is refused there. Its root then
//! rests: interrupts masked, it looks for work and waits for its own software line.
//!
//! **A run** is the program's: [`Hart1`] is hart 1 at rest, and [`Hart1::run`] has it do
//! the program's `main` for it with what it is lent. There is nothing to refuse. What that
//! gives, [`Hart1Running`], is the hart that runs, which has nothing but its end: hart 1
//! at rest again, with what was lent. A program names its side once, by
//! [`second!`](crate::second).
//!
//! ```ignore
//! oer_soc_espressif_esp32s31_composition::second!(Second: Lent => second, table InterruptTable);
//!
//! fn second(hart: &mut OnHart1<'_, Second>, (alarm, parts): Lent) -> Lent {
//!     let waits = Waits::new();
//!     let own = alarm.waits(&waits);
//!     pinned!(work = work(own.timer(), parts));
//!     let alarm = hart.run(own, Root::new(work));
//!     (alarm, parts)
//! }
//! ```
//!
//! What crosses between the harts are lines and devices too, which the words of the
//! exchange do not order: they order memory alone (RISC-V unprivileged ISA 20260120,
//! 12.1.1 and 37.1.4.2). So the giver's full fence stands before each crossing and the
//! taker's after it, both ways.

#[cfg(target_arch = "riscv32")]
use oer_portable_machine_riscv::{OnHart, fence};
#[cfg(target_arch = "riscv32")]
use oer_portable_memory_hand_over::{
    AtomicWaker,
    exchange::{Answering, Asked, Asking, Exchange, LetGo},
};
#[cfg(target_arch = "riscv32")]
use oer_portable_memory_placement::Place;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{bus_monitor::Counters, system_timer},
    system::root::{Hart1Mail, Hart1Parts, Hart1Work},
};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_esp32s31_platform::{
    Hart, Hart1Controller, Hart1Grant, LineEnable, Port,
    cores::{Cores, CoresError},
    software_interrupt::FromCpu1Irq,
};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_interrupt_table::{Entry, Line, Rests, Rows, Table};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_platform_executor::{
    Alarm, Executor, HartAlarm, Looked, OwnLine, Raise, Roots, WaitsBy, Wake,
};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_platform_runtime::{
    Adopted, LaunchFailure, LaunchWaits, Mailbox, SecondaryHandoff,
};

#[cfg(target_arch = "riscv32")]
use oer_ip_espressif_systimer_access_order::AlarmPart;

#[cfg(target_arch = "riscv32")]
use crate::{Esp32s31, start::SystemClock};

/// The boot deadline of a secondary hart's launch, from the release to its
/// ready report: well below the RTC watchdog the runtime armed.
#[cfg(target_arch = "riscv32")]
pub const LAUNCH_BUDGET: oer_soc_espressif_family_boot::wait::BootBudget =
    match oer_soc_espressif_family_boot::wait::BootBudget::below(
        oer_portable_time_values::Duration::from_millis(100),
        oer_soc_espressif_esp32s31_drivers_watchdog::RTC_WATCHDOG_BUDGET,
    ) {
        Some(budget) => budget,
        None => panic!("the launch budget lies below the RTC watchdog"),
    };

/// From the release to the entry's report (`secondary-entered`).
///
/// SOURCE: HW_S31_HART1_ENTRY_20261031: 5952 CPU cycles from the release to
/// the probe entry's last marker through the ROM `main` path, which includes
/// the whole entry and a CSR snapshot; this bound is over a thousand times
/// longer.
#[cfg(target_arch = "riscv32")]
pub const LAUNCH_ENTERED_WAIT: oer_soc_espressif_family_boot::wait::BootWait = const {
    match oer_soc_espressif_family_boot::wait::BootWait::new(
        "secondary-entered",
        oer_portable_time_values::Duration::from_millis(10),
    ) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// From the acknowledgement to the hart's ready report (`secondary-ready`):
/// the PMA program and the exception path's installation.
///
/// SOURCE: the same E1 measurement.
#[cfg(target_arch = "riscv32")]
pub const LAUNCH_READY_WAIT: oer_soc_espressif_family_boot::wait::BootWait = const {
    match oer_soc_espressif_family_boot::wait::BootWait::new(
        "secondary-ready",
        oer_portable_time_values::Duration::from_millis(50),
    ) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

#[cfg(target_arch = "riscv32")]
const _: () = {
    if !LAUNCH_BUDGET.admits(LAUNCH_ENTERED_WAIT) || !LAUNCH_BUDGET.admits(LAUNCH_READY_WAIT) {
        panic!("each launch wait fits the launch budget");
    }
};

/// A timer that hart 1's [`Own`](oer_soc_espressif_family_platform_executor::Own) lends its
/// tasks.
#[cfg(target_arch = "riscv32")]
pub type Timer<'t> = oer_soc_espressif_family_platform_executor::Timer<'t, Esp32s31, 1>;
/// The part of the table's row of hart 1's own line.
#[cfg(target_arch = "riscv32")]
pub type Wake1 = Wake<Esp32s31, 1, FromCpu1Irq>;
/// The part of the table's row of hart 1's alarm, by comparator `P`.
#[cfg(target_arch = "riscv32")]
pub type Alarm1<P> = Alarm<Esp32s31, 1, P>;

/// Why hart 1 is not up: what its launch did not see the hardware do.
#[cfg(target_arch = "riscv32")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hart1Failure(pub LaunchFailure<CoresError>);

#[cfg(target_arch = "riscv32")]
impl Hart1Failure {
    /// Record the failure and reset the chip: a released hart is not
    /// confirmed held again.
    pub fn reset(self) -> ! {
        self.0.reset::<Port>()
    }
}

/// What crosses to hart 1 and back: a question is what it is lent, the answer the same.
#[cfg(target_arch = "riscv32")]
#[doc(hidden)]
pub type Work<S> = Exchange<<S as Second>::Lent, <S as Second>::Lent, Raise<Esp32s31, 1>>;

/// It with nothing in work. Hart 1 is told by its own line, hart 0's asking task by its
/// waker: neither interrupts the other.
#[cfg(target_arch = "riscv32")]
#[doc(hidden)]
pub const fn work<S: Second>() -> Work<S> {
    Exchange::with_notifies(Raise::new(), AtomicWaker::new())
}

/// A program's side of hart 1, which [`second!`](crate::second) declares: its `main`
/// there, what that is lent, and the statics between the harts.
#[cfg(target_arch = "riscv32")]
pub trait Second: Sized + 'static {
    /// Hart 1, which the image declares and so has an entry for.
    #[doc(hidden)]
    type Hart: oer_soc_espressif_family_platform_runtime::secondary::Entry;
    /// The program's interrupt table, with hart 1's own line.
    type Table: Rests<1, Token: Entry<Part = Wake1, Byte = LineEnable<1>>>;
    /// What a run is lent, and gives back.
    type Lent: Send + 'static;
    #[doc(hidden)]
    fn main(hart: &mut OnHart1<'_, Self>, lent: Self::Lent) -> Self::Lent;
    #[doc(hidden)]
    fn work() -> &'static Place<Hart1Work, Work<Self>>;
    #[doc(hidden)]
    fn mailbox() -> &'static Mailbox<Hart1Mail, Hart1Grant, Up<Self>>;
}

/// The token of the own line of hart 1 in `S`'s table.
#[cfg(target_arch = "riscv32")]
type Own<S> = <<S as Second>::Table as Rests<1>>::Token;

/// What hart 1's root is handed at the bring-up: its own line, installed and bound, and
/// its end of the work.
#[cfg(target_arch = "riscv32")]
#[doc(hidden)]
pub struct Up<S: Second> {
    line: OwnLine<Esp32s31, 1>,
    wake: Line<Own<S>>,
    work: Answering<'static, S::Lent, S::Lent, Raise<Esp32s31, 1>>,
}

/// Hart 1 at rest: it is up, and runs nothing. It stays on hart 0.
#[cfg(target_arch = "riscv32")]
#[must_use = "a program that lets hart 1 go cannot run on it any more"]
pub struct Hart1<S: Second> {
    asking: Asking<'static, S::Lent, S::Lent, Raise<Esp32s31, 1>>,
    rows: Rows<Hart1Controller, 1, S::Table>,
}

#[cfg(target_arch = "riscv32")]
impl<S: Second> Hart1<S> {
    /// The hart's rows of the interrupt table: a program binds them once, on hart 0, and
    /// lends the lines to its runs.
    pub const fn rows(&self) -> &Rows<Hart1Controller, 1, S::Table> {
        &self.rows
    }

    /// Where the hart is while it lives, by its recorder, which its launch switched on: for a
    /// sampler on hart 0.
    pub const fn counter(&self, counters: Counters) -> Hart1Counter {
        Hart1Counter(counters)
    }

    /// The alarm of the hart's executor, by a comparator of the started time, whose row of the
    /// table is `token`'s: bound here, on hart 0, once, and lent to the runs.
    pub fn alarm<A, P>(
        &self,
        clock: SystemClock,
        token: A,
        alarm: system_timer::Alarm<P>,
    ) -> HartAlarm<Esp32s31, 1, A>
    where
        A: Entry<Table = S::Table, Part = Alarm1<P>, Byte = LineEnable<1>>,
        P: AlarmPart,
    {
        let line = self.rows.bind(token, Alarm::of(alarm.interrupt));
        HartAlarm::of(clock, line, alarm.target)
    }

    /// The hart whose run is over, and what it was lent.
    fn back(
        came: Result<S::Lent, LetGo<S::Lent>>,
        asking: Asking<'static, S::Lent, S::Lent, Raise<Esp32s31, 1>>,
        rows: Rows<Hart1Controller, 1, S::Table>,
    ) -> (Self, S::Lent) {
        // The taker's: hart 1's accesses to what it was lent before this hart's.
        fence();
        // Hart 1 gives back what it was lent by its answer, and by nothing else: its rest never
        // ends, and answers in the stretch that takes the question. Either way it is all here.
        let lent = came.unwrap_or_else(|LetGo(lent)| lent);
        (Self { asking, rows }, lent)
    }

    /// Have hart 1 run the program's `main` for it with `lent`.
    pub fn run(self, lent: S::Lent) -> Hart1Running<S> {
        let Self { asking, rows } = self;
        // The giver's: this hart's accesses to what it lends, a device's too, before the
        // hart that takes it goes on.
        fence();
        Hart1Running {
            asked: asking.ask(lent),
            rows,
        }
    }
}

/// The program counter of hart 1, which is up ([`Hart1::counter`]), read from hart 0.
#[cfg(target_arch = "riscv32")]
pub struct Hart1Counter(Counters);

#[cfg(target_arch = "riscv32")]
impl Hart1Counter {
    /// Where the hart is now, in a run or at rest.
    pub fn now(&self) -> u32 {
        self.0.of(Hart::H1)
    }
}

/// Hart 1 while it runs. It has nothing but its end; let go, the run goes on for the
/// program's life.
#[cfg(target_arch = "riscv32")]
#[must_use = "the end of the run gives hart 1 back"]
pub struct Hart1Running<S: Second> {
    asked: Asked<'static, S::Lent, S::Lent, Raise<Esp32s31, 1>>,
    rows: Rows<Hart1Controller, 1, S::Table>,
}

#[cfg(target_arch = "riscv32")]
impl<S: Second> Hart1Running<S> {
    /// Wait until the run has ended, without taking its end: a task that waits for its
    /// deadline beside it takes the end by [`Self::try_ended`]. Let go, it has taken
    /// nothing.
    pub async fn arrived(&mut self) {
        self.asked.arrived().await;
    }

    /// Hart 1 at rest and what it was lent, if the run has ended.
    ///
    /// # Errors
    /// It runs still.
    pub fn try_ended(self) -> Result<(Hart1<S>, S::Lent), Self> {
        let Self { asked, rows } = self;
        match asked.try_answered() {
            Ok((came, asking)) => Ok(Hart1::back(came, asking, rows)),
            Err(asked) => Err(Self { asked, rows }),
        }
    }

    /// Hart 1 at rest and what it was lent, once the run has ended.
    pub async fn ended(self) -> (Hart1<S>, S::Lent) {
        let Self { asked, rows } = self;
        let (came, asking) = asked.answered().await;
        Hart1::back(came, asking, rows)
    }
}

/// Hart 1 in a run, on the hart itself: its interrupts are masked but while
/// [`run`](Self::run) runs.
#[cfg(target_arch = "riscv32")]
pub struct OnHart1<'r, S: Second> {
    adopted: &'r mut Adopted<Hart1Controller, S::Table, 1>,
    executor: &'r mut Executor<Esp32s31, 1>,
}

#[cfg(target_arch = "riscv32")]
impl<S: Second> OnHart1<'_, S> {
    /// The proof that this code runs on hart 1, by which it opens the lines it was lent.
    pub fn on_hart(&self) -> OnHart<1> {
        self.adopted.parts().0.on_hart()
    }

    /// Run `roots` until each has finished, by `waits`: the hart's
    /// [`Own`](oer_soc_espressif_family_platform_executor::Own), whose alarm it gives back, or
    /// [`NoWaits`](oer_soc_espressif_family_platform_executor::NoWaits).
    pub fn run<D: WaitsBy<Esp32s31, 1>, R: Roots>(&mut self, waits: D, roots: R) -> D::Rest {
        let Self { adopted, executor } = self;
        adopted.enabled(|hart| executor.run_to_end(hart, waits, roots))
    }
}

/// Bring hart 1 up, under a deadline of its own on `clock`: it rests as this returns.
///
/// # Errors
///
/// [`Hart1Failure`]; the start resets the chip ([`Hart1Failure::reset`]).
#[cfg(target_arch = "riscv32")]
pub(crate) fn bring_up<S: Second>(
    parts: Hart1Parts,
    own: <S::Table as Table>::Own,
    cores: &mut Cores,
    clock: &impl oer_portable_time_contracts_clock::Clock<oer_soc_espressif_family_boot::wait::Boot>,
) -> Result<Hart1<S>, Hart1Failure> {
    let Hart1Parts {
        permit,
        line,
        irq,
        mail,
        work,
    } = parts;
    let rows = permit.rows();
    let (asking, answering) = S::work().take(work).split();
    let up = Up {
        // Installed before the hart is released, so that no question is asked of a line
        // nobody can raise.
        line: OwnLine::<Esp32s31, 1>::new(line),
        wake: rows.bind(<S::Table as Rests<1>>::rest(own), Wake::of(irq)),
        work: answering,
    };
    let deadline = oer_soc_espressif_family_boot::wait::BootDeadline::start(clock, LAUNCH_BUDGET);
    oer_soc_espressif_family_platform_runtime::launch::<Port, _, S::Hart, _, _>(
        cores,
        permit,
        &deadline,
        LaunchWaits {
            entered: LAUNCH_ENTERED_WAIT,
            ready: LAUNCH_READY_WAIT,
        },
        (S::mailbox(), mail),
        up,
    )
    .map_err(Hart1Failure)?;
    Ok(Hart1 { asking, rows })
}

/// Hart 1's root, for as long as the image lives: its interrupt context made once, every
/// row of its table written and its own line open, then the rest, out of which each
/// question is a run.
#[cfg(target_arch = "riscv32")]
#[doc(hidden)]
pub fn rest<S: Second>(handoff: SecondaryHandoff<Port, 1>, up: Up<S>, table: S::Table) -> ! {
    let Up {
        line,
        wake,
        mut work,
    } = up;
    let mut adopted = handoff.adopt(table);
    let mut executor = line.executor(adopted.parts().0, wake);
    executor.rest(|executor| {
        let Some(reply) = work.try_next() else {
            return Looked::Nothing;
        };
        reply.answer(|lent| {
            // The taker's: hart 0's accesses to what it lent before this hart's.
            fence();
            let lent = S::main(
                &mut OnHart1 {
                    adopted: &mut adopted,
                    executor,
                },
                lent,
            );
            // The giver's: this hart's accesses to what it was lent before hart 0 goes on.
            fence();
            (lent, ())
        });
        Looked::Worked
    })
}

/// Declare a program's side of hart 1 ([`Second`](crate::secondary::Second)): its name, what a
/// run is lent, its `main` and the program's interrupt table, whose row of class `Rest`
/// for hart 1 is the hart's own line. An image declares one, and its harts
/// (`[package.metadata.open-radio] harts`).
#[macro_export]
macro_rules! second {
    ($(#[$meta:meta])* $vis:vis $second:ident: $lent:ty => $main:path, table $table:path) => {
        $(#[$meta])*
        $vis struct $second;
        const _: () = {
            $crate::secondary::__second::secondary_entry!(
                1,
                HART1 by $crate::secondary::__second::Hart1Mail: $crate::secondary::__second::Port,
                $crate::secondary::Up<$second> => __rest
            );
            fn __rest(
                handoff: $crate::secondary::__second::SecondaryHandoff<
                    $crate::secondary::__second::Port,
                    1,
                >,
                up: $crate::secondary::Up<$second>,
            ) -> ! {
                $crate::secondary::rest::<$second>(handoff, up, $table)
            }
            $crate::secondary::__second::placed_static! {
                /// What crosses between the harts lies in SRAM.
                static WORK: $crate::secondary::__second::Place<
                    $crate::secondary::__second::Hart1Work,
                    $crate::secondary::Work<$second>,
                > = $crate::secondary::__second::Place::new($crate::secondary::work::<$second>()), in critical_data "hart1_work";
            }
            impl $crate::secondary::Second for $second {
                type Hart = $crate::secondary::__second::SecondaryHart<1>;
                type Table = $table;
                type Lent = $lent;
                fn main(
                    hart: &mut $crate::secondary::OnHart1<'_, Self>,
                    lent: $lent,
                ) -> $lent {
                    $main(hart, lent)
                }
                fn work() -> &'static $crate::secondary::__second::Place<
                    $crate::secondary::__second::Hart1Work,
                    $crate::secondary::Work<Self>,
                > {
                    &WORK
                }
                fn mailbox() -> &'static $crate::secondary::__second::Mailbox<
                    $crate::secondary::__second::Hart1Mail,
                    $crate::secondary::__second::Hart1Grant,
                    $crate::secondary::Up<Self>,
                > {
                    &HART1
                }
            }
        };
    };
}

/// What [`second!`](crate::second) names.
#[cfg(target_arch = "riscv32")]
#[doc(hidden)]
pub mod __second {
    pub use oer_portable_memory_placement::Place;
    pub use oer_soc_espressif_esp32s31_hal::system::root::{Hart1Mail, Hart1Work};
    pub use oer_soc_espressif_esp32s31_platform::{Hart1Grant, Port};
    pub use oer_soc_espressif_family_platform_runtime::{
        Mailbox, SecondaryHandoff, placed_static, secondary::SecondaryHart, secondary_entry,
    };
}
