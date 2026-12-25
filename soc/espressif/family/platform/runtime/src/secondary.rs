//! A secondary hart's launch by the image's start, before any executor exists, the
//! hand-over of its owners and its own interrupt context.
//!
//! On the boot hart, [`launch`] releases the hart into its generated entry through
//! the platform ([`SecondaryStart`]), waits (`secondary-entered`, a named boot
//! wait) for the entry to report itself, retires the ROM boot word, lays the
//! hart's interrupt grant and the image's parts for it into the hart's
//! [`Mailbox`], fences and acknowledges, then waits (`secondary-ready`) for
//! the hart's Rust root to report its interrupt stack and exception path
//! installed. What it refuses is the hardware's alone: a stack the image did not link and
//! a hart it did not declare do not build, and what our own writes left is not asked.
//!
//! On the secondary hart, the generated entry (`entry.rs`) masks interrupts
//! first, installs a stack-free fault stub, stores `ENTERED`, waits for `ACK`,
//! checks PMP, programs its PMA chain from the chip facts and installs `gp`,
//! its task stack and the FPU before it tail-calls its root
//! `runtime_secondary_main_h<N>`, which the image declares with
//! [`secondary_entry!`](crate::secondary_entry). The root takes the mailbox
//! once, mints the hart's [`SecondaryHandoff`], installs the hart's interrupt
//! stack and the common exception path, reports `READY` and calls the
//! image's hart main with the handoff and its parts. A fault before `READY`
//! stores its kind and observations and `FAULT`; the boot hart then records
//! and resets.
//!
//! The image's hart main makes its own interrupt context
//! ([`SecondaryHandoff::adopt`]): only on the hart does its grant become its
//! controller, whose router writes the hart's rows of the table once, every line
//! closed. Interrupts stay masked but for a run that asks for them
//! ([`Adopted::enabled`](crate::Adopted)).
//!
//! Every failure after the release ends in record and reset
//! ([`LaunchFailure::reset`]): the released hart cannot be confirmed held again.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_portable_time_contracts_clock::Clock;
#[cfg(all(target_arch = "riscv32", chip_vectors))]
use oer_soc_espressif_family_boot::wait::BootDeadline;
use oer_soc_espressif_family_boot::wait::{BootWait, WaitFailure};

/// The entry reached the handshake: its interrupts are masked and its fault
/// stub installed.
pub(crate) const ENTERED: u32 = 0x5ec0_e001;
/// The boot hart retired the boot word: the entry may continue.
pub(crate) const ACK: u32 = 0x5ec0_ac02;
/// The hart's interrupt stack and exception path are installed.
pub(crate) const READY: u32 = 0x5ec0_4e03;
/// The hart stopped in its fault stub; `kind` says why.
pub(crate) const FAULT: u32 = 0x5ec0_fa0f;

/// Why a hart that starts stopped, as [`Handshake::kind`] holds it: the entry's assembly
/// stores the first three itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum EarlyKind {
    /// A CPU exception before the common exception path: `cause` = `mcause`,
    /// `pc` = `mepc`, `value` = `mtval`.
    Exception = 1,
    /// A nonzero PMP configuration: `cause` = the `pmpcfg` index, `pc` = 0,
    /// `value` = the word read.
    Pmp = 2,
    /// A PMA write that read back otherwise: `cause` = the write's index (the
    /// entry, plus 0x100 for its address), `pc` = the value written, `value` =
    /// the value read.
    Pma = 3,
    /// The interrupt-stack installation refused: `cause` = its code.
    InterruptStack = 4,
    /// The root found no hand-over: `cause` = a [`NoHandOver`], `value` = the hart that ran.
    HandOver = 5,
}

/// Why a root found no hand-over: the cause beside [`EarlyKind::HandOver`].
#[cfg(all(target_arch = "riscv32", chip_vectors))]
#[derive(Clone, Copy)]
#[repr(u32)]
enum NoHandOver {
    /// It ran on another hart than its own.
    OtherHart = 1,
    /// The mailbox was empty or taken.
    Empty = 2,
}

/// The words the boot hart and a starting secondary hart exchange, in
/// internal SRAM. The entry's assembly stores to them by offset.
#[repr(C)]
pub(crate) struct Handshake {
    pub(crate) entered: AtomicU32,
    pub(crate) ack: AtomicU32,
    pub(crate) ready: AtomicU32,
    pub(crate) kind: AtomicU32,
    pub(crate) cause: AtomicU32,
    pub(crate) pc: AtomicU32,
    pub(crate) value: AtomicU32,
}

