use crate::bench::Unit;
use core::{
    pin::pin,
    task::{Context, Poll, Waker},
};
use oer_ip_espressif_usb_serial_jtag_block::registers::Pads;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Direction, Entry, JournalLog};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Instant;
use std::vec::Vec;

use super::*;

/// What was done, in order: the chip's part by its marks, the block's by its writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Did {
    Open,
    Pads,
    Reset,
    Close,
}

type Log = JournalLog<AsWritten, Did>;

/// The chip's clocks and reset, whose steps the journal keeps.
struct Chip<'l> {
    log: &'l Log,
    stands: Found,
}

impl ClocksAndReset for Chip<'_> {
    type Open = ();

    fn found_open(&self) -> Option<()> {
        Some(())
    }

    fn compare(&self) -> Option<()> {
        (self.stands == Found::AsWanted).then_some(())
    }

    fn open(&mut self) {
        self.log.mark(Did::Open);
    }

    fn reset(&mut self) {
        self.log.mark(Did::Reset);
    }

    fn close(&mut self) {
        self.log.mark(Did::Close);
    }
}

/// `CONF0` as the block's reset leaves it.
///
/// SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
const AS_RESET: u32 = 0x4200;

/// `run` over a block whose pads' word is `pads` and whose chip's part stands so.
fn with(
    pads: u32,
    stands: Found,
    run: impl FnOnce(&Log, &mut Device<Hooked<'_, Log, Unit>, Chip<'_>>),
) -> Vec<Did> {
    let log = Log::marked(AsWritten);
    log.fill(pads);
    {
        let log = &log;
        let words = Block::hooked_at(log, Unit);
        run(
            log,
            &mut Device::new(ShutPads::new(Pads::new(words)), Chip { log, stands }),
        );
    }
    did(&log)
}

fn did(log: &Log) -> Vec<Did> {
    log.entries()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Mark(did) => Some(did),
            Entry::Access(access) => (access.direction == Direction::Write).then_some(Did::Pads),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// A timer that nobody may ask.
struct Unasked;

impl Clock for Unasked {
    fn now(&self) -> Instant {
        panic!("the timer was asked")
    }
}

impl Timer for Unasked {
    async fn wait_until(&self, _: Instant) {
        panic!("the timer was asked")
    }
}

/// A timer at the fifth microsecond, whose time comes at `until` alone.
struct At {
    until: Option<Instant>,
}

impl Clock for At {
    fn now(&self) -> Instant {
        Instant::from_micros(5)
    }
}

impl Timer for At {
    async fn wait_until(&self, deadline: Instant) {
        if self.until != Some(deadline) {
            core::future::pending().await
        }
    }
}

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Every ordinary start finds its console as wanted, and has it at once.
#[test]
fn a_block_that_stands_as_wanted_is_taken_at_once_and_asks_no_timer() {
    let all = with(AS_RESET, Found::AsWanted, |log, device| {
        let Poll::Ready(on) = poll(pin!(on(device, &Unasked))) else {
            panic!("the take waits");
        };
        assert_eq!(on.found(), Found::AsWanted);
        assert_eq!(did(log), []);
    });
    assert_eq!(all, [Did::Pads, Did::Close]);
}

/// Either part of the block's state makes it differ.
#[test]
fn a_block_that_differs_is_off_the_bus_for_the_leave_before_its_reset() {
    for (pads, stands) in [(AS_RESET, Found::Differs), (0, Found::AsWanted)] {
        // Five microseconds, and the ten milliseconds from there.
        let timer = At {
            until: Some(Instant::from_micros(10_005)),
        };
        let all = with(pads, stands, |log, device| {
            let Poll::Ready(on) = poll(pin!(on(device, &timer))) else {
                panic!("the leave is another one");
            };
            assert_eq!(on.found(), Found::Differs);
            assert_eq!(did(log), [Did::Open, Did::Pads, Did::Reset]);
        });
        assert_eq!(
            all,
            [Did::Open, Did::Pads, Did::Reset, Did::Pads, Did::Close]
        );
    }
}

/// The pads lie behind the block's clock and its reset, and a read behind either answers
/// nothing.
#[test]
fn the_pads_are_read_only_where_the_chip_s_part_stands() {
    let log = Log::marked(AsWritten);
    log.fill(AS_RESET);
    let words = Block::hooked_at(&log, Unit);
    let chip = Chip {
        log: &log,
        stands: Found::Differs,
    };
    assert_eq!(
        Device::new(ShutPads::new(Pads::new(words)), chip).compare(),
        Found::Differs
    );
    assert!(log.accesses().is_empty());
}

/// Let go while the device is off the bus, the take ends in the known state.
#[test]
fn a_take_let_go_in_its_wait_ends_in_the_take_down() {
    let all = with(AS_RESET, Found::Differs, |_, device| {
        assert!(poll(pin!(on(device, &At { until: None }))).is_pending());
    });
    assert_eq!(all, [Did::Open, Did::Pads, Did::Pads, Did::Close]);
}

/// Before an executor the wait is the caller's, and the block is reset whatever it answers.
#[test]
fn a_start_without_time_left_has_its_console_all_the_same() {
    for answer in [Ok(()), Err("no time")] {
        let all = with(AS_RESET, Found::Differs, |_, device| {
            assert_eq!(set_up(device, || answer), answer);
        });
        assert_eq!(all, [Did::Open, Did::Pads, Did::Reset]);
    }
}
