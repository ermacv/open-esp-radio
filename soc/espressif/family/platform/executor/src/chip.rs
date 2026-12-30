//! Chip access for the executor through its binding: the blocks, source
//! identities and reads of the platform port ([`ExecutorPlatform`]) the
//! binding names, the port's hart geometry and architectural CSR
//! instructions.

pub(crate) use crate::binding::Binding;

use crate::task::WakingHart;
use crate::{
    SoftwareInterrupt,
    timer::{Counts, SystemClock},
};
#[cfg(any(oer_trace, oer_cpu_load))]
use oer_ip_espressif_systimer_access_order as system_timer;
#[cfg(target_arch = "riscv32")]
use oer_portable_machine_riscv::OnHart;
use oer_portable_machine_riscv::clic::HartLevel;
use oer_soc_espressif_family_contracts_platform::{
    BOOT_HART, ExecutorPlatform, Hart, HartLine, InvalidHart,
};
use oer_soc_espressif_family_interrupt_table::SourceNumber;
use oer_soc_espressif_family_platform_runtime::{HARTS_RUN, HartsRun};

use crate::software_line::{SoftwareLine, serve};

/// The port of binding `B`.
pub(crate) type PortOf<B> = <B as Binding>::Port;

/// The software interrupts an executor can own.
pub(crate) const SOFTWARE_INTERRUPT_COUNT: usize = crate::task::EXECUTORS;

/// The hart the architectural ID names. An ID no word of 32 bits holds names none.
#[inline(always)]
fn running_hart() -> Result<Hart, InvalidHart> {
    Hart::new(u32::try_from(oer_portable_machine_riscv::hart_id()).unwrap_or(u32::MAX))
}

/// The hart running the caller, for who holds nothing that says it. An image of the boot hart alone asks nothing.
#[inline(always)]
pub(crate) fn current_hart<B: Binding>() -> Hart {
    match HARTS_RUN {
        HartsRun::BootAlone => BOOT_HART,
        HartsRun::More => match running_hart() {
            Ok(hart) => hart,
            Err(_fault) => invalid_hart::<B>(),
        },
    }
}

/// The hart of executor `SWI`, which is its own by the token its run takes.
pub(crate) const fn hart_of<const SWI: u8>() -> Hart {
    const {
        match Hart::new(SWI as u32) {
            Ok(hart) => hart,
            Err(_) => panic!("an executor's hart is one of the chip's"),
        }
    }
}

/// The hart running the caller, with its proof: a waker carries none.
pub(crate) fn waking_hart<B: Binding>() -> WakingHart {
    #[cfg(target_arch = "riscv32")]
    {
        if let Ok(hart) = OnHart::<0>::check() {
            return WakingHart::Hart0(hart);
        }
        if let HartsRun::More = HARTS_RUN
            && let Ok(hart) = OnHart::<1>::check()
        {
            return WakingHart::Hart1(hart);
        }
    }
    // Another ID names no hart. No chip binding runs on the host either: that arm only lets host
    // builds type-check the binding.
    invalid_hart::<B>()
}

/// The ID names no hart: no executor or register owner is released on this path.
#[cold]
fn invalid_hart<B: Binding>() -> ! {
    // HW_PANIC_SOURCE: invalid-hart
    // The existing fatal path retains InvalidHart's full raw ID.
    #[cfg(target_arch = "riscv32")]
    {
        oer_soc_espressif_family_platform_runtime::fatal::reset_recording::<PortOf<B>, _>(|_, _| ())
    }
    // Host type checks have no reset hardware or retained boot record.
    #[cfg(not(target_arch = "riscv32"))]
    {
        <PortOf<B> as oer_soc_espressif_family_contracts_platform::Platform>::fatal(|_| ())
    }
}

/// The hart running the caller, when the architectural ID names one: the
/// lookup of the execution contexts, which name no binding.
#[inline(always)]
pub(crate) fn checked_hart() -> Option<Hart> {
    running_hart().ok()
}

/// The interrupt level the caller runs at: the CLIC's `mintstatus.mil`,
/// which the hart raises on a trap's entry to the taken interrupt's level
/// and restores on its return; 0 in thread mode. The core takes interrupts
/// through a CLIC.
#[inline(always)]
pub(crate) fn interrupt_level() -> HartLevel {
    let status = oer_portable_machine_riscv::read_mintstatus();
    oer_portable_machine_riscv::clic::mil(status)
}

/// Have every context find the counter of a started timer, for the one right to its cell.
pub fn publish_counter<B: Binding>(
    counter: <PortOf<B> as ExecutorPlatform>::Counter,
    right: <PortOf<B> as ExecutorPlatform>::CounterRight,
) -> SystemClock<B> {
    SystemClock::of(B::storage().counter.publish(right, counter))
}

