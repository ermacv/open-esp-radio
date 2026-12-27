//! A CPU exception's interrupt observations, as the next boot tells them.
//!
//! The runtime's exception path (`oer_soc_espressif_family_platform_runtime::trap::handle`)
//! retains the trap frame first, before it stops the other hart: `mcause`,
//! `mepc`, `mtval`, `ra`, `sp` and `mscratch` as the trap left them, which
//! the next boot reports as `fatal_exception`. After that stop the chip's port adds what the trap
//! frame cannot hold ([`Observed`]): the hart's pending sources and its trap vector registers.
//! The record states whether the other hart was stopped meanwhile.
//!
//! They are the supplement of the exception's own record: written beside it and read with
//! it, so they are never another trap's. A fault before they are whole leaves the record without
//! them. The next boot prints them inside the runtime's one report
//! of the record ([`report_beside`]), which clears both only when every line was taken.

#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_line::{Code, EarlyLine, Hex, early_line};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::EarlyLog;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_platform_runtime::adoption::Refused;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_platform_runtime::{starts::Start, trap};

pub use oer_soc_espressif_esp32s31_hal::system::platform::observed::Observed;

/// The previous boot's observations, without printing or clearing them:
/// read before the runtime prints and clears the record, so that the boot can serve them.
#[cfg(target_arch = "riscv32")]
pub fn peek_previous() -> Option<Observed> {
    trap::peek_previous(|_, supplement| supplement.and_then(Observed::of))?
}

/// Print what the chip read after `trap`, which ended the last start: the runtime's report
/// of the exception asks it, and clears the record only when every line of both was taken.
/// Octets that are no observations of ours say nothing.
///
/// # Errors
///
/// A line was refused.
#[cfg(target_arch = "riscv32")]
pub(crate) fn report_beside(
    early: &mut impl EarlyLog,
    trap: &trap::PreviousException,
    read: &[u8],
) -> Result<(), Refused> {
    let Some(observed) = Observed::of(read) else {
        return Ok(());
    };
    let start = trap.start.map_or(0, Start::get);
    report(start, trap.mepc, &observed, |line| {
        early.line(line).is_whole().then_some(()).ok_or(Refused)
    })
}

/// Say `line` of the start. One that is not written whole loses its end, and the start goes on.
#[cfg(target_arch = "riscv32")]
pub(crate) fn tell(early: &mut impl EarlyLog, line: &EarlyLine) {
    let _written = early.line(line);
}

/// Print the task stack's watchpoint, which the runtime's handoff armed on
/// the stack's bottom word. The HAL reserves watchpoint zero for stack
/// monitoring and respects a debugger's ownership.
#[cfg(target_arch = "riscv32")]
pub(crate) fn report_stack_guard(early: &mut impl EarlyLog) {
    let (control, address) = oer_portable_machine_riscv::selected_trigger_data();
    let hart = oer_soc_espressif_family_platform_runtime::trap::TrapRegisters::read().hart;
    tell(
        early,
        &early_line!(
            Info,
            "hart {} guards its stack: trigger control={} address={}",
            hart as u32,
            Hex(control as u32),
            Hex(address as u32)
        ),
    );
}

/// Say `observed`, read after the trap at `mepc` that ended start `start`, through `emit`,
/// line by line, until one is refused.
#[cfg(any(test, target_arch = "riscv32"))]
fn report(
    start: u32,
    mepc: u32,
    observed: &Observed,
    mut emit: impl FnMut(&EarlyLine) -> Result<(), Refused>,
) -> Result<(), Refused> {
    // Names the trap, by its start and `mepc`, that the other lines follow.
    emit(&early_line!(
        Error,
        "start {} trapped at {} with mtvec={} mtvt={}",
        start,
        Code::At(mepc),
        Hex(observed.mtvec),
        Hex(observed.mtvt)
    ))?;
    let [p0, p1, p2, p3, p4, p5] = observed.pending.map(Hex);
    emit(&early_line!(
        Error,
        "behind that trap the sources pended: {} {} {} {} {} {}",
        p0,
        p1,
        p2,
        p3,
        p4,
        p5
    ))
}

#[cfg(test)]
mod tests;
