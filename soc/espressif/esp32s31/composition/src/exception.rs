//! A CPU exception's interrupt observations, retained for the next boot.
//!
//! The runtime's exception path (`oer_soc_espressif_family_platform_runtime::trap::handle`)
//! retains the trap frame first, before it stops the other hart: `mcause`,
//! `mepc`, `mtval`, `ra`, `sp` and `mscratch` as the trap left them, which
//! the next boot reports as `fatal_exception`. [`capture`], the image's
//! exception hook, runs after that stop and adds what the trap frame cannot
//! hold: the hart's pending sources, its trap vector registers and, when the
//! trap is an interrupt of a line without a handler, the sources routed to
//! that line and the line's state. These are read after the trap, under the
//! stop, never at the trap's instant: a source may have become pending, or
//! a route changed, in between. The record states whether the stop held;
//! without it, routes and the line are not read.
//!
//! They are the supplement of the exception's own record: written beside it and read with
//! it, so they are never another trap's. A hook that faults before they are whole leaves
//! the record without them.
//!
//! Every step is a register read through a typed accessor or a bounded
//! copy, without allocation, waiting or a panic path, so the hook stays a
//! short leaf of the fatal path. The next boot prints them inside the runtime's one report
//! of the record ([`report_beside`]), which clears both only when every line was taken.

#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_records_diagnostics::Note;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_interrupt_table::SourceNumber;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_platform_runtime::adoption::Refused;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_platform_runtime::{retained_fault::Claim, starts::Start, trap};

pub use oer_soc_espressif_esp32s31_hal::system::platform::interrupt_controller::SOURCE_WORDS;
const _: () = if SOURCE_WORDS * 32 > u16::MAX as usize + 1 {
    panic!("every source number the words hold fits a u16");
};

#[cfg(any(test, target_arch = "riscv32"))]
/// [`Payload::flags`]: the other hart was stopped for the reads.
const STOPPED: u32 = 1 << 0;
#[cfg(any(test, target_arch = "riscv32"))]
/// [`Payload::flags`]: the trap is an interrupt and `vector` is its line.
const INTERRUPT: u32 = 1 << 1;

/// What the exception hook read after the trap.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Observed {
    /// Whether the fatal path stopped the other hart before the reads.
    pub stopped: bool,
    /// `mtvec` and `mtvt` as read.
    pub mtvec: u32,
    pub mtvt: u32,
    /// The sources pending on this hart, one bit each.
    pub pending: [u32; SOURCE_WORDS],
    /// For an interrupt of a line without a handler: the line and what was
    /// routed to it.
    pub line: Option<LineView>,
}

/// An interrupt line as read after the trap.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LineView {
    /// The line's number (`mcause`'s code).
    pub vector: u16,
    /// The handler address `mtvt` holds for it.
    pub slot: u32,
    /// The line's CLIC word as the hardware has it (`clicintip`,
    /// `clicintie`, `clicintattr`, `clicintctl`); zero when nothing is
    /// routed to the line or the stop failed.
    pub state: u32,
    /// The sources routed to the line on this hart.
    pub routed: [u32; SOURCE_WORDS],
}

#[cfg(any(test, target_arch = "riscv32"))]
use payload::Payload;

/// The retained words, in a module of their own: the derive's expansion is
/// the one place its lint attribute covers.
#[cfg(any(test, target_arch = "riscv32"))]
#[expect(
    clippy::disallowed_macros,
    reason = "bytemuck's derive asserts the layout at build time"
)]
mod payload {
    use super::SOURCE_WORDS;

    /// The retained words, in order.
    #[derive(Clone, Copy, bytemuck::AnyBitPattern, bytemuck::NoUninit)]
    #[repr(C)]
    pub(super) struct Payload {
        pub(super) flags: u32,
        pub(super) mtvec: u32,
        pub(super) mtvt: u32,
        pub(super) vector: u32,
        pub(super) slot: u32,
        pub(super) state: u32,
        pub(super) pending: [u32; SOURCE_WORDS],
        pub(super) routed: [u32; SOURCE_WORDS],
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
impl Observed {
    fn payload(&self) -> Payload {
        let line = self.line.unwrap_or_default();
        Payload {
            flags: (if self.stopped { STOPPED } else { 0 })
                | (if self.line.is_some() { INTERRUPT } else { 0 }),
            mtvec: self.mtvec,
            mtvt: self.mtvt,
            vector: u32::from(line.vector),
            slot: line.slot,
            state: line.state,
            pending: self.pending,
            routed: line.routed,
        }
    }