impl Handshake {
    pub(crate) const fn new() -> Self {
        Self {
            entered: AtomicU32::new(0),
            ack: AtomicU32::new(0),
            ready: AtomicU32::new(0),
            kind: AtomicU32::new(0),
            cause: AtomicU32::new(0),
            pc: AtomicU32::new(0),
            value: AtomicU32::new(0),
        }
    }

    /// Store a fault's observations, then `FAULT`.
    #[cfg_attr(
        all(not(target_arch = "riscv32"), not(test)),
        expect(dead_code, reason = "the hart's code alone reports")
    )]
    fn report_fault(&self, kind: EarlyKind, cause: u32, pc: u32, value: u32) {
        // ORDERING: Relaxed: the boot hart reads the four words after it read `FAULT`,
        // whose `Release` store below follows them.
        self.kind.store(kind as u32, Ordering::Relaxed);
        self.cause.store(cause, Ordering::Relaxed);
        self.pc.store(pc, Ordering::Relaxed);
        self.value.store(value, Ordering::Relaxed);
        // ORDERING: Release: publishes the four words above to the boot hart's `Acquire`
        // load of `ready`.
        self.ready.store(FAULT, Ordering::Release);
    }
}

crate::placed_static! {
    /// The one handshake of the boot: only the root's one-shot permit starts
    /// a hart, so no launch finds it used.
    #[expect(unsafe_code, reason = "the handshake is placed in internal SRAM")]
    pub(crate) static HANDSHAKE: Handshake = Handshake::new(), in critical_data "secondary_handshake";
}

/// What the boot hart observes of the handshake, so its waits run on the
/// host over a model.
trait HandshakeView {
    fn entered(&self) -> u32;
    fn ready(&self) -> u32;
    fn fault(&self) -> EarlyFault;
    /// Acknowledge the entry: every access made before the call, a device's
    /// too, is ordered before the word.
    fn acknowledge(&self);
}

impl HandshakeView for Handshake {
    fn entered(&self) -> u32 {
        // ORDERING: Acquire, stronger than it needs: the entry's `ENTERED` publishes
        // nothing but that its fault stub stands, which only that hart reads.
        self.entered.load(Ordering::Acquire)
    }
    fn ready(&self) -> u32 {
        // ORDERING: Acquire: pairs with the store of `FAULT`, whose four words are read
        // after it, and with that of `READY`.
        self.ready.load(Ordering::Acquire)
    }
    fn fault(&self) -> EarlyFault {
        // ORDERING: Relaxed: read after `ready` gave `FAULT`, whose `Acquire` orders them.
        let word = |word: &AtomicU32| word.load(Ordering::Relaxed);
        EarlyFault {
            kind: word(&self.kind),
            cause: word(&self.cause),
            pc: word(&self.pc),
            value: word(&self.value),
        }
    }
    fn acknowledge(&self) {
        // A word in memory: the fence is the processor's and stands by no
        // register block.
        oer_portable_machine_riscv::fence();
        // ORDERING: Release, beside the full fence above: the entry reads the word, then
        // `fence r, iorw`, then takes the mailbox.
        self.ack.store(ACK, Ordering::Release);
    }
}

/// The two named boot waits of a launch, with the chip's bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchWaits {
    /// From the release to the entry's `ENTERED` (`secondary-entered`).
    pub entered: BootWait,
    /// From the acknowledgement to `READY` (`secondary-ready`).
    pub ready: BootWait,
}

/// What the hart's fault stub or its Rust root stored before `FAULT`: the words as read, for
/// the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EarlyFault {
    pub kind: u32,
    pub cause: u32,
    pub pc: u32,
    pub value: u32,
}

/// Why a launch did not complete: what the hardware did not do. `E` is the platform's
/// start error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchFailure<E> {
    /// The platform did not confirm the release, or a fatal path holds its words.
    Start(E),
    /// The entry did not report itself within its wait or the deadline.
    NotEntered(WaitFailure),
    /// The hart stopped in its fault stub.
    EarlyFault(EarlyFault),
    /// The hart did not report ready within its wait or the deadline.
    NotReady(WaitFailure),
}

