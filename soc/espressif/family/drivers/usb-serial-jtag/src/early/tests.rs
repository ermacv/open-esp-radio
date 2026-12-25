//! The writer over the unit's model: what a record does with the room there is, and what it
//! leaves for the driver.

use std::vec::Vec;

use oer_ip_espressif_usb_serial_jtag_block::Wiring;
use oer_portable_values_counter::Ticks;

use super::*;
use crate::bench::{Bench, Place};

std::thread_local! {
    /// The test thread's cycle counter: each sample advances it by one.
    static CYCLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The cycles this thread's counter has given so far.
fn cycles_now() -> u32 {
    CYCLE.with(std::cell::Cell::get)
}

struct Thousand;

impl Waits for Thousand {
    type Counter = ();
    const PATIENCE: Patience<()> = Patience::cycles(Ticks::new(1_000));

    fn cycles() -> Reading<()> {
        CYCLE.with(|cycle| {
            let now = cycle.get();
            cycle.set(now.wrapping_add(1));
            Reading::new(now)
        })
    }
}

/// The chip's part, which an early writer never reaches.
struct Untouched;

impl ClocksAndReset for Untouched {
    fn compare(&self) -> Found {
        panic!("a record asks nothing of the chip")
    }
    fn open(&mut self) {
        panic!("a record opens nothing")
    }
    fn reset(&mut self) {
        panic!("a record resets nothing")
    }
    fn close(&mut self) {
        panic!("a record closes nothing")
    }
}

fn early(block: Bench) -> Early<Place, Untouched, Thousand> {
    Early::new(Parts {
        fifo: block.fifo(),
        handler: block.handler(),
        device: Device::new(Wiring::new(block.pads()), Untouched),
    })
}

fn sent(block: Bench) -> Vec<u8> {
    block.host_reads();
    block.packets().concat()
}

#[test]
fn the_early_writer_writes_and_hands_the_record_over() {
    let block = Bench::new();
    let mut early = early(block);
    assert_eq!(early.text(b"OER_BOOT bootstrap=START\r\n"), Written::Whole);
    assert!(block.is_in_flight(), "the record went to the host");
    assert_eq!(sent(block), b"OER_BOOT bootstrap=START\r\n");
    let (_, _, tally) = early.retire();
    assert_eq!(
        tally,
        Tally::new(),
        "nothing was lost, and a text has no number"
    );
}

/// The host finds the board while the bootstrap prints: the reset of the bus takes what lay
/// there and tells no room. The next record asks for it by an empty packet, so the line after
/// the host's reading goes out.
#[test]
fn a_record_after_a_bus_reset_finds_room_once_the_host_reads() {
    let block = Bench::new();
    let mut early = early(block);
    assert_eq!(early.text(b"before"), Written::Whole);
    block.host_resets_the_bus();
    assert_eq!(early.text(b"during"), Written::Partial { dropped: 6 });
    block.host_releases_the_bus();
    assert_eq!(early.text(b"unread"), Written::Partial { dropped: 6 });
    block.host_reads();
    assert_eq!(early.text(b"after"), Written::Whole);
    block.host_reads();
    assert_eq!(block.packets(), [Vec::new(), b"after".to_vec()]);
}

#[test]
fn what_finds_no_room_is_dropped_and_counted_after_the_wait() {
    let block = Bench::new();
    let mut early = early(block);
    // The host never reads: after one packet the FIFO stays full.
    let record = [b'x'; 100];
    let before = cycles_now();
    assert_eq!(
        early.text(&record),
        Written::Partial { dropped: 36 },
        "a prefix acknowledges nothing"
    );
    let waited = cycles_now().wrapping_sub(before);
    assert!(
        (1_000..1_000 + 3).contains(&waited),
        "the record waited the console's patience once: {waited} cycles"
    );
    assert_eq!(block.in_fifo().len(), 64, "the FIFO took what fit");
    let (_, _, tally) = early.retire();
    assert_eq!(tally.lost(), 36, "the driver is told of the rest");
}

/// The driver goes on where the writer stopped: the number of its next note is the writer's.
#[test]
fn the_driver_is_told_the_number_of_the_next_note() {
    let mut early = early(Bench::new());
    let _ = early.note(&Note::fatal_start(0, 1));
    let _ = early.line(oer_portable_records_diagnostics::typed_line!("up {}", 1_u8));
    let (_, _, mut tally) = early.retire();
    // The second found no room, and the report of a loss there was none to make before it.
    assert_eq!(tally.number(), 2);
}
