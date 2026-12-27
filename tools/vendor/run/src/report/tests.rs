//! The verdict on values made by hand.

use super::*;
use crate::pbus_clear::CASES;
use oer_analysis_journal_run::planes::{Departure, Kinds, Mark, view};
use oer_analysis_riscv_execute::{Attempt, Stop};
use oer_portable_machine_mmio::HostTooSmall;
use oer_portable_machine_model::{Access, Asked, Direction, Entry, Region, RunDuration, Width};
use oer_soc_espressif_esp32s31_drivers_radio_phy::record::PhyRecord;

/// The region of `bytes` bytes from `base`, named `name`: a test's region
/// ends inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: usize) -> Region {
    match Region::new(
        name,
        oer_portable_values_address_space::Address::new(base),
        bytes,
    ) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

const STATUS: Region = region("status", 0x6000_0000, 0x10);
const CODE: Address<Image> = Address::new(0x4000_0100);

/// Names one function, at CODE.
fn one_function(pc: Address<Image>) -> Option<&'static str> {
    (pc == CODE).then_some("vendor_fn")
}

fn write(value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset: oer_portable_values_address_space::Offset::new(4),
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
        ours: Ok((Ok(()), PhyRecord::CLEAN)),
        ours_view: view(ours),
        ours_state: Default::default(),
        vendor: run::Run {
            answer: None,
            ended,
            labels: vec![(oer_portable_machine_model::EntryIndex::new(0), CODE)],
            weak: Default::default(),
        },
        vendor_view: view(vendor),
        vendor_state: Default::default(),
    }
}

fn judged(compared: &Compared) -> (Verdict, String) {
    let mut out = String::new();
    let verdict = case(&mut out, compared, &one_function).verdict;
    (verdict, out)
}

/// Ours: a write, a hold of 1 µs, a write.
fn ours_run() -> Vec<Entry<Mark>> {
    vec![
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(2),
    ]
}

fn vendor_run() -> Vec<Entry<Mark>> {
    vec![
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(2),
    ]
}

#[test]
fn both_planes_the_same_is_same() {
    let (verdict, out) = judged(&compared(&ours_run(), &vendor_run(), returned()));
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(out.contains("accesses same (2 entries)"), "{out}");
    assert!(
        out.contains("time     the same (1 places compared)"),
        "{out}"
    );
}

#[test]
fn a_state_alone_differing_differs_and_each_difference_is_counted() {
    let at = |words: Vec<u32>| registration::State {
        memories: vec![(STATUS, words)],
        analog: vec![],
    };
    let ours = (at(vec![0, 0]), at(vec![1, 0]));
    let vendor = (at(vec![0, 0]), at(vec![2, 0]));
    let mut one = compared(&ours_run(), &vendor_run(), returned());
    one.ours_state = ours.clone();
    one.vendor_state = vendor.clone();
    let mut out = String::new();
    let judged = case(&mut out, &one, &one_function);
    assert_eq!(judged.verdict, Verdict::Differs, "{out}");
    assert_eq!(
        judged.counts,
        Counts {
            access_blocks: 0,
            write_blocks: 0,
            state_parts: 1,
            time_partings: 0
        }
    );
    let mut registered = registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &ours_run(),
        &vendor_run(),
        returned(),
    );
    registered.ours_state = ours;
    registered.vendor_state = vendor;
    let judged = registration(&mut String::new(), &registered, &one_function);
    assert_eq!(judged.counts.state_parts, 1);
    // An analog register parted too is a second difference of the state.
    let register = oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address::new(0x62, 1);
    one.ours_state.1.analog = vec![(register, 1)];
    one.vendor_state.1.analog = vec![(register, 2)];
    let judged = case(&mut String::new(), &one, &one_function);
    assert_eq!(judged.counts.state_parts, 2);
}

#[test]
fn the_access_plane_alone_differing_differs() {
    let vendor = vec![
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(1))),
        write(3),
    ];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses differ at 1"), "{out}");
    assert!(out.contains("in vendor_fn"), "{out}");
    // The place of time beside the parted access is its block's.
    assert!(
        out.contains(
            "time     the same (0 places compared; in 1 parted blocks, with them, \
             not compared: ours 1, vendor 1)"
        ),
        "{out}"
    );
}

