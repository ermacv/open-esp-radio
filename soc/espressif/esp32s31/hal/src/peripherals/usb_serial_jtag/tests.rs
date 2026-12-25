//! The console's parts over host memory from the block's base.
//!
//! Word offsets are ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h`'s (`EP1` 0x0,
//! `EP1_CONF` 0x4, `INT_ST` 0xc, `INT_ENA` 0x10, `INT_CLR` 0x14, `CONF0`
//! 0x18).

use core::{
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::{vec, vec::Vec};

use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;

use oer_portable_values_bounded::Set;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_family_drivers_usb_serial_jtag::{
    Bus, EndpointRegisters, Event, InterruptRegisters,
};

use super::{
    ConsoleRegisters, Endpoint, Fifo, Found, PhantomData, UsbClocks, UsbConsole, UsbEndpoint,
    UsbLevel, UsbSerialJtagBusClock, UsbSerialJtagPhyClockReset, Wiring, parts,
};
use oer_ip_espressif_usb_serial_jtag_block::registers;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Asked, Direction, Entry, JournalLog};
use oer_soc_espressif_esp32s31_testing_models::regions;

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::usb_device::SIZE / 4]
}

/// The bus clock's and the PHY clock's blocks, filled with `fill`.
fn clocks(fill: u32) -> (Vec<u32>, Vec<u32>) {
    (
        vec![fill; instances::hp_sys_clkrst::SIZE / 4],
        vec![fill; instances::cnnt_sys::SIZE / 4],
    )
}

#[test]
fn the_console_parts_read_what_the_block_shows() {
    let (mut words, mut events, mut pads) = (memory(u32::MAX), memory(u32::MAX), memory(0));
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut events, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (UsbConsole { endpoint, .. }, mut interrupt) = parts(registers);
    assert!(endpoint.has_room());
    assert_eq!(endpoint.bus(), Bus::Stands);
    assert!(endpoint.has_data());
    assert_eq!(interrupt.take_events(), Set::all());
}

#[test]
fn the_handler_acknowledges_exactly_the_events_it_sampled() {
    let (mut words, mut events, mut pads) = (memory(0), memory(0), memory(0));
    // SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h`: `SERIAL_IN_EMPTY`
    // bit 3, `SERIAL_OUT_RECV_PKT` bit 2, `USB_BUS_RESET` bit 9; every other status bit set too.
    events[0xc / 4] = !(1 << 2);
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut events, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (_console, mut interrupt) = parts(registers);
    assert_eq!(
        interrupt.take_events(),
        Event::InEmpty.set() | Event::BusReset.set()
    );
    assert_eq!(
        events[0x14 / 4],
        1 << 3 | 1 << 9,
        "only the sampled events are cleared"
    );
}

#[test]
fn a_quiet_block_shows_no_room_no_data_and_no_event() {
    let (mut words, mut events, mut pads) = (memory(0), memory(0), memory(0));
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut events, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (UsbConsole { endpoint, .. }, mut interrupt) = parts(registers);
    assert!(!endpoint.has_room());
    assert_eq!(endpoint.bus(), Bus::InReset);
    assert!(!endpoint.has_data());
    assert_eq!(interrupt.take_events(), Set::EMPTY);
    let _ = (endpoint, interrupt);
    assert!(
        words.iter().chain(&events).all(|word| *word == 0),
        "nothing was acknowledged"
    );
}

type Log = JournalLog<AsWritten>;

fn poll<F: Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// What `future` gives at its first poll.
fn ready<F: Future>(future: F) -> F::Output {
    match poll(pin!(future)) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the take waits"),
    }
}

/// `CONF0` as the block's reset leaves it, the bus clock on, and the PHY clock on with the
/// reset released.
///
/// SOURCE: HW_S31_USB_BLOCK_RESET_20261225, HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129.
const AS_WANTED: [u32; 3] = [0x4200, 1, 1 << 30];

/// What was done to the console's device, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Did {
    BusClock(bool),
    PhyClock(bool),
    Reset(bool),
    /// The pull-up of D+ and the pads together.
    OnTheBus(bool),
    /// So many microseconds, on the timer.
    Waited(u64),
}