impl<E: Copy> LaunchFailure<E> {
    /// The retained reason and its four words; `observe` gives a start
    /// error's code and observations. The codes that are missing named refusals that are
    /// gone: an older record may hold them.
    pub fn diagnostic(
        self,
        observe: impl FnOnce(E) -> [u32; 3],
    ) -> (crate::panic::FaultReason, [u32; 4]) {
        use crate::panic::FaultReason::{SecondaryEarlyFault, SecondaryLaunch};
        let wait = |failure: WaitFailure| match failure {
            WaitFailure::ZeroBound(_) => 0,
            WaitFailure::TimedOut(_) => 1,
            WaitFailure::DeadlineExceeded(_) => 2,
        };
        match self {
            Self::EarlyFault(EarlyFault {
                kind,
                cause,
                pc,
                value,
            }) => (SecondaryEarlyFault, [kind, cause, pc, value]),
            Self::Start(error) => {
                let [code, first, second] = observe(error);
                (SecondaryLaunch, [4, code, first, second])
            }
            Self::NotEntered(failure) => (SecondaryLaunch, [5, wait(failure), 0, 0]),
            Self::NotReady(failure) => (SecondaryLaunch, [7, wait(failure), 0, 0]),
        }
    }
}

#[cfg(all(target_arch = "riscv32", chip_vectors))]
impl<E: Copy> LaunchFailure<E> {
    /// Record this failure and reset the chip through platform `P`'s fatal
    /// path: the released hart is not confirmed held again, so the boot
    /// cannot continue.
    pub fn reset<P>(self) -> !
    where
        P: oer_soc_espressif_family_contracts_platform::SecondaryStart<StartError = E>,
    {
        let (reason, observations) = self.diagnostic(P::observations);
        crate::panic::reset_fault::<P>(reason, observations)
    }
}

/// What the boot hart hands a secondary hart at its launch: the platform's
/// interrupt grant `I` of the hart and the image's parts `T` for it. The image
/// declares one per secondary hart, in internal SRAM, with
/// [`secondary_entry!`](crate::secondary_entry); the launch fills it once, by the right
/// `Right<N>`, before its acknowledgement, and the hart's root takes it once after.
pub struct Mailbox<N, I, T> {
    cell: oer_portable_memory_placement::ClaimCell<(I, T), oer_portable_memory_placement::Right<N>>,
}

impl<N, I, T> Mailbox<N, I, T> {
    /// The empty mailbox, which the image declares once.
    #[expect(
        clippy::new_without_default,
        reason = "the one mailbox is a static, built in a const context"
    )]
    pub const fn new() -> Self {
        Self {
            cell: oer_portable_memory_placement::ClaimCell::new(),
        }
    }
}

/// Hart `H` as one that is launched, where the image has an entry for it ([`Entry`]).
pub struct SecondaryHart<const H: u8>;

/// A hart with a generated entry. The build implements it for each secondary hart that the
/// image declares and for no other, so the launch of the boot hart, or of one that the image
/// does not have, does not compile. The entry's address is the launch's alone.
///
/// ```compile_fail,E0576
/// use oer_soc_espressif_family_platform_runtime::secondary::{Entry, SecondaryHart};
/// let _ = <SecondaryHart<1> as Entry>::entry();
/// ```
/// ```compile_fail,E0624
/// use oer_soc_espressif_family_platform_runtime::secondary::Entry;
/// fn address<E: Entry>() {
///     let _ = E::entry();
/// }
/// ```
#[expect(
    private_bounds,
    reason = "the address is the launch's alone: through a public trait a generic would reach it"
)]
pub trait Entry: entered::Entered {
    /// Its number.
    const HART: u8;
}

/// What the generated code gives the launch.
pub(crate) mod entered {
    pub(crate) trait Entered {
        /// The hart's one entry.
        fn entry() -> oer_soc_espressif_family_contracts_layout::handoff::SecondaryEntry;
    }
}