#[test]
fn the_time_plane_alone_differing_differs() {
    let vendor = vec![
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        write(2),
    ];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses same"), "{out}");
    assert!(
        out.contains(
            "  time     part at 1 place (1 places compared)\n\
             \x20   after access 1 (the vendor's 1), in vendor_fn\n\
             \x20     ours   hold 1 µs\n\
             \x20     vendor hold 2 µs\n"
        ),
        "{out}"
    );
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
            register: oer_analysis_riscv_execute::Register::Integer(
                oer_analysis_riscv_execute::Reg::constant::<8>(),
            ),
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

/// A pair of the function at [`CODE`] that expects 9 where the vendor wrote
/// 2, and every other step the vendor's.
const NINE: crate::pairs::Standing = crate::pairs::Standing {
    name: "nine",
    expected: |vendor| {
        vendor
            .iter()
            .map(|step| match step {
                crate::pairs::Step::Access(access) if access.value == 2 => {
                    crate::pairs::Step::Access(Access {
                        value: 9,
                        ..*access
                    })
                }
                step => *step,
            })
            .collect()
    },
    before: None,
};

/// A registration whose sides ran `ours` and `vendor`, ours ending as
/// `ours_ended` and the vendor's as `ended`.
fn registration_of(
    ours_ended: Result<registration::OursEnded, HostTooSmall>,
    ours: &[Entry<Mark>],
    vendor: &[Entry<Mark>],
    ended: run::Ended,
) -> registration::Compared {
    registration::Compared {
        ours: ours_ended,
        ours_view: view(ours),
        ours_state: Default::default(),
        vendor: run::Run {
            answer: None,
            ended,
            labels: vec![(oer_portable_machine_model::EntryIndex::new(0), CODE)],
            weak: Default::default(),
        },
        vendor_view: view(vendor),
        vendor_state: Default::default(),
        procedures: None,
        vendor_calls: crate::blocks::calls(vendor),
        ours_bus: crate::pairs::Bus::of(ours),
        vendor_bus: crate::pairs::Bus::of(vendor),
        ours_before: Vec::new(),
        vendor_paired: crate::pairs::extents(vendor, &[(CODE, NINE)], "run"),
        marks: crate::blocks::marks(ours, vendor, &OVERRIDES),
        spans: None,
    }
}

/// The registration's report of `compared` and its verdict.
fn registered(compared: &registration::Compared) -> (String, Verdict) {
    let mut out = String::new();
    let verdict = registration(&mut out, compared, &one_function).verdict;
    (out, verdict)
}

const fn stopped(stop: Stop) -> run::Ended {
    run::Ended::Stopped {
        pc: CODE,
        stop,
        steps: 7,
    }
}

const fn unmapped(address: Address<Image>) -> run::Ended {
    stopped(Stop::Unmapped {
        address,
        attempt: Attempt::Load,
    })
}

#[test]
fn the_registration_prints_both_ends_and_counts_and_judges_its_planes() {
    let both = [
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
    ];
    let (out, verdict) = registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &both,
        &both,
        returned(),
    ));
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(
        out.starts_with(
            "  ends     ours   returned registered\n\
             \x20          vendor returned in 10 steps, sp and s0-s11 as given\n\
             \x20 counts   ours   1 accesses, 1 places of time, 0 samples\n\
             \x20          vendor 1 accesses, 1 places of time, 0 samples\n"
        ),
        "{out}"
    );
    let (out, verdict) = registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &both,
        &[
            write(2),
            Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        ],
        returned(),
    ));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    // The same accesses, a hold of another length after the last: the
    // time alone parts.
    let (out, verdict) = registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &both,
        &[
            write(1),
            Entry::Asked(Asked::Hold(RunDuration::from_micros(3))),
        ],
        returned(),
    ));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(
        out.contains("  time     part at 1 place (1 places compared)\n"),
        "{out}"
    );
    // Its counts: no block on either plane, one parting of time; the
    // blocks' when the accesses part.
    let counts = |vendor: &[Entry<Mark>]| {
        registration(
            &mut String::new(),
            &registration_of(
                Ok(Some(Ok("registered".to_owned()))),
                &both,
                vendor,
                returned(),
            ),
            &one_function,
        )
        .counts
    };
    assert_eq!(
        counts(&[
            write(1),
            Entry::Asked(Asked::Hold(RunDuration::from_micros(3)))
        ]),
        Counts {
            access_blocks: 0,
            write_blocks: 0,
            state_parts: 0,
            time_partings: 1
        }
    );
    assert_eq!(
        counts(&[
            write(2),
            Entry::Asked(Asked::Hold(RunDuration::from_micros(2)))
        ]),
        Counts {
            access_blocks: 1,
            write_blocks: 1,
            state_parts: 0,
            time_partings: 0
        }
    );
}

