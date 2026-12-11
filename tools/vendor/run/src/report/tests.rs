//! The verdict on values made by hand.

use super::*;
use crate::pbus_clear::CASES;
use oer_chips_esp32s31_radio_phy::record::PhyRecord;
use oer_portable_mmio::HostTooSmall;
use oer_tools_analysis_journal_run::planes::{Mark, view};
use oer_tools_analysis_riscv_execute::{Attempt, Stop};
use oer_tools_test_journal::{Access, Direction, Entry, Region, Width};

const STATUS: Region = Region::new("status", 0x6000_0000, 0x10);
const CODE: u32 = 0x4000_0100;

/// Names one function, at CODE.
fn one_function(pc: u32) -> Option<&'static str> {
    (pc == CODE).then_some("vendor_fn")
}

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset: 4,
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

const fn returned() -> run::Ended {
    run::Ended::Returned { steps: 10 }
}

fn compared(ours: &[Entry<Mark>], vendor: &[Entry<Mark>], ended: run::Ended) -> Compared {
    Compared {
        case: CASES[0],
        ours: Ok((Ok(()), PhyRecord::Clean)),
        ours_view: view(ours),
        vendor: run::Run {
            ended,
            labels: vec![(0, CODE)],
        },
        vendor_view: view(vendor),
    }
}

fn judged(compared: &Compared) -> (Verdict, String) {
    let mut out = String::new();
    let verdict = case(&mut out, compared, &one_function);
    (verdict, out)
}

/// Ours: a write, a hold of 1 µs, a write.
fn ours_run() -> Vec<Entry<Mark>> {
    vec![write(1), Entry::Mark(Mark::Settle(1)), write(2)]
}

fn vendor_run() -> Vec<Entry<Mark>> {
    vec![write(1), Entry::Mark(Mark::Hold(1)), write(2)]
}

#[test]
fn both_planes_the_same_is_same() {
    let (verdict, out) = judged(&compared(&ours_run(), &vendor_run(), returned()));
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(out.contains("accesses same (2 entries)"), "{out}");
    assert!(out.contains("time     same (1 places)"), "{out}");
}

#[test]
fn the_access_plane_alone_differing_differs() {
    let vendor = vec![write(1), Entry::Mark(Mark::Hold(1)), write(3)];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses differ at 1"), "{out}");
    assert!(out.contains("in vendor_fn"), "{out}");
    assert!(out.contains("time     same"), "{out}");
}