/// Launch secondary hart `H` ([`SecondaryHart`]) in the image's start, before any executor exists, under
/// the boot `deadline`: release it into its generated entry, wait for it to
/// enter, retire its boot word, hand it its interrupt grant and `parts`
/// through `mailbox`, by the one right to it, acknowledge and wait for it to report ready.
///
/// # Errors
///
/// [`LaunchFailure`] with its observations; the caller resets
/// ([`LaunchFailure::reset`]).
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub fn launch<P, C, H, N, T>(
    cores: &mut P::Cores,
    permit: P::Permit,
    deadline: &BootDeadline<'_, C>,
    waits: LaunchWaits,
    (mailbox, right): (
        &'static Mailbox<N, P::Interrupts, T>,
        oer_portable_memory_placement::Right<N>,
    ),
    parts: T,
) -> Result<(), LaunchFailure<P::StartError>>
where
    P: oer_soc_espressif_family_contracts_platform::SecondaryStart,
    C: Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized,
    T: Send,
    oer_portable_memory_placement::Right<N>: oer_portable_memory_placement::Single,
    H: Entry,
{
    const {
        if P::HART != H::HART {
            panic!("the hart is the one the platform starts");
        }
    }
    run(
        &HANDSHAKE,
        deadline,
        waits,
        cores,
        |cores| {
            let released = P::release(cores, permit, <H as entered::Entered>::entry())?;
            crate::starts::secondary_released();
            Ok(released)
        },
        P::retire_boot_word,
        |interrupts| mailbox.cell.fill(right, (interrupts, parts)),
    )
}

/// The ordered launch over a handshake `view`: the release, the entry, the boot word's
/// retirement, the hand-over, the acknowledgement behind its fence and the ready report.
fn run<V, C, X, R, E>(
    view: &V,
    deadline: &oer_soc_espressif_family_boot::wait::BootDeadline<'_, C>,
    waits: LaunchWaits,
    cores: &mut X,
    release: impl FnOnce(&mut X) -> Result<R, E>,
    retire: impl FnOnce(&mut X) -> Result<(), E>,
    hand_over: impl FnOnce(R),
) -> Result<(), LaunchFailure<E>>
where
    V: HandshakeView,
    C: Clock<oer_soc_espressif_family_boot::wait::Boot> + ?Sized,
{
    let released = release(cores).map_err(LaunchFailure::Start)?;
    deadline
        .poll(waits.entered, || {
            if view.ready() == FAULT {
                Some(Err(view.fault()))
            } else {
                (view.entered() == ENTERED).then_some(Ok(()))
            }
        })
        .map_err(LaunchFailure::NotEntered)?
        .map_err(LaunchFailure::EarlyFault)?;
    retire(cores).map_err(LaunchFailure::Start)?;
    hand_over(released);
    // The hand-over and the retired word before the acknowledgement, which
    // the entry reads before it takes the mailbox.
    view.acknowledge();
    deadline
        .poll(waits.ready, || match view.ready() {
            READY => Some(Ok(())),
            FAULT => Some(Err(view.fault())),
            _ => None,
        })
        .map_err(LaunchFailure::NotReady)?
        .map_err(LaunchFailure::EarlyFault)
}

/// Secondary hart `H`'s control at its Rust root: its stack-install authority
/// and its interrupt grant. Only the hart's root
/// ([`secondary_entry!`](crate::secondary_entry)) mints it, once, from the
/// mailbox the launch filled.
///
/// ```compile_fail
/// use oer_soc_espressif_family_platform_runtime::SecondaryHandoff;
/// let handoff = SecondaryHandoff::<(), 1>::new();
/// ```
#[cfg(chip_vectors)]
#[must_use = "the handoff holds the hart's interrupt grant"]
pub struct SecondaryHandoff<
    P: oer_soc_espressif_family_contracts_platform::SecondaryStart,
    const H: u8,
> {
    admission: crate::PreAdmission<H>,
    interrupts: P::Interrupts,
}