#[test]
fn a_side_that_did_not_end_stops_the_registration_s_verdict() {
    let both = [write(1)];
    for (ours, text) in [
        (Ok(None), "did not end within 1000 polls"),
        (
            Err(HostTooSmall {
                required: 2,
                available: 1,
            }),
            "not run: HostTooSmall",
        ),
    ] {
        let (out, verdict) = registered(&registration_of(ours, &both, &both, returned()));
        assert_eq!(verdict, Verdict::Stopped, "{out}");
        assert!(out.contains(text), "{out}");
    }
    let (out, verdict) = registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &both,
        &both,
        stopped(Stop::Budget),
    ));
    assert_eq!(verdict, Verdict::Stopped, "{out}");
    assert!(
        out.contains("vendor stopped at 0x40000100 in vendor_fn after 7 steps: Budget\n"),
        "{out}"
    );
}

#[test]
fn a_stop_s_address_is_printed_as_what_owns_it() {
    let reads = |ended: run::Ended| {
        let (out, verdict) = registered(&registration_of(
            Ok(Some(Ok("registered".to_owned()))),
            &[],
            &[],
            ended,
        ));
        assert_eq!(verdict, Verdict::Stopped);
        out.lines().find_map(|line| {
            line.split_once("; it read ")
                .map(|(_, read)| read.to_owned())
        })
    };
    assert_eq!(
        reads(unmapped(Address::new(registration::INIT_DATA.get() + 4))).as_deref(),
        Some("0xfffc0004: init_data + 0x4")
    );
    assert_eq!(
        reads(unmapped(registration::CAL_DATA)).as_deref(),
        Some("0xfffc8000: cal_data + 0x0")
    );
    assert_eq!(
        reads(stopped(Stop::Unmapped {
            address: Address::new(0xfffe_0010),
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
        reads(unmapped(Address::new(0x6000_0000))).as_deref(),
        Some("0x60000000: nothing the run was given: no segment, no model")
    );
    assert_eq!(reads(stopped(Stop::UnsetRegister { register: 10 })), None);
}

#[test]
fn each_verdict_has_its_own_exit_code() {
    assert_eq!(
        [
            Verdict::Same,
            Verdict::Differs,
            Verdict::Stopped,
            Verdict::NothingCompared
        ]
        .map(code),
        [0, 1, 2, 3]
    );
}

#[test]
fn the_vendor_s_side_alone_is_placed_in_functions_and_each_view_under_its_label() {
    let vendor = vec![
        write(1),
        Entry::Asked(Asked::Hold(RunDuration::from_micros(2))),
        write(3),
    ];
    let (verdict, out) = judged(&compared(&ours_run(), &vendor, returned()));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(
        out.ends_with(
            "  accesses differ at 1 (ours 2 entries, vendor 2)\n\
             \x20          ours   write word status+0x004 = 0x00000002\n\
             \x20          vendor write word status+0x004 = 0x00000003   in vendor_fn\n\
             \x20          ours around it:\n\
             \x20            #0       write word status+0x004 = 0x00000001\n\
             \x20            #1       hold 1 µs\n\
             \x20            #2       write word status+0x004 = 0x00000002\n\
             \x20          vendor around it:\n\
             \x20            #0       write word status+0x004 = 0x00000001   in vendor_fn\n\
             \x20            #1       hold 2 µs   in vendor_fn\n\
             \x20            #2       write word status+0x004 = 0x00000003   in vendor_fn\n\
             \x20 state    same (0 words and 0 analog registers changed)\n\
             \x20 accesses part in 1 block (ours 2, vendor 2; the vendor's procedures: 1)\n\
             \x20   block 1, in the entry before any call: the same words, 1 values differ; ours 1, vendor 1; no later procedure's opening found: to the end\n\
             \x20     ours:\n\
             \x20         #0       write word status+0x004 = 0x00000001\n\
             \x20       | #2       write word status+0x004 = 0x00000002\n\
             \x20     vendor:\n\
             \x20         #0       write word status+0x004 = 0x00000001   in vendor_fn\n\
             \x20       | #2       write word status+0x004 = 0x00000003   in vendor_fn\n\
             \x20 writes   part in 1 block (ours 2, vendor 2; the vendor's procedures: 1)\n\
             \x20   block 1, in the entry before any call: the same words, 1 values differ; ours 1, vendor 1; no later procedure's opening found: to the end\n\
             \x20     ours:\n\
             \x20         #0       write word status+0x004 = 0x00000001\n\
             \x20       | #2       write word status+0x004 = 0x00000002\n\
             \x20     vendor:\n\
             \x20         #0       write word status+0x004 = 0x00000001   in vendor_fn\n\
             \x20       | #2       write word status+0x004 = 0x00000003   in vendor_fn\n\
             \x20 time     the same (0 places compared; in 1 parted blocks, with them, \
             not compared: ours 1, vendor 1)\n\
             \x20   in block 1: ours 1 places, vendor 1\n"
        ),
        "{out}"
    );
}

#[test]
fn the_state_compares_what_either_entry_changed_and_not_what_it_inherited() {
    use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;
    let at = |words: Vec<u32>, analog: Vec<(Address, u8)>| registration::State {
        memories: vec![(STATUS, words)],
        analog,
    };
    let register = Address::new(0x62, 1);
    // Word 0 inherited different and untouched; word 1 written the same.
    let ours = (at(vec![7, 0], vec![]), at(vec![7, 5], vec![(register, 1)]));
    let vendor = (at(vec![9, 0], vec![]), at(vec![9, 5], vec![(register, 1)]));
    let mut out = String::new();
    assert!(state(&mut out, &ours, &vendor).same(), "{out}");
    assert_eq!(
        out,
        "  state    same (1 words and 1 analog registers changed)\n"
    );
    // The vendor's entry writes word 0 too, and another register byte.
    let vendor = (at(vec![9, 0], vec![]), at(vec![3, 5], vec![(register, 2)]));
    let mut out = String::new();
    let parts = state(&mut out, &ours, &vendor);
    assert!(!parts.same());
    // The column counts the words and the analog registers together.
    assert_eq!((parts.words, parts.analog, parts.count()), (1, 1, 2));
    assert!(
        out.starts_with(
            "  state    differs at 1 of 2 words and 1 of 1 analog registers changed\n\
             \x20          first word status+0x000: ours 0x00000007, vendor 0x00000003\n"
        ),
        "{out}"
    );
}

#[test]
fn the_procedures_are_printed_by_name_with_each_side_s_counts_and_holds() {
    use crate::procedures::{Procedure, Procedures, Tally};
    let tally = |holds: &[(u64, u32)]| Tally {
        writes: 3,
        reads: 2,
        polls: 1,
        polled_word_reads: 1,
        holds: holds
            .iter()
            .map(|&(micros, count)| (RunDuration::from_micros(micros), count))
            .collect(),
        waits: 0,
        samples: 0,
    };
    let mut out = String::new();
    procedures(
        &mut out,
        &Procedures::Split(vec![Procedure {
            called: Some(CODE),
            ours: tally(&[(1, 2), (10, 1)]),
            vendor: tally(&[(1, 2), (10, 1)]),
        }]),
        &|pc| (pc == CODE).then_some("phy_set_rx_gain_table"),
        &[],
    );
    assert!(
        out.contains("phy_set_rx_gain_table: writes 3/3, polls ours 1, reads 2/2"),
        "{out}"
    );
    assert!(out.contains("holds ours   2x1+1x10 = 12 us"), "{out}");
    let mut out = String::new();
    let write = |value| Access {
        region: region("fe", 0x2010_0000, 0x100),
        offset: oer_portable_values_address_space::Offset::new(0x34),
        width: oer_portable_machine_model::Width::Word,
        direction: oer_portable_machine_model::Direction::Write,
        value,
    };
    procedures(
        &mut out,
        &Procedures::WritesPart(WritesParted {
            at: 7,
            called: Some(CODE),
            ours: vec![
                (oer_portable_machine_model::EntryIndex::new(40), write(1)),
                (oer_portable_machine_model::EntryIndex::new(42), write(2)),
            ],
            vendor: vec![
                (oer_portable_machine_model::EntryIndex::new(50), write(1)),
                (oer_portable_machine_model::EntryIndex::new(53), write(3)),
            ],
        }),
        &|pc| (pc == CODE).then_some("phy_set_rx_gain_table"),
        &[
            (oer_portable_machine_model::EntryIndex::new(0), CODE),
            (
                oer_portable_machine_model::EntryIndex::new(52),
                Address::new(0x2f00_9000),
            ),
        ],
    );
    assert!(
        out.contains(
            "the writes part at write 7, before a procedure's start, in phy_set_rx_gain_table"
        ),
        "{out}"
    );
    assert!(out.contains("ours writes around it:\n             #40      write fe+0x034 = 0x00000001\n             #42      write fe+0x034 = 0x00000002\n"), "{out}");
    assert!(
        out.contains("#50      write fe+0x034 = 0x00000001   in phy_set_rx_gain_table\n"),
        "{out}"
    );
    assert!(
        out.contains("#53      write fe+0x034 = 0x00000003   in 0x2f009000\n"),
        "{out}"
    );
}

/// A registration whose spans the case names.
fn spanned(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> registration::Compared {
    let mut compared = registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        ours,
        vendor,
        returned(),
    );
    let quiet = |entries: &[Entry<Mark>]| vec![Vec::new(); crate::span::edges_in(entries)];
    compared.spans = Some(crate::span::Spans::of(
        crate::span::Record {
            entries: ours,
            view: &compared.ours_view,
            edges: &quiet(ours),
        },
        crate::span::Record {
            entries: vendor,
            view: &compared.vendor_view,
            edges: &quiet(vendor),
        },
    ));
    compared
}

fn write_at(offset: u32, value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset: oer_portable_values_address_space::Offset::new(offset),
        width: Width::Word,
        direction: Direction::Write,
        value,
    })
}

#[test]
fn a_span_s_accesses_part_nothing_and_its_state_at_its_end_is_compared() {
    // Inside the span the two sides write in another order and count;
    // outside it they agree, and the last values agree.
    let ours = [
        write(1),
        Entry::Mark(Mark::SpanBegan),
        write_at(8, 3),
        write_at(8, 5),
        write_at(12, 6),
        Entry::Mark(Mark::SpanEnded),
        write(2),
    ];
    let vendor = [
        write(1),
        Entry::Mark(Mark::SpanBegan),
        write_at(12, 6),
        write_at(8, 5),
        Entry::Mark(Mark::SpanEnded),
        write(2),
    ];
    let (out, verdict) = registered(&spanned(&ours, &vendor));
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(out.contains("call 1 of 1"), "{out}");
    assert!(out.contains("ours   3 writes"), "{out}");
    assert!(out.contains("vendor 2 writes"), "{out}");
    assert!(
        out.contains("state at its end: same (2 words written, 0 analog registers changed)"),
        "{out}"
    );
    // Without the spans named, the same records part.
    let (_, whole) = registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &ours,
        &vendor,
        returned(),
    ));
    assert_eq!(whole, Verdict::Differs);
}

