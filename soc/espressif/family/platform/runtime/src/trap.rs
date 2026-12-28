//! The hart's trap state as a fatal path records it: the trap frame the
//! runtime's entries save, the trap CSRs, the vector table entry the hart
//! last dispatched through. Every read is inlined,
//! so a caller placed in SRAM stays there.

/// The frame every trap entry saves on the hart's SRAM interrupt stack
/// (`vectors.s`): the interrupted caller registers and the trap CSRs, as the
/// exception handler receives it.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct TrapFrame {
    pub ra: u32,
    pub t0: u32,
    pub t1: u32,
    pub t2: u32,
    pub t3: u32,
    pub t4: u32,
    pub t5: u32,
    pub t6: u32,
    pub a0: u32,
    pub a1: u32,
    pub a2: u32,
    pub a3: u32,
    pub a4: u32,
    pub a5: u32,
    pub a6: u32,
    pub a7: u32,
    /// Non-zero for the outermost trap, which preempted a task.
    pub outermost: u32,
    /// `mstatus` at the trap.
    pub mstatus: u32,
    /// The interrupted stack pointer: the task's for the outermost trap,
    /// the interrupted handler's for a nested one.
    pub sp: u32,
    pub mepc: u32,
    pub mcause: u32,
    /// The CLIC threshold (`mintthresh`) at the trap.
    pub mintthresh: u32,
    /// `tcontrol` as the trap left it: its MPTE is the interrupted
    /// context's MTE.
    pub tcontrol: u32,
    /// Entry-time trap value, captured before the Rust handler or platform work.
    pub mtval: u32,
}

/// The bytes of a [`TrapFrame`], a multiple of the stack's 16-byte alignment.
pub const TRAP_FRAME_BYTES: usize = core::mem::size_of::<TrapFrame>();

const _: () = {
    if TRAP_FRAME_BYTES != 96 {
        panic!("trap entry uses the existing 96-byte aligned frame");
    }
};

/// The exception frames that stand on a hart's interrupt stack at once, the chip's fact
/// (`exception-frames`). The stack analyser reads the assembly-exported value of this
/// constant.
#[cfg(chip_vectors)]
pub const MAX_EXCEPTION_FRAMES: u32 = oer_soc_espressif_family_contracts_platform::EXCEPTION_FRAMES;

/// Vectors of a hart's CLIC vector table (MTVT) that hold an entry.
#[cfg(chip_vectors)]
pub const VECTORS: usize = crate::interrupts::LINES.count as usize;

/// The current hart's trap CSRs.
#[derive(Clone, Copy, Debug)]
pub struct TrapRegisters {
    pub hart: usize,
    pub mcause: usize,
    pub mepc: usize,
    pub mtval: usize,
    pub mscratch: usize,
    pub mtvec: usize,
    pub mtvt: usize,
}

#[cfg(target_arch = "riscv32")]
impl TrapRegisters {
    /// Read the current hart's trap CSRs.
    #[inline(always)]
    pub fn read() -> Self {
        let hart = oer_portable_machine_riscv::hart_id();
        let mcause = oer_portable_machine_riscv::read_mcause();
        let mepc = oer_portable_machine_riscv::read_mepc();
        let mtval = oer_portable_machine_riscv::read_mtval();
        let mscratch = oer_portable_machine_riscv::read_mscratch();
        let mtvec = oer_portable_machine_riscv::read_mtvec();
        let mtvt = oer_portable_machine_riscv::read_mtvt();
        Self {
            hart,
            mcause,
            mepc,
            mtval,
            mscratch,
            mtvec,
            mtvt,
        }
    }
}

#[cfg(any(test, all(target_arch = "riscv32", chip_vectors)))]
use crate::fault_record::Head;
use crate::fault_record::{Class, Domain, View};
use crate::panic::Kept;
use crate::starts::Start;
use oer_protocols_host_link_line::{Code, EarlyLine, Hex, early_line};

/// Numeric reason in the CPU-exception namespace.
const CPU_EXCEPTION: u32 = 1;
/// The exception record's words: the frame, `mscratch`, and the instruction of the refused access
/// where `mepc` is another, else [`EXACT`].
pub(crate) const EXCEPTION_WORDS: usize = 26;
/// `mepc` is of the instruction that raised the exception: no instruction lies at zero.
const EXACT: u32 = 0;

/// The record of an exception on `hart`: its head and its words.
#[cfg(any(test, all(target_arch = "riscv32", chip_vectors)))]
fn exception_record(
    frame: &TrapFrame,
    hart: u32,
    mscratch: u32,
    failed_access: Option<u32>,
) -> (Head, [u32; EXCEPTION_WORDS]) {
    let words = [
        frame.ra,
        frame.t0,
        frame.t1,
        frame.t2,
        frame.t3,
        frame.t4,
        frame.t5,
        frame.t6,
        frame.a0,
        frame.a1,
        frame.a2,
        frame.a3,
        frame.a4,
        frame.a5,
        frame.a6,
        frame.a7,
        frame.outermost,
        frame.mstatus,
        frame.sp,
        frame.mepc,
        frame.mcause,
        frame.mintthresh,
        frame.tcontrol,
        frame.mtval,
        mscratch,
        match failed_access {
            Some(instruction) => instruction,
            None => EXACT,
        },
    ];
    let head = Head {
        class: Class::CpuException,
        domain: Domain::CpuException,
        reason: CPU_EXCEPTION,
        hart,
        context: frame.outermost,
        start: 0,
    };
    (head, words)
}

