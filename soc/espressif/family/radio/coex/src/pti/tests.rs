use super::{PRIORITIES, priority};
use oer_portable_values_bounded::Index;

/// The events that this tree programs, by their numbers.
#[test]
fn the_cold_mac_s_events_and_the_grant_protect_s_have_the_vendor_s_priorities() {
    let known = [
        priority::<1>(),
        priority::<3>(),
        priority::<10>(),
        priority::<15>(),
        priority::<48>(),
    ];
    assert_eq!(
        known.map(|priority| priority.index().get()),
        [5, 7, 3, 1, 15]
    );
}

/// The table read by an event's index and at the build answers the same, its first and its last
/// event among them.
#[test]
fn an_event_s_index_reads_the_same_table() {
    for (event, known) in [
        (Index::constant::<0>(), priority::<0>()),
        (Index::constant::<36>(), priority::<36>()),
        (Index::constant::<48>(), priority::<48>()),
    ] {
        assert_eq!(event.read(&PRIORITIES), known);
    }
}