/// How long the counter has counted, for a record whose writer has no clock: nothing before the
/// timer is started.
#[cfg(any(oer_trace, oer_cpu_load))]
#[inline(never)]
pub(crate) fn counted<B: Binding>() -> oer_portable_time_values::Duration {
    use system_timer::CounterLatch;
    B::storage()
        .counter
        .get()
        .map_or(oer_portable_time_values::Duration::ZERO, |counter| {
            <B as Counts>::Counter::RATE.counted(system_timer::count(counter))
        })
}

impl<B: Binding> Counts for B {
    type Counter = <PortOf<B> as ExecutorPlatform>::Counter;
}

pub(crate) const fn software_interrupt_source<P: ExecutorPlatform>(
    swi: SoftwareInterrupt,
) -> SourceNumber {
    match swi {
        SoftwareInterrupt::Zero => P::SOURCE0,
        SoftwareInterrupt::One => P::SOURCE1,
    }
}

pub(crate) fn wait_for_interrupt<B: Binding, const SWI: u8>() {
    if !PortOf::<B>::debugger_connected(hart_of::<SWI>()) {
        #[cfg(any(oer_trace, oer_cpu_load))]
        let started = counted::<B>();
        oer_portable_machine_riscv::wait_for_interrupt();
        #[cfg(any(oer_trace, oer_cpu_load))]
        let ended = counted::<B>();
        // The hart's idle account (`cpu-load`): this wait's span.
        #[cfg(oer_cpu_load)]
        hart_of::<SWI>()
            .at(&crate::IDLE)
            .record(ended.saturating_sub(started));
        #[cfg(oer_trace)]
        {
            let observer = B::observer();
            let swi = const { SoftwareInterrupt::constant::<SWI>() };
            let hart = hart_of::<SWI>().index();
            // Publish both edges after the wait, while still masked: observer
            // work is busy time, and the waking handler has not run yet.
            oer_portable_records_contracts_observer::observe!(
                observer,
                crate::observation::Activity::new(
                    started,
                    swi,
                    hart,
                    interrupt_level(),
                    crate::observation::Phase::IdleStart
                )
            );
            oer_portable_records_contracts_observer::observe!(
                observer,
                crate::observation::Activity::new(
                    ended,
                    swi,
                    hart,
                    interrupt_level(),
                    crate::observation::Phase::IdleEnd
                )
            );
        }
    }
}

/// Give the raisers of an executor its line, lowered, for the one right to its cell.
macro_rules! install_line {
    ($install:ident, $cell:ident, $line:ident, $right:ident) => {
        pub(crate) fn $install<B: Binding>(
            HartLine { line, right }: HartLine<
                <PortOf<B> as ExecutorPlatform>::$line,
                <PortOf<B> as ExecutorPlatform>::$right,
            >,
        ) {
            line.lower();
            B::storage().$cell.fill(right, line);
        }
    };
}
install_line!(install_line_0, line0, Line0, Line0Right);
install_line!(install_line_1, line1, Line1, Line1Right);

/// Raise software interrupt `swi` after the caller's published facts
/// (`fence w, o`, then the raise: [`SoftwareLine::raise`]); a line no executor took yet
/// has no handler to run, so nothing is raised. The raiser may run on
/// another hart than the line's handler. Never panics.
#[inline(always)]
pub(crate) fn raise_interrupt<B: Binding>(swi: SoftwareInterrupt) {
    let storage = B::storage();
    match swi {
        SoftwareInterrupt::Zero => {
            if let Some(line) = storage.line0.get() {
                line.raise();
            }
        }
        SoftwareInterrupt::One => {
            if let Some(line) = storage.line1.get() {
                line.raise();
            }
        }
    }
}

/// One handler round of software interrupt `swi`: lower its line, fence
/// (`fence o, rw`), then take the work (`drain`), so a raise during the work
/// runs another round and the work a raise announced is visible. Only
/// an installed line's handler runs, since only an installed line is raised
/// and routed. Never panics.
#[inline(always)]
pub(crate) fn serve_interrupt<B: Binding, R>(
    swi: SoftwareInterrupt,
    drain: impl FnOnce() -> R,
) -> R {
    let storage = B::storage();
    match swi {
        SoftwareInterrupt::Zero => match storage.line0.get() {
            Some(line) => serve(line, drain),
            None => drain(),
        },
        SoftwareInterrupt::One => match storage.line1.get() {
            Some(line) => serve(line, drain),
            None => drain(),
        },
    }
}