/// Common terminal exception path. The entry has captured the CSRs and disabled
/// the FPU. The record is written before the other hart's stop and any register of a
/// peripheral, and behind it the addresses of code on the interrupt's stack
/// ([`crash_stack`](crate::crash_stack)); what the chip reads then ([`Platform::observe`]) goes beside it. A fault in either
/// locks this hart and leaves the record ([`MAX_EXCEPTION_FRAMES`]); a fault before the record is
/// whole remains subject to hardware protection and the preserved watchdog (best effort). No code
/// of the image runs here.
///
/// An exception that interrupted this hart's own fatal path (a panic's) resets at once, and
/// one that finds the other hart's waits for its reset ([`retained_fault`](crate::retained_fault)).
///
/// [`Platform::observe`]: oer_soc_espressif_family_contracts_platform::Platform::observe
#[cfg(all(target_arch = "riscv32", chip_vectors))]
#[optimize(size)]
pub fn handle<P: oer_soc_espressif_family_contracts_platform::Platform>(frame: &TrapFrame) -> ! {
    P::fatal(|fatal| {
        let claim = match crate::retained_fault::claim() {
            Ok(claim) => claim,
            Err(taken) => return crate::fatal::reset_unclaimed::<P>(fatal, taken),
        };
        let mut recorded = {
            let (head, words) = exception_record(
                frame,
                oer_portable_machine_riscv::hart_id() as u32,
                oer_portable_machine_riscv::read_mscratch() as u32,
                P::failed_access(frame.mcause),
            );
            claim.record(&crate::panic::SLOT, head, &words)
        };
        crate::crash_stack::keep(
            oer_portable_machine_riscv::hart_id(),
            frame.sp as usize,
            claim.start(),
        );
        crate::fatal::reset_claimed_with::<P, _>(fatal, &claim, |_, stop| {
            recorded.supplement(&P::observe(stop));
            recorded
        });
    })
}

/// The exception that lies in the retained slot, of whatever start, and what was read after
/// it, given to `read`, without writing or clearing anything; none where the slot holds no
/// exception. What was read after it is absent where its path ended before that was whole.
pub fn peek_previous<R>(read: impl FnOnce(&PreviousException, Option<&[u8]>) -> R) -> Option<R> {
    let slot = crate::retained_fault::peek(&crate::panic::SLOT)?;
    let view = slot.peek().ok()?;
    Some(read(&previous_exception(&view)?, view.supplement))
}

/// The previous boot's CPU exception as the trap left it: the registers the
/// runtime retained before it stopped the other hart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreviousException {
    /// The hart that trapped.
    pub hart: u32,
    pub mcause: u32,
    pub mepc: u32,
    pub mtval: u32,
    pub ra: u32,
    pub sp: u32,
    pub mscratch: u32,
    /// The instruction of the refused access, where the hart was told of it only at `mepc`; none
    /// where `mepc` is the instruction that raised the exception.
    pub failed_access: Option<u32>,
    /// The start it ended.
    pub start: Option<Start>,
}

/// The exception a retained record holds; `None` for any other record.
pub(crate) fn previous_exception(view: &View<'_>) -> Option<PreviousException> {
    if view.reason != CPU_EXCEPTION || view.class != Class::CpuException {
        return None;
    }
    let [ra, .., sp, mepc, mcause, _, _, mtval, mscratch, failed] = view
        .decode::<[u32; EXCEPTION_WORDS]>(Domain::CpuException)
        .ok()?;
    Some(PreviousException {
        hart: view.hart,
        mcause,
        mepc,
        mtval,
        ra,
        sp,
        mscratch,
        failed_access: (failed != EXACT).then_some(failed),
        start: Start::new(view.start),
    })
}