#[test]
fn the_time_plane_alone_differing_differs() {
    let vendor = vec![write(1), Entry::Mark(Mark::Hold(2)), write(2)];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses same"), "{out}");
    assert!(out.contains("time     differs at 1 of 1 places"), "{out}");
    // A time plane one side lacks differs too.
    let (verdict, out) = judged(&compared(&ours_run(), &[write(1), write(2)], returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
}

#[test]
fn a_side_not_run_to_its_end_is_stopped_whatever_its_planes() {
    let stopped = run::Ended::Stopped {
        pc: CODE,
        stop: Stop::ReadOnly { address: CODE },
        steps: 3,
    };
    let clobbered = run::Ended::Clobbered {
        steps: 10,
        registers: vec![run::Clobbered {
            register: oer_tools_analysis_riscv_execute::Reg::constant::<8>(),
            given: 0x5eed_0008,
            returned: Some(0),
        }],
    };
    for ended in [stopped, clobbered, run::Ended::Unmade] {
        let (verdict, out) = judged(&compared(&ours_run(), &vendor_run(), ended));
        assert_eq!(verdict, Verdict::Stopped, "{out}");
    }
    let mut not_run = compared(&ours_run(), &vendor_run(), returned());
    not_run.ours = Err(HostTooSmall {
        required: 8,
        available: 4,
    });
    let (verdict, out) = judged(&not_run);
    assert_eq!(verdict, Verdict::Stopped, "{out}");
    assert!(out.contains("not run"), "{out}");
}

/// A registration's run that ended as `ended`, its last access made at
/// CODE, with two delays.
fn ran(ended: run::Ended) -> registration::Ran {
    registration::Ran {
        run: run::Run {
            ended,
            labels: vec![(0, CODE)],
        },
        accesses: 3,
        delays: vec![2, 5],
        samples: 1,
    }
}

/// The registration's report of `ended` and how it ended.
fn registered(ended: run::Ended) -> (String, Ending) {
    let mut out = String::new();
    let ending = registration(&mut out, &ran(ended), &one_function);
    (out, ending)
}

const fn stopped(stop: Stop) -> run::Ended {
    run::Ended::Stopped {
        pc: CODE,
        stop,
        steps: 7,
    }
}

const fn unmapped(address: u32) -> run::Ended {
    stopped(Stop::Unmapped {
        address,
        attempt: Attempt::Load,
    })
}

#[test]
fn each_ending_of_the_registration_is_its_own_and_printed_as_it_ended() {
    let (out, ending) = registered(returned());
    assert_eq!(ending, Ending::Returned);
    assert_eq!(ending.code(), 0);
    assert_eq!(
        out,
        "  models 3 accesses on the journal, the last made in vendor_fn; 2 delays, 7 µs in all; 1 samples of a wait\n  ends   returned in 10 steps, sp and s0-s11 as given\n"
    );
    let (out, ending) = registered(run::Ended::Clobbered {
        steps: 10,
        registers: vec![run::Clobbered {
            register: oer_tools_analysis_riscv_execute::Reg::constant::<8>(),
            given: 0x5eed_0008,
            returned: None,
        }],
    });
    assert_eq!((ending, ending.code()), (Ending::Clobbered, 1));
    assert!(out.contains("  ends   returned in 10 steps with callee-saved registers changed: "));
    let (out, ending) = registered(stopped(Stop::Budget));
    assert_eq!((ending, ending.code()), (Ending::Stopped, 2));
    assert!(out.ends_with("  ends   stopped at 0x40000100 in vendor_fn after 7 steps: Budget\n"));
    assert!(!out.contains("reads"));
    let (out, ending) = registered(run::Ended::Unmade);
    assert_eq!((ending, ending.code()), (Ending::Unmade, 2));
    assert!(out.ends_with("  ends   not run: the sentinel lies in a segment\n"));
}

#[test]
fn a_stop_s_address_is_printed_as_what_owns_it() {
    let reads = |ended: run::Ended| {
        let (out, ending) = registered(ended);
        assert_eq!(ending, Ending::Stopped);
        out.lines()
            .find_map(|line| line.strip_prefix("  reads  "))
            .map(str::to_owned)
    };
    assert_eq!(
        reads(unmapped(registration::INIT_DATA + 4)).as_deref(),
        Some("0xfffc0004: init_data + 0x4")
    );
    assert_eq!(
        reads(unmapped(registration::CAL_DATA)).as_deref(),
        Some("0xfffc8000: cal_data + 0x0")
    );
    assert_eq!(
        reads(stopped(Stop::Unmapped {
            address: 0xfffe_0010,
            attempt: Attempt::Fetch,
        }))
        .as_deref(),
        Some("0xfffe0010: `sprintf`, outside the library and the ROM")
    );
    assert_eq!(
        reads(stopped(Stop::ReadOnly { address: CODE })).as_deref(),
        Some("0x40000100: in vendor_fn")
    );
    assert_eq!(
        reads(unmapped(0x6000_0000)).as_deref(),
        Some("0x60000000: nothing the run was given: no segment, no model")
    );
    assert_eq!(reads(stopped(Stop::UnsetRegister { register: 10 })), None);
}

#[test]
fn each_verdict_has_its_own_exit_code() {
    assert_eq!(
        [Verdict::Same, Verdict::Differs, Verdict::Stopped].map(code),
        [0, 1, 2]
    );
}

#[test]
fn the_vendor_s_side_alone_is_placed_in_functions_and_each_view_under_its_label() {
    let vendor = vec![write(1), Entry::Mark(Mark::Hold(2)), write(3)];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(
        out.ends_with(
            "  accesses differ at 1 (ours 2 entries, vendor 2)\n\
             \x20          ours   write word status+0x004 = 0x00000002\n\
             \x20          vendor write word status+0x004 = 0x00000003   in vendor_fn\n\
             \x20 time     differs at 1 of 1 places\n\
             \x20   after access   1, in vendor_fn\n\
             \x20     ours   hold 1 µs\n\
             \x20     vendor hold 2 µs\n"
        ),
        "{out}"
    );
}
