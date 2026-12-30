//! The counter owner over host memory from the cache block's base: the
//! words a start writes and the images it leaves last, and the counts and
//! overflow bits a snapshot reads, checked through the owner's and the part's own accessors.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::Host;
use oer_soc_espressif_esp32s31_pac::instances::cache::SIZE;

use super::*;

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; SIZE / 4]
}

/// The counters over `words` from the block's base.
fn counting(words: &mut [u32]) -> CacheCounters<Host<'_>> {
    CacheCounters::new(CacheAccessCounters::host(words).expect("host memory"))
}

/// How many words differ between `before` and `after`.
fn changed(before: &[u32], after: &[u32]) -> usize {
    before.iter().zip(after).filter(|(a, b)| a != b).count()
}

const NONE: Buses = Buses::EMPTY;

#[test]
fn a_start_enables_exactly_the_selected_buses() {
    for fill in [0, u32::MAX] {
        let selected = Bus::Ibus0.set().union(Bus::Dbus0.set());
        let mut counters = memory(fill);
        let mut owner = counting(&mut counters);
        owner.start(selected);
        assert_eq!(owner.enabled(), selected);
        owner.start(Buses::all());
        assert_eq!(owner.enabled(), Buses::all());
        owner.start(NONE);
        assert_eq!(owner.enabled(), NONE);
    }
}

#[test]
fn a_start_writes_only_the_trace_the_enable_word_and_the_overflow_clear() {
    let mut counters = memory(0);
    let counters_before = counters.clone();
    let mut owner = counting(&mut counters);
    owner.start(Buses::all());
    drop(owner);
    assert_eq!(
        changed(&counters_before, &counters),
        3,
        "the counts and the raw overflow word stay as read"
    );
}

#[test]
fn a_start_turns_the_counters_trace_on() {
    let mut counters = memory(0);
    let mut owner = counting(&mut counters);
    assert!(!owner.tracing());
    owner.start(Bus::Dbus1.set());
    assert!(owner.tracing());
}

/// The block after the writes a start must leave last: the trace on, the
/// overflow clear of `buses`, and the enable word written from the value
/// read with every clear lane zero.
fn expected_after_start(fill: u32, buses: Buses) -> Vec<u32> {
    let mut words = memory(fill);
    let mut part = CacheAccessCounters::host(&mut words).expect("host memory");
    part.modify_trace_ena(|w| {
        w.set_l1_cache_trace_ena();
    });
    part.trigger_l1_cache_acs_cnt_int_clr(|t| {
        if buses.contains(Bus::Ibus0) {
            t.l1_ibus0_ovf_int_clr();
        }
        if buses.contains(Bus::Ibus1) {
            t.l1_ibus1_ovf_int_clr();
        }
        if buses.contains(Bus::Dbus0) {
            t.l1_dbus0_ovf_int_clr();
        }
        if buses.contains(Bus::Dbus1) {
            t.l1_dbus1_ovf_int_clr();
        }
    });
    part.modify_l1_cache_acs_cnt_ctrl(|w| {
        w.assign_l1_ibus0_cnt_ena(buses.contains(Bus::Ibus0))
            .assign_l1_ibus1_cnt_ena(buses.contains(Bus::Ibus1))
            .assign_l1_dbus0_cnt_ena(buses.contains(Bus::Dbus0))
            .assign_l1_dbus1_cnt_ena(buses.contains(Bus::Dbus1));
    });
    drop(part);
    words
}

#[test]
fn a_start_ends_with_an_enable_write_that_sets_no_clear_lane() {
    let selections = [
        Buses::all(),
        Bus::Ibus0.set().union(Bus::Dbus0.set()),
        Bus::Ibus1.set().union(Bus::Dbus1.set()),
    ];
    for fill in [0, u32::MAX, 0xa5a5_a5a5] {
        for buses in selections {
            let mut counters = memory(fill);
            let mut owner = counting(&mut counters);
            owner.start(buses);
            drop(owner);
            assert_eq!(
                counters,
                expected_after_start(fill, buses),
                "fill {fill:#x}, {buses:?}: the counters run under an enable word \
                 without a clear strobe"
            );
        }
    }
}

#[test]
fn a_start_of_no_bus_from_zero_changes_only_the_trace() {
    let mut counters = memory(0);
    let before = counters.clone();
    let mut owner = counting(&mut counters);
    owner.start(NONE);
    assert!(owner.tracing());
    assert_eq!(owner.enabled(), NONE);
    drop(owner);
    assert_eq!(changed(&before, &counters), 1);
}

/// Each count is the word that the stand says it is, by its place in the header.
#[test]
fn a_snapshot_names_each_count_by_what_the_stand_saw() {
    let mut words = memory(0);
    let place = |offset: u32| offset as usize / 4;
    // Four words a bus of instructions, five a bus of data, in the header's order: the hits, the
    // misses, the conflicts, the reads and the writes of the next level.
    for (first, bus) in [(0x184, 10), (0x194, 20)] {
        for (word, value) in (bus + 1..=bus + 4).enumerate() {
            words[place(first) + word] = value;
        }
    }
    for (first, bus) in [(0x1c4, 30), (0x1d8, 40)] {
        for (word, value) in (bus + 1..=bus + 5).enumerate() {
            words[place(first) + word] = value;
        }
    }
    let read = counting(&mut words).snapshot();
    let fetches = |bus: u32| InstructionBus {
        hits: bus + 1,
        waited: Ticks::new(bus + 2),
        lines_filled: bus + 4,
        overflowed: false,
    };
    let data = |bus: u32| DataBus {
        accesses: bus + 1,
        waited: Ticks::new(bus + 2),
        lines_filled: bus + 4,
        lines_written_back: bus + 5,
        overflowed: false,
    };
    assert_eq!((read.ibus0, read.ibus1), (fetches(10), fetches(20)));
    assert_eq!((read.dbus0, read.dbus1), (data(30), data(40)));
}

/// By the stand's windows (HW_S31_L1_CACHE_COUNTERS_20261226): a walk that fills a line a load,
/// and one line loaded again and again.
#[test]
fn the_hits_are_the_accesses_that_filled_no_line() {
    let bus = |accesses, lines_filled| DataBus {
        accesses,
        waited: Ticks::ZERO,
        lines_filled,
        lines_written_back: 0,
        overflowed: false,
    };
    assert_eq!(bus(8_196, 4_096).hits(), Some(4_100));
    assert_eq!(bus(8_196, 0).hits(), Some(8_196));
    assert_eq!(bus(1, 2).hits(), None);
}

#[test]
fn each_bus_s_overflow_is_its_own() {
    let overflowed = |read: Snapshot| {
        [
            read.ibus0.overflowed,
            read.ibus1.overflowed,
            read.dbus0.overflowed,
            read.dbus1.overflowed,
        ]
    };
    use oer_soc_espressif_esp32s31_pac::cache::l1_cache_acs_cnt_int_raw as raw;
    for (bus, lane) in [
        raw::L1_IBUS0_OVF_INT_RAW_MASK,
        raw::L1_IBUS1_OVF_INT_RAW_MASK,
        raw::L1_DBUS0_OVF_INT_RAW_MASK,
        raw::L1_DBUS1_OVF_INT_RAW_MASK,
    ]
    .into_iter()
    .enumerate()
    {
        let mut words = memory(0);
        words[raw::OFFSET / 4] = lane;
        let mut one = [false; 4];
        one[bus] = true;
        assert_eq!(overflowed(counting(&mut words).snapshot()), one);
    }
}