/// A switch: which of the three words it lies in, its bits, and what their change is.
type Switch = (usize, u32, fn(bool) -> Did);

/// `run` over the console of which the three words read `words`: what the writes changed, and
/// how many accesses there were to the block's own word before the first write.
fn on_journal(
    words: [u32; 3],
    run: impl FnOnce(&Log, &mut UsbConsole<Hooked<'_, Log>, Hooked<'_, Log>, Hooked<'_, Log>>),
) -> (Vec<Did>, bool) {
    // SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h` (`CONF0` at 0x18: `DP_PULLUP` bit 9,
    // `USB_PAD_ENABLE` bit 14), `hp_sys_clkrst_reg.h` (`USB_DEVICE_CTRL0` at 0x144, bit 0) and
    // `cnnt_sys_reg.h` (`HP_USB_DEVICE_CTRL` at 0x34, the 48 MHz clock bit 30, the reset bit 31).
    let [conf0, bus_clock, phy_clock] = words;
    let mut log = Log::new(AsWritten);
    let block = log.block(regions::usb_device::REGION, conf0);
    let bus = log.block(regions::hp_sys_clkrst::REGION, bus_clock);
    let phy = log.block(regions::cnnt_sys::REGION, phy_clock);
    {
        let log = &log;
        let hooked = "the journal holds the block";
        let mut console = UsbConsole {
            endpoint: UsbEndpoint(
                Endpoint(Fifo::new(registers::Endpoint::new(
                    Block::hooked(log, block).expect(hooked),
                ))),
                PhantomData,
            ),
            level: UsbLevel {
                pads: Wiring::new(registers::Pads::new(
                    Block::hooked(log, block).expect(hooked),
                )),
                clocks: UsbClocks {
                    bus: UsbSerialJtagBusClock::new(Block::hooked(log, bus).expect(hooked)),
                    phy: UsbSerialJtagPhyClockReset::new(Block::hooked(log, phy).expect(hooked)),
                },
            },
        };
        run(log, &mut console);
    }
    let mut stood = [conf0, bus_clock, phy_clock];
    let mut did = Vec::new();
    let mut read_closed = false;
    for entry in log.entries() {
        let access = match entry {
            Entry::Access(access) => access,
            Entry::Asked(Asked::Wait(length)) => {
                did.push(Did::Waited(length.as_micros()));
                continue;
            }
            other => panic!("{other:?}"),
        };
        let bits: &[Switch] = match access.region.name() {
            "usb_device" => {
                // The block answers behind an open clock and a released reset alone.
                read_closed |= stood[1] & 1 == 0 || stood[2] >> 30 != 1;
                assert_eq!(access.offset.get(), 0x18, "{access:?}");
                &[(0, 1 << 9 | 1 << 14, Did::OnTheBus)]
            }
            "hp_sys_clkrst" => {
                assert_eq!(access.offset.get(), 0x144, "{access:?}");
                &[(1, 1, Did::BusClock)]
            }
            "cnnt_sys" => {
                assert_eq!(access.offset.get(), 0x34, "{access:?}");
                &[(2, 1 << 30, Did::PhyClock), (2, 1 << 31, Did::Reset)]
            }
            other => panic!("{other}"),
        };
        if access.direction == Direction::Write {
            for (word, mask, name) in bits {
                if (stood[*word] ^ access.value) & mask != 0 {
                    did.push(name(access.value & mask != 0));
                }
            }
            stood[bits[0].0] = access.value;
            // The pulse gives the pads back; the journal's memory is no block.
            if access.region.name() == "cnnt_sys" && access.value >> 31 == 1 {
                stood[0] = 0x4200;
            }
        }
    }
    (did, read_closed)
}

/// The end of the guard, whatever stood before it.
const DOWN: [Did; 3] = [
    Did::OnTheBus(false),
    Did::PhyClock(false),
    Did::BusClock(false),
];

#[test]
fn a_console_that_stands_as_wanted_is_written_by_nobody_until_its_guard_ends() {
    let (did, read_closed) = on_journal(AS_WANTED, |log, console| {
        let (_, on) = ready(console.on(log));
        assert_eq!(on.found(), Found::AsWanted);
        assert!(
            log.accesses()
                .iter()
                .all(|access| access.direction == Direction::Read)
        );
        drop(on);
    });
    assert_eq!(did, DOWN);
    assert!(!read_closed);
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

/// Every ordinary start finds its console as wanted, and has it at once.
#[test]
fn a_console_that_stands_as_wanted_asks_no_timer() {
    on_journal(AS_WANTED, |_, console| {
        let (_, on) = ready(console.on(&Unasked));
        assert_eq!(on.found(), Found::AsWanted);
    });
}

/// A timer whose time does not come.
struct Never;

impl Clock for Never {
    fn now(&self) -> Instant {
        Instant::from_micros(0)
    }
}

impl Timer for Never {
    async fn wait_until(&self, _: Instant) {
        core::future::pending().await
    }
}

/// A take let go while the device is off the bus ends in the take-down: no clock stays on and
/// no reset is made.
#[test]
fn a_take_let_go_in_its_wait_leaves_the_console_down() {
    let [_, bus, phy] = AS_WANTED;
    let (did, _) = on_journal([0, bus, phy], |_, console| {
        let mut taken = pin!(console.on(&Never));
        assert!(poll(taken.as_mut()).is_pending());
    });
    assert_eq!(did, [Did::PhyClock(false), Did::BusClock(false)]);
}

/// Before an executor the wait is the caller's, and the block is reset whatever it answers.
#[test]
fn a_start_without_time_left_has_its_console_all_the_same() {
    for answer in [Ok(()), Err("no time")] {
        let (did, _) = on_journal([0, 1, 1 << 30], |_, console| {
            assert_eq!(console.level.set_up(|| answer), answer);
        });
        assert_eq!(did, [Did::Reset(true), Did::Reset(false)]);
    }
}

/// Each compared word that is another one gives the one set-up: the host is told that the
/// device left before the block forgets its address.
#[test]
fn a_console_with_another_word_leaves_the_bus_before_its_one_reset() {
    let [conf0, bus, phy] = AS_WANTED;
    for (words, first) in [
        ([conf0 ^ 1 << 15, bus, phy], &[][..]),
        ([conf0, 0, phy], &[Did::BusClock(true)]),
        ([conf0, bus, 0], &[Did::PhyClock(true)]),
        ([conf0, bus, phy | 1 << 31], &[Did::Reset(false)]),
    ] {
        let (did, read_closed) = on_journal(words, |log, console| {
            let (_, on) = ready(console.on(log));
            assert_eq!(on.found(), Found::Differs, "{words:x?}");
            drop(on);
        });
        let set_up = [
            Did::OnTheBus(false),
            Did::Waited(10_000),
            Did::Reset(true),
            Did::Reset(false),
        ];
        let expected: Vec<_> = first.iter().chain(&set_up).chain(&DOWN).copied().collect();
        assert_eq!(did, expected, "{words:x?}");
        assert!(!read_closed, "{words:x?}");
    }
}

/// What a guard's end leaves is what the next take sets up.
#[test]
fn a_console_taken_down_is_set_up_by_its_next_take() {
    on_journal(AS_WANTED, |log, console| {
        let (_, on) = ready(console.on(log));
        drop(on);
        let (_, on) = ready(console.on(log));
        assert_eq!(on.found(), Found::Differs);
    });
}

#[test]
fn the_interrupt_registers_and_the_installed_parts_can_move_between_contexts() {
    fn handler_static<T: Send + 'static>() {}
    handler_static::<super::ConsoleInterrupt>();
    handler_static::<super::ConsoleRegisters>();
}

#[test]
fn an_early_record_waits_ten_milliseconds_at_the_fastest_cpu_and_eight_times_that_at_the_crystal() {
    // The patience is ten milliseconds of the 320 MHz CPU.
    assert_eq!(
        u64::from(super::EARLY_PATIENCE.get().count()),
        320_000_000 / 1_000 * 10
    );
    // On the 40 MHz crystal the same cycles last eight times longer.
    assert_eq!(super::EARLY_RECORD_LONGEST.as_micros(), 80_000);
}