/// Say the exception of a record with the start it ended.
pub(crate) fn report_exception(
    view: View<'_>,
    early: &mut impl oer_soc_espressif_family_contracts_platform::EarlyLog,
) -> Result<(), Kept> {
    if view.reason != CPU_EXCEPTION || view.class != Class::CpuException {
        return Err(Kept::Other);
    }
    let [ra, .., mepc, mcause, _, _, mtval, mscratch, failed] = view
        .decode::<[u32; EXCEPTION_WORDS]>(Domain::CpuException)
        .map_err(|_| Kept::Other)?;
    let mut say = |line: &EarlyLine| match early.line(line).is_whole() {
        true => Ok(()),
        false => Err(Kept::Refused),
    };
    if failed != EXACT {
        say(&early_line!(
            Error,
            "start {} had an access refused that was made at {}: the hart was told of it only at mepc",
            view.start,
            Code::At(failed)
        ))?;
    }
    say(&early_line!(
        Error,
        "start {} ended by an exception on hart {}: mcause={} mepc={} mtval={} ra={} mscratch={}",
        view.start,
        view.hart,
        Hex(mcause),
        Code::At(mepc),
        Hex(mtval),
        Code::Return(ra),
        Hex(mscratch)
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::diagnostics::tests::Console;
    use crate::fault_record::{Record, Whole};
    /// The record of `frame()` on `hart`, made in start `start`.
    pub(crate) fn record(hart: u32, start: u32) -> Record {
        let (_, words) = exception_record(&frame(), hart, 0x4ff12340, None);
        let mut record = Record::EMPTY;
        let _ = Whole::write(&mut record, head(hart, start), &words);
        record
    }
    /// Its head.
    pub(crate) fn head(hart: u32, start: u32) -> Head {
        let (head, _) = exception_record(&frame(), hart, 0, None);
        Head { start, ..head }
    }
    pub(crate) fn frame() -> TrapFrame {
        TrapFrame {
            ra: 1,
            t0: 2,
            t1: 3,
            t2: 4,
            t3: 5,
            t4: 6,
            t5: 7,
            t6: 8,
            a0: 9,
            a1: 10,
            a2: 11,
            a3: 12,
            a4: 13,
            a5: 14,
            a6: 15,
            a7: 16,
            outermost: 1,
            mstatus: 0x1800,
            sp: 0x2ff12340,
            mepc: 0x4fe00004,
            mcause: 5,
            mintthresh: 0,
            tcontrol: 0,
            mtval: 0xdeadbeef,
        }
    }
    #[test]
    fn entry_snapshot_round_trips_and_refused_output_keeps_it() {
        let frame = frame();
        let mut record = record(1, 7);
        let view = record.peek().unwrap();
        assert_eq!(
            (view.class, view.hart, view.context),
            (Class::CpuException, 1, 1)
        );
        let words = view
            .decode::<[u32; EXCEPTION_WORDS]>(Domain::CpuException)
            .unwrap();
        assert_eq!(
            (words[19], words[20], words[23], view.start),
            (frame.mepc, frame.mcause, frame.mtval, 7)
        );
        assert!(
            record
                .report(|view| report_exception(
                    view,
                    &mut Console {
                        room: 0,
                        said: Vec::new()
                    }
                ))
                .is_err()
        );
        let mut early = Console {
            room: 1,
            said: Vec::new(),
        };
        record
            .report(|view| report_exception(view, &mut early))
            .unwrap();
        assert_eq!(early.said, ["7 1 0x5 0x4fe00004 0xdeadbeef 0x1 0x4ff12340"]);
        assert!(record.peek().is_err());
    }
    /// An access that was told late has its own instruction in the record, and in a line before the
    /// exception's; a refused line keeps both.
    #[test]
    fn a_late_told_access_is_told_by_its_own_instruction() {
        let (head, words) = exception_record(&frame(), 0, 0, Some(0x4fdf_fff0));
        let mut record = Record::EMPTY;
        let _ = Whole::write(&mut record, Head { start: 3, ..head }, &words);
        let told = previous_exception(&record.peek().unwrap()).unwrap();
        assert_eq!(
            (told.failed_access, told.mepc),
            (Some(0x4fdf_fff0), frame().mepc)
        );
        for (room, taken) in [(1, false), (2, true)] {
            let mut early = Console {
                room,
                said: Vec::new(),
            };
            let report = record.report(|view| report_exception(view, &mut early));
            assert_eq!(report.is_ok(), taken);
            assert_eq!(early.said[0], "3 0x4fdffff0");
            assert_eq!(record.peek().is_err(), taken);
        }
    }
    #[test]
    fn the_previous_exception_is_read_without_clearing_and_only_from_its_record() {
        let frame = frame();
        let record = record(1, 9);
        assert_eq!(
            previous_exception(&record.peek().unwrap()),
            Some(PreviousException {
                hart: 1,
                mcause: frame.mcause,
                mepc: frame.mepc,
                mtval: frame.mtval,
                ra: frame.ra,
                sp: frame.sp,
                mscratch: 0x4ff12340,
                failed_access: None,
                start: Start::new(9),
            })
        );
        // Reading it leaves the record for the boot's report.
        assert!(record.peek().is_ok());
        let mut panic = Record::EMPTY;
        let head = Head {
            class: Class::RustPanic,
            domain: Domain::Panic,
            reason: 1,
            hart: 0,
            context: 0,
            start: 0,
        };
        panic.write_in(head, |octets: &mut [u8; 1]| *octets = [7]);
        assert_eq!(previous_exception(&panic.peek().unwrap()), None);
    }
}