#[test]
fn a_word_parted_at_a_span_s_end_or_unpaired_spans_differ() {
    let ours = [
        Entry::Mark(Mark::SpanBegan),
        write_at(8, 5),
        Entry::Mark(Mark::SpanEnded),
    ];
    let vendor = [
        Entry::Mark(Mark::SpanBegan),
        write_at(8, 4),
        write_at(12, 1),
        Entry::Mark(Mark::SpanEnded),
    ];
    let (out, verdict) = registered(&spanned(&ours, &vendor));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(
        out.contains("parts at 2 of 2 words written and 0 of 0 analog registers changed"),
        "{out}"
    );
    assert!(
        out.contains("status+0x008: ours 0x00000005, vendor 0x00000004"),
        "{out}"
    );
    assert!(
        out.contains("status+0x00c: ours not written, vendor 0x00000001"),
        "{out}"
    );
    let (out, verdict) = registered(&spanned(&ours, &[]));
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("unpaired: ours 1, vendor 0"), "{out}");
}

fn read(value: u32) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset: oer_portable_values_address_space::Offset::new(8),
        width: Width::Word,
        direction: Direction::Read,
        value,
    })
}

/// The weak function these cases' vendor's runs call, and its
/// replacement's bound.
static OVERRIDES: [crate::blocks::Override; 1] = [crate::blocks::Override {
    function: "weak_fn",
    replaced_by: "the product's weak_fn",
    ours_at_most: 3,
}];

