//! The verdict on values made by hand.

use super::*;
use crate::{
    pbus_clear::CASES,
    planes::{Mark, view},
};
use oer_chips_esp32s31_radio_phy::record::PhyRecord;
use oer_portable_mmio::HostTooSmall;
use oer_tools_analysis_riscv_execute::Stop;
use oer_tools_test_journal::{Access, Direction, Entry, Region, Width};

const STATUS: Region = Region::new("status", 0x6000_0000, 0x10);
const CODE: u32 = 0x4000_0100;

/// Names one function, at CODE.
struct OneFunction;

impl Names for OneFunction {
    fn name_at(&self, pc: u32) -> Option<&str> {
        (pc == CODE).then_some("vendor_fn")
    }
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

const fn returned() -> vendor::Ended {
    vendor::Ended::Returned { steps: 10 }
}

fn compared(ours: &[Entry<Mark>], vendor: &[Entry<Mark>], ended: vendor::Ended) -> Compared {
    Compared {
        case: CASES[0],
        ours: Ok((Ok(()), PhyRecord::Clean)),
        ours_view: view(ours),
        vendor: vendor::Run {
            ended,
            labels: vec![(0, CODE)],
        },
        vendor_view: view(vendor),
    }
}

fn judged(compared: &Compared) -> (Verdict, String) {
    let mut out = String::new();
    let verdict = case(&mut out, compared, &OneFunction);
    (verdict, out)
}

/// Ours: a write, a hold of 1 µs, a write.
fn ours_run() -> Vec<Entry<Mark>> {
    vec![write(1), Entry::Mark(Mark::Settle(1)), write(2)]
}

fn vendor_run() -> Vec<Entry<Mark>> {
    vec![write(1), Entry::Mark(Mark::Delay(1)), write(2)]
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
    let vendor = vec![write(1), Entry::Mark(Mark::Delay(1)), write(3)];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses differ at 1"), "{out}");
    assert!(out.contains("in vendor_fn"), "{out}");
    assert!(out.contains("time     same"), "{out}");
}

#[test]
fn the_time_plane_alone_differing_differs() {
    let vendor = vec![write(1), Entry::Mark(Mark::Delay(2)), write(2)];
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
    let stopped = vendor::Ended::Stopped {
        pc: CODE,
        stop: Stop::ReadOnly { address: CODE },
        steps: 3,
    };
    let clobbered = vendor::Ended::Clobbered {
        steps: 10,
        registers: vec![vendor::Clobbered {
            register: 8,
            given: 0x5eed_0008,
            returned: Some(0),
        }],
    };
    for ended in [stopped, clobbered, vendor::Ended::Unmade] {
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

#[test]
fn a_function_the_rom_does_not_name_is_its_address() {
    let mut unnamed = compared(&ours_run(), &[write(1), write(3)], returned());
    unnamed.vendor.labels = vec![(0, 0x4000_0200)];
    let (_, out) = judged(&unnamed);
    assert!(out.contains("in 0x40000200"), "{out}");
}