    /// The observations a supplement's `octets` hold; `None` for others' or with unknown
    /// flags.
    fn of(octets: &[u8]) -> Option<Self> {
        let payload: Payload = bytemuck::try_pod_read_unaligned(octets).ok()?;
        if payload.flags & !(STOPPED | INTERRUPT) != 0 {
            return None;
        }
        let line = if payload.flags & INTERRUPT != 0 {
            Some(LineView {
                vector: u16::try_from(payload.vector).ok()?,
                slot: payload.slot,
                state: payload.state,
                routed: payload.routed,
            })
        } else {
            None
        };
        Some(Self {
            stopped: payload.flags & STOPPED != 0,
            mtvec: payload.mtvec,
            mtvt: payload.mtvt,
            pending: payload.pending,
            line,
        })
    }
}

/// The image's exception hook: read the observations and write them beside the exception's
/// record, if there is one; the runtime's fatal reset follows.
#[cfg(target_arch = "riscv32")]
pub fn capture(
    _: &Claim<'_>,
    frame: &trap::TrapFrame,
    stop: Result<
        &oer_soc_espressif_esp32s31_hal::system::cores::StopTheWorld<'_>,
        oer_soc_espressif_esp32s31_hal::system::cores::StopError,
    >,
    beside: &mut trap::Beside<'_>,
) {
    beside.supplement(&observe(frame, stop).payload());
}

#[cfg(target_arch = "riscv32")]
fn observe(
    frame: &trap::TrapFrame,
    stop: Result<
        &oer_soc_espressif_esp32s31_hal::system::cores::StopTheWorld<'_>,
        oer_soc_espressif_esp32s31_hal::system::cores::StopError,
    >,
) -> Observed {
    use oer_soc_espressif_esp32s31_hal::system::platform::interrupt_controller;

    let registers = trap::TrapRegisters::read();
    let mut pending = [0; SOURCE_WORDS];
    // An invalid raw ID is retained by the runtime's fatal path; it grants
    // no other hart's bank for this diagnostic sample.
    let hart = oer_soc_espressif_esp32s31_hal::system::platform::Hart::new(registers.hart as u32);
    for source in 0..SOURCE_WORDS * 32 {
        // `SOURCE_WORDS * 32` numbers at most, each a u16 (checked where
        // `SOURCE_WORDS` is defined).
        if hart.is_ok_and(|hart| {
            interrupt_controller::is_pending(hart, SourceNumber::new(source as u16))
        }) {
            set(&mut pending, source);
        }
    }
    // The trap frame's cause: an interrupt reaches this hook only from a
    // line that is not vectored, and the start leaves none.
    let mcause = frame.mcause as usize;
    let interrupt = mcause & (1 << 31) != 0;
    let line = interrupt.then(|| {
        let vector = mcause & 0x0fff;
        let mut view = LineView {
            vector: vector as u16,
            slot: trap::current_hart_vector_slot(vector).unwrap_or(0),
            ..LineView::default()
        };
        if let Ok(stop) = stop {
            let _observed = interrupt_controller::fatal_view(stop, |controller| {
                for source in 0..SOURCE_WORDS * 32 {
                    if controller
                        .routed(SourceNumber::new(source as u16))
                        .map(usize::from)
                        == Some(vector)
                    {
                        set(&mut view.routed, source);
                    }
                }
                if view.routed != [0; SOURCE_WORDS]
                    && let Some(word) = u8::try_from(vector)
                        .ok()
                        .and_then(|vector| controller.line(vector))
                {
                    view.state = word;
                }
            });
        }
        view
    });
    Observed {
        stopped: stop.is_ok(),
        mtvec: registers.mtvec as u32,
        mtvt: registers.mtvt as u32,
        pending,
        line,
    }
}

/// Set `source`'s bit, without an index whose bounds check could fail: a
/// panic while recording would re-enter the fatal path.
#[cfg(target_arch = "riscv32")]
#[inline(always)]
fn set(words: &mut [u32; SOURCE_WORDS], source: usize) {
    if let Some(word) = words.get_mut(source / 32) {
        *word |= 1 << (source % 32);
    }
}

/// The previous boot's observations, without printing or clearing them:
/// read before the runtime prints and clears the record, so that the boot can serve them.
#[cfg(target_arch = "riscv32")]
pub fn peek_previous() -> Option<Observed> {
    trap::peek_previous(|_, supplement| supplement.and_then(Observed::of))?
}

/// Print what the hook read after `trap`, which ended the last start: the runtime's report
/// of the exception asks it, and clears the record only when every line of both was taken.
/// Octets that are no observations of ours say nothing.
///
/// # Errors
///
/// A line was refused.
#[cfg(target_arch = "riscv32")]
pub(crate) fn report_beside(trap: &trap::PreviousException, read: &[u8]) -> Result<(), Refused> {
    let Some(observed) = Observed::of(read) else {
        return Ok(());
    };
    let start = trap.start.map_or(0, Start::get);
    report(start, trap.mepc, &observed, |note| {
        crate::console::early(note)
            .is_whole()
            .then_some(())
            .ok_or(Refused)
    })
}

/// Print the task stack's watchpoint, which the runtime's handoff armed on
/// the stack's bottom word. The HAL reserves watchpoint zero for stack
/// monitoring and respects a debugger's ownership.
#[cfg(target_arch = "riscv32")]
pub fn report_stack_guard() {
    let (control, address) = oer_portable_machine_riscv::selected_trigger_data();
    let hart = oer_soc_espressif_family_platform_runtime::trap::TrapRegisters::read().hart;
    let _written = crate::console::early(&Note::stack_guard(
        hart as u32,
        control as u32,
        address as u32,
    ));
}

/// Say `observed`, read after the trap at `mepc` that ended start `start`, through `emit`,
/// note by note, until one is refused.
#[cfg(any(test, target_arch = "riscv32"))]
fn report(
    start: u32,
    mepc: u32,
    observed: &Observed,
    mut emit: impl FnMut(&Note<'_>) -> Result<(), Refused>,
) -> Result<(), Refused> {
    // Names the trap, by its start and `mepc`, that the other notes follow.
    emit(&Note::fatal_trap_vectors(
        start,
        mepc,
        observed.mtvec,
        observed.mtvt,
    ))?;
    // An exception names no line: only an interrupt has one.
    if let Some(line) = observed.line {
        emit(&Note::fatal_irq_vector(
            u32::from(line.vector),
            line.state,
            observed.mtvec,
            observed.mtvt,
            line.slot,
        ))?;
    }
    let [p0, p1, p2, p3, p4, p5] = observed.pending;
    emit(&Note::fatal_irq_pending(p0, p1, p2, p3, p4, p5))?;
    // Routes are read only for an interrupt and only under the stop.
    if let Some(line) = observed.line.filter(|_| observed.stopped) {
        let [r0, r1, r2, r3, r4, r5] = line.routed;
        emit(&Note::fatal_irq_routed(r0, r1, r2, r3, r4, r5))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