#[cfg(chip_vectors)]
impl<P: oer_soc_espressif_family_contracts_platform::SecondaryStart, const H: u8>
    SecondaryHandoff<P, H>
{
    /// Make the hart's own interrupt context, interrupts still masked: its
    /// grant becomes its controller here, on the hart, and the router over
    /// it silences every route of the hart's bank and disables every line of
    /// its own CLIC, by `table`, the image's `InterruptTable`; the hart's CLIC threshold is set to admit every
    /// level. The returned context binds the hart's entries and
    /// enables its interrupts ([`Adopted::enable_interrupts`](crate::Adopted)).
    /// A grant of another hart does not type-check, and nothing refuses it.
    pub fn adopt<T: oer_soc_espressif_family_interrupt_table::Table>(
        self,
        table: T,
    ) -> crate::Adopted<P::Controller, T, H>
    where
        P: oer_soc_espressif_family_contracts_platform::SecondaryStart<
                OnHart = oer_portable_machine_riscv::OnHart<H>,
            >,
        P::Controller: oer_soc_espressif_family_interrupt_table::Controller,
    {
        let controller = P::controller(self.interrupts, self.admission.hart().on_hart());
        let router = oer_soc_espressif_family_interrupt_table::Router::install(controller, table);
        // The hart's CLIC threshold admits every level from here: the ROM's
        // secondary path leaves it unestablished, and interrupts stay masked
        // (`mstatus.MIE`) until `enable_interrupts`.
        #[cfg(target_arch = "riscv32")]
        #[expect(unsafe_code, reason = "the hart's start admits every level")]
        // SAFETY: the hart's start, before any code of the image ran on it:
        // nothing relies on the mask.
        unsafe {
            oer_portable_machine_riscv::restore_interrupt_threshold(
                oer_portable_machine_riscv::clic::HartLevel::THREAD,
            );
        }
        crate::Adopted {
            router,
            admission: self.admission,
        }
    }
}

/// The root of secondary hart `H`, which
/// [`secondary_entry!`](crate::secondary_entry) exports as
/// `runtime_secondary_main_h<H>` for the hart's generated entry: on hart `H`,
/// take `mailbox` once, install the hart's interrupt stack and the common
/// exception path, report `READY` and call `main`
/// with the hart's one handoff and the image's parts. Any refusal reports
/// `FAULT` and idles masked; the boot hart then records and resets.
#[doc(hidden)]
#[cfg(all(target_arch = "riscv32", chip_vectors))]
pub fn __root<P, const H: u8, N, T, R>(
    mailbox: &'static Mailbox<N, P::Interrupts, T>,
    main: impl FnOnce(SecondaryHandoff<P, H>, T) -> R,
) -> !
where
    P: oer_soc_espressif_family_contracts_platform::SecondaryStart,
{
    let current = oer_portable_machine_riscv::hart_id();
    if current != usize::from(H) {
        HANDSHAKE.report_fault(
            EarlyKind::HandOver,
            NoHandOver::OtherHart as u32,
            0,
            current as u32,
        );
        crate::halt()
    }
    let Ok((interrupts, parts)) = mailbox.cell.take() else {
        HANDSHAKE.report_fault(
            EarlyKind::HandOver,
            NoHandOver::Empty as u32,
            0,
            u32::from(H),
        );
        crate::halt()
    };
    // The one mint of the hart's authority: the mailbox gives its contents
    // once, only the launch's one permit fills one, and the hart check above
    // keeps it on hart `H`.
    let mut admission = crate::PreAdmission::<H>::new();
    if let Err(error) = crate::stacks::install_interrupt_stack(&mut admission) {
        HANDSHAKE.report_fault(EarlyKind::InterruptStack, boot_error_code(error), 0, 0);
        crate::halt()
    }
    #[cfg(stack_guard)]
    {
        let stacks = crate::layout::stack_symbols();
        match stacks
            .get(usize::from(H))
            .map(|stack| crate::stacks::guard_stack(stack.task_guard.clone()))
        {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                HANDSHAKE.report_fault(EarlyKind::InterruptStack, boot_error_code(error), 0, 0);
                crate::halt()
            }
            None => {
                HANDSHAKE.report_fault(EarlyKind::InterruptStack, 0, 0, u32::from(H));
                crate::halt()
            }
        }
    }
    // ORDERING: Release, stronger than it needs: the boot hart reads nothing after it but
    // the word itself.
    HANDSHAKE.ready.store(READY, Ordering::Release);
    // It never returns: the macro calls the image's main in a function that
    // answers `!`, which this signature cannot ask for.
    let _never = main(
        SecondaryHandoff {
            admission,
            interrupts,
        },
        parts,
    );
    crate::halt()
}

/// A refused installation's code. 1, 4 and 5 named refusals that are gone: an older
/// record may hold them.
#[cfg_attr(
    not(target_arch = "riscv32"),
    expect(dead_code, reason = "the hart's code alone reports")
)]
const fn boot_error_code(error: crate::BootError) -> u32 {
    match error {
        crate::BootError::NoInterruptStack { .. } => 2,
        crate::BootError::InvalidStackGuard { .. } => 3,
    }
}

#[cfg(test)]
mod tests;