/// Our mark of a departure: at most `vendor` of the vendor's accesses of
/// `kinds` made in `function`, and at most `ours` of ours in their place,
/// right after the mark.
const fn departed(function: &'static str, kinds: Kinds, vendor: usize, ours: usize) -> Entry<Mark> {
    departed_after(function, (kinds, vendor, ours), 0)
}

/// The same, after `before` of our accesses.
const fn departed_after(
    function: &'static str,
    (kinds, vendor, ours): (Kinds, usize, usize),
    before: usize,
) -> Entry<Mark> {
    Entry::Mark(Mark::Departed(Departure {
        vendor_function: function,
        vendor_kinds: kinds,
        vendor_at_most: vendor,
        ours_at_most: ours,
        ours_before: before,
    }))
}

/// Our mark of a departure that leaves out at most eight of the vendor's
/// accesses made in `function`, and makes none in their place.
const fn left_out(function: &'static str) -> Entry<Mark> {
    departed(function, Kinds::ReadsAndWrites, 8, 0)
}

/// The vendor's run's mark of a call of the weak function.
const OVERRIDDEN: Entry<Mark> = Entry::Mark(Mark::Overridden("weak_fn"));

/// A registration of `ours` against `vendor`, both run to their end.
fn registered_both(ours: &[Entry<Mark>], vendor: &[Entry<Mark>]) -> (String, Verdict) {
    registered(&registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        ours,
        vendor,
        returned(),
    ))
}

#[test]
fn a_comparison_in_which_neither_side_makes_an_access_compares_nothing() {
    let only_time = [Entry::Asked(Asked::Hold(RunDuration::from_micros(2)))];
    let (out, verdict) = registered_both(&only_time, &only_time);
    assert_eq!(verdict, Verdict::NothingCompared, "{out}");
    assert!(out.contains("nothing compared: neither side made an access"));
    let (verdict, out) = judged(&compared(&[], &[], returned()));
    assert_eq!(verdict, Verdict::NothingCompared, "{out}");
    // One access on one side is compared, and differs.
    let (_, verdict) = registered_both(&[write(1)], &only_time);
    assert_eq!(verdict, Verdict::Differs);
}

#[test]
fn a_departure_admits_the_vendor_s_accesses_at_its_mark_and_is_the_same() {
    let ours = [write(1), left_out("vendor_fn"), write(2)];
    let vendor = [write(1), read(7), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(
        out.contains("departed: ours departs from the vendor's vendor_fn at 1 marks, the owner's word given (the vendor's 1 accesses and ours 0"),
        "{out}"
    );
}

#[test]
fn an_omission_that_looks_like_our_next_access_is_admitted() {
    // The vendor reads the word to keep it, then reads it again to change
    // it; ours reads it once.
    let ours = [write(1), left_out("vendor_fn"), read(7), write(2), write(3)];
    let vendor = [write(1), read(7), read(7), write(2), write(3)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
}

#[test]
fn a_mark_that_names_another_function_admits_nothing() {
    let ours = [write(1), left_out("other_fn"), write(2)];
    let vendor = [write(1), read(7), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("departed and not admitted: our mark at #1 names the vendor's other_fn"));
}

#[test]
fn a_mark_where_the_vendor_leaves_nothing_out_parts() {
    let ours = [write(1), left_out("vendor_fn"), write(2)];
    let vendor = [write(1), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("departed and not admitted"), "{out}");
}

#[test]
fn a_mark_admits_no_more_than_its_bound_and_once() {
    let ours = [write(1), left_out("vendor_fn"), write(2)];
    let mut vendor = vec![write(1)];
    vendor.extend((0..9).map(read));
    vendor.push(write(2));
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "nine accesses left out: {out}");
    // One mark, two places the vendor's read stands: the second is not
    // admitted.
    let ours = [
        write(1),
        left_out("vendor_fn"),
        write(2),
        write(3),
        write(4),
        write(5),
        write(6),
    ];
    let vendor = [
        write(1),
        read(7),
        write(2),
        write(3),
        write(4),
        write(5),
        read(7),
        write(6),
    ];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
}

#[test]
fn a_mark_admits_only_at_the_place_it_names() {
    // The vendor's read lies after one of our accesses past the mark.
    let ours = [
        write(1),
        departed_after("vendor_fn", (Kinds::Reads, 1, 0), 1),
        write(2),
        write(3),
        write(4),
    ];
    let at = |place: usize| {
        let mut vendor = vec![write(1), write(2), write(3), write(4)];
        vendor.insert(place, read(7));
        registered_both(&ours, &vendor)
    };
    let (out, verdict) = at(2);
    assert_eq!(verdict, Verdict::Same, "{out}");
    for place in [1, 3] {
        let (out, verdict) = at(place);
        assert_eq!(verdict, Verdict::Differs, "{place}: {out}");
    }
}

#[test]
fn two_marks_with_fewer_shared_accesses_between_than_after_explain_their_block() {
    // The vendor clears the word before its delay and reads it before its
    // set; ours does neither, and two shared accesses lie between.
    let ours = [
        write(1),
        left_out("vendor_fn"),
        write(2),
        write(3),
        left_out("vendor_fn"),
        write(4),
        write(5),
    ];
    let vendor = [
        write(1),
        read(7),
        write(0),
        write(2),
        write(3),
        read(7),
        write(4),
        write(5),
    ];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(!out.contains("departed and not admitted"), "{out}");
}

#[test]
fn a_block_of_writes_is_explained_where_other_reads_part_its_accesses() {
    // The vendor clears the word, and reads another that ours does not:
    // the reads part, the write is declared.
    let ours = [write(1), left_out("vendor_fn"), write(2), write(3)];
    let vendor = [write(1), write(0), write(2), read(5), write(3)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("accesses part in 1 block "), "{out}");
    assert!(out.contains("writes   the same"), "{out}");
    assert!(out.contains("at 1 marks"), "{out}");
}

#[test]
fn a_call_of_an_overridden_function_admits_ours_up_to_its_bound() {
    let vendor = [write(1), OVERRIDDEN, write(2)];
    let ours = [write(1), read(7), write(8), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(
        out.contains("overridden: the vendor's model runs libphy's weak weak_fn, ours the product's weak_fn: at 1 calls ours made 2 accesses"),
        "{out}"
    );
    // Four of ours where three are declared.
    let ours = [write(1), read(7), write(8), read(7), write(8), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    // A call where ours makes nothing more parts nothing.
    let (out, verdict) = registered_both(&[write(1), write(2)], &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(out.contains("admits no access of ours"), "{out}");
}

#[test]
fn ours_without_the_vendor_s_call_of_the_overridden_function_parts() {
    let ours = [write(1), read(7), write(2)];
    let (out, verdict) = registered_both(&ours, &[write(1), write(2)]);
    assert_eq!(verdict, Verdict::Differs, "{out}");
}

#[test]
fn a_mark_of_reads_admits_no_write() {
    let reads = departed("vendor_fn", Kinds::Reads, 8, 0);
    let ours = [write(1), reads, write(2)];
    let (out, verdict) = registered_both(&ours, &[write(1), read(7), write(2)]);
    assert_eq!(verdict, Verdict::Same, "{out}");
    let (out, verdict) = registered_both(&ours, &[write(1), write(0), write(2)]);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(out.contains("departed and not admitted"), "{out}");
}

#[test]
fn a_departure_admits_ours_in_the_place_of_the_vendor_s() {
    // Block 5's shape: ours primes (two accesses the vendor does not
    // make), both read the same, then the two sides' field writes read and
    // write other values.
    let ours = [
        write(1),
        departed("vendor_fn", Kinds::ReadsAndWrites, 0, 2),
        write(5),
        read(5),
        read(9),
        departed("vendor_fn", Kinds::ReadsAndWrites, 3, 3),
        read(5),
        write(15),
        read(15),
        write(2),
    ];
    let vendor = [write(1), read(9), read(0), write(11), read(11), write(2)];
    let (out, verdict) = registered_both(&ours, &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(
        out.contains("at 2 marks, the owner's word given (the vendor's 3 accesses and ours 5"),
        "{out}"
    );
    // One access of ours more than the second mark declares.
    let mut more = ours.to_vec();
    more.insert(8, read(15));
    let (out, verdict) = registered_both(&more, &vendor);
    assert_eq!(verdict, Verdict::Differs, "{out}");
    // A prime the vendor's side makes too is no departure: its mark
    // admits nothing.
    let primed = [
        write(1),
        write(5),
        read(5),
        read(9),
        read(0),
        write(11),
        read(11),
        write(2),
    ];
    let (out, verdict) = registered_both(&ours, &primed);
    assert_eq!(verdict, Verdict::Differs, "{out}");
}

/// The procedure the vendor's run marked a call of in the case below.
const PROCEDURE: Address<Image> = Address::new(0x4000_0800);

/// The vendor's code at [`CODE`] is a helper; [`PROCEDURE`] is named.
fn helper_in_procedure(pc: Address<Image>) -> Option<&'static str> {
    if pc == CODE {
        Some("helper_fn")
    } else if pc == PROCEDURE {
        Some("procedure_fn")
    } else {
        None
    }
}

#[test]
fn a_departure_admits_the_vendor_s_accesses_made_by_a_helper_of_its_procedure() {
    let vendor = [
        Entry::Mark(Mark::Called(PROCEDURE)),
        write(1),
        write(0),
        write(2),
    ];
    let compared = |function| {
        registration_of(
            Ok(Some(Ok("registered".to_owned()))),
            &[write(1), left_out(function), write(2)],
            &vendor,
            returned(),
        )
    };
    for (function, same) in [
        ("procedure_fn", true),
        ("helper_fn", true),
        ("other_fn", false),
    ] {
        let mut out = String::new();
        let verdict = registration(&mut out, &compared(function), &helper_in_procedure).verdict;
        assert_eq!(verdict == Verdict::Same, same, "{function}: {out}");
    }
}

#[test]
fn the_counts_of_several_cases_add() {
    let one = Counts {
        access_blocks: 1,
        write_blocks: 2,
        state_parts: 4,
        time_partings: 3,
    };
    assert_eq!(
        one.and(Counts {
            access_blocks: 10,
            write_blocks: 20,
            state_parts: 40,
            time_partings: 30
        }),
        Counts {
            access_blocks: 11,
            write_blocks: 22,
            state_parts: 44,
            time_partings: 33
        }
    );
}

/// A pair's call is compared with what the pair expects: the verdict is the
/// same where ours is that, and anything else in the call parts.
#[test]
fn a_pair_s_call_is_judged_by_its_expectation() {
    let vendor = [
        write(1),
        Entry::Mark(Mark::PairedBegan(CODE)),
        write(2),
        write(4),
        Entry::Mark(Mark::PairedEnded(CODE)),
        write(3),
    ];
    let of = |ours: &[Entry<Mark>], vendor: &[Entry<Mark>]| {
        registered(&registration_of(
            Ok(Some(Ok("registered".to_owned()))),
            ours,
            vendor,
            returned(),
        ))
    };
    let (out, verdict) = of(&[write(1), write(9), write(4), write(3)], &vendor);
    assert_eq!(verdict, Verdict::Same, "{out}");
    assert!(
        out.contains("  pair     nine (#1 to #4): ours as expected"),
        "{out}"
    );
    // Another value inside the call, more of ours, and the vendor's own.
    for ours in [
        &[write(1), write(9), write(5), write(3)][..],
        &[write(1), write(9), write(8), write(4), write(3)],
        &[write(1), write(2), write(4), write(3)],
    ] {
        let (out, verdict) = of(ours, &vendor);
        assert_eq!(verdict, Verdict::Differs, "{out}");
        assert!(out.contains("NOT as expected"), "{out}");
    }
    // The same accesses outside any call of a pair part.
    let (out, verdict) = of(
        &[write(1), write(9), write(4), write(3)],
        &[write(1), write(2), write(4), write(3)],
    );
    assert_eq!(verdict, Verdict::Differs, "{out}");
    assert!(!out.contains("  pair     "), "{out}");
}

#[test]
fn the_weak_functions_the_vendor_s_run_called_are_named() {
    let same = [write(1)];
    let mut compared = registration_of(
        Ok(Some(Ok("registered".to_owned()))),
        &same,
        &same,
        returned(),
    );
    let (out, _) = registered(&compared);
    assert!(!out.contains("  weak "), "{out}");
    compared.vendor.weak = [CODE].into();
    let (out, verdict) = registered(&compared);
    let name = one_function(CODE).unwrap();
    assert!(
        out.contains(&format!("which a firmware may replace: {name}\n")),
        "{out}"
    );
    // It is told, and judges nothing.
    assert_eq!(verdict, Verdict::Same);
}
