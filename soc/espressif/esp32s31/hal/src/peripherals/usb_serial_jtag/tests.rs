//! The console's parts over host memory from the block's base.

use core::{
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::{vec, vec::Vec};

use oer_ip_espressif_usb_serial_jtag_block::{Bus, Event};
use oer_portable_values_bounded::Set;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_family_drivers_usb_serial_jtag::device;

use super::{
    Fifo, Found, Handler, UsbClocks, UsbSerialJtagBusClock, UsbSerialJtagPhyClockReset, Wiring,
};
use oer_ip_espressif_usb_serial_jtag_block::registers;
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Access, Asked, Direction, Entry, JournalLog, Probe};
use oer_soc_espressif_esp32s31_pac::{
    cnnt_sys::sys_hp_usb_device_ctrl,
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::usb_device_ctrl0,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::usb_device::SIZE / 4]
}

#[test]
fn the_console_parts_read_what_the_block_shows() {
    let (mut words, mut events) = (memory(u32::MAX), memory(u32::MAX));
    let fifo = Fifo::new(registers::Endpoint::host(&mut words).expect("the block"));
    let mut interrupt = Handler::new(registers::Events::host(&mut events).expect("the block"));
    assert!(fifo.has_room());
    assert_eq!(fifo.bus(), Bus::Stands);
    assert!(fifo.has_data());
    assert_eq!(interrupt.take_events(), Set::all());
}

#[test]
fn the_handler_acknowledges_exactly_the_events_it_sampled() {
    let mut events = memory(0);
    // Every status bit but the packet's.
    events[registers::int_st::OFFSET / 4] = !registers::int_st::SERIAL_OUT_RECV_PKT_INT_ST_MASK;
    let mut interrupt = Handler::new(registers::Events::host(&mut events).expect("the block"));
    assert_eq!(
        interrupt.take_events(),
        Event::InEmpty.set() | Event::BusReset.set()
    );
    assert_eq!(
        events[registers::int_clr::OFFSET / 4],
        registers::int_clr::SERIAL_IN_EMPTY_INT_CLR_MASK
            | registers::int_clr::USB_BUS_RESET_INT_CLR_MASK,
        "only the sampled events are cleared"
    );
}

#[test]
fn a_quiet_block_shows_no_room_no_data_and_no_event() {
    let (mut words, mut events) = (memory(0), memory(0));
    let fifo = Fifo::new(registers::Endpoint::host(&mut words).expect("the block"));
    let mut interrupt = Handler::new(registers::Events::host(&mut events).expect("the block"));
    assert!(!fifo.has_room());
    assert_eq!(fifo.bus(), Bus::InReset);
    assert!(!fifo.has_data());
    assert_eq!(interrupt.take_events(), Set::EMPTY);
    let _ = (fifo, interrupt);
    assert!(
        words.iter().chain(&events).all(|word| *word == 0),
        "nothing was acknowledged"
    );
}

type Log = JournalLog<FromFacts>;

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

/// What the three words of the console say.
#[derive(Clone, Copy)]
struct Stood {
    /// The pull-up of D+ and the pads.
    pads: [bool; 2],
    bus_clock: bool,
    phy_clock: bool,
    reset: bool,
}

/// What one access says of the console, by its register.
#[derive(Clone, Copy)]
enum Said {
    Pads([bool; 2]),
    BusClock(bool),
    Phy { clock: bool, reset: bool },
}

impl Said {
    /// What `access` says: the test fails at a register that is none of the three.
    fn by(access: &Access) -> Self {
        let pads = access.by(|at| {
            let word =
                registers::Pads::<Hooked<'_, Probe, instances::UsbDevice>>::new(Block::hooked(at))
                    .read_conf0();
            Self::Pads([word.dp_pullup(), word.usb_pad_enable()])
        });
        let bus = || {
            access.by(|at| {
                let word = UsbSerialJtagBusClock::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
                    Block::hooked(at),
                )
                .read_usb_device_ctrl0();
                Self::BusClock(word.reg_usb_device_apb_clk_en() == ClockGate::Enabled)
            })
        };
        let phy = || {
            access.by(|at| {
                let word =
                    UsbSerialJtagPhyClockReset::<Hooked<'_, Probe, instances::CnntSys>>::new(
                        Block::hooked(at),
                    )
                    .read_sys_hp_usb_device_ctrl();
                Self::Phy {
                    clock: word.sys_usb_device_48m_clk_en() == ClockGate::Enabled,
                    reset: word.sys_usb_device_rst_en() == Reset::Asserted,
                }
            })
        };
        pads.or_else(bus)
            .or_else(phy)
            .unwrap_or_else(|| panic!("no word of the console: {access:?}"))
    }
}

/// `run` over the console of which the three words read `words`: what the writes changed, and
/// how many accesses there were to the block's own word before the first write.
fn on_journal(
    words: [u32; 3],
    run: impl FnOnce(
        &Log,
        &mut device::Device<
            Hooked<'_, Log, instances::UsbDevice>,
            UsbClocks<Hooked<'_, Log, instances::HpSysClkrst>, Hooked<'_, Log, instances::CnntSys>>,
        >,
    ),
) -> (Vec<Did>, bool) {
    let [conf0, bus_clock, phy_clock] = words;
    let log = Log::new(FromFacts);
    assert!(log.block(regions::usb_device::REGION, conf0).is_some());
    assert!(
        log.block(regions::hp_sys_clkrst::REGION, bus_clock)
            .is_some()
    );
    assert!(log.block(regions::cnnt_sys::REGION, phy_clock).is_some());
    {
        let log = &log;
        let mut console = device::Device::new(
            Wiring::new(registers::Pads::new(Block::hooked_at(
                log,
                instances::UsbDevice,
            ))),
            UsbClocks {
                bus: UsbSerialJtagBusClock::new(Block::hooked_at(log, instances::HpSysClkrst)),
                phy: UsbSerialJtagPhyClockReset::new(Block::hooked_at(log, instances::CnntSys)),
            },
        );
        run(log, &mut console);
    }
    let mut stood = Stood {
        pads: [true; 2],
        bus_clock: bus_clock & usb_device_ctrl0::REG_USB_DEVICE_APB_CLK_EN_MASK != 0,
        phy_clock: phy_clock & sys_hp_usb_device_ctrl::SYS_USB_DEVICE_48M_CLK_EN_MASK != 0,
        reset: phy_clock & sys_hp_usb_device_ctrl::SYS_USB_DEVICE_RST_EN_MASK != 0,
    };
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
        let said = Said::by(&access);
        if matches!(said, Said::Pads(_)) {
            // The block answers behind an open clock and a released reset alone.
            read_closed |= !stood.bus_clock || !stood.phy_clock || stood.reset;
        }
        if access.direction == Direction::Read {
            continue;
        }
        match said {
            Said::Pads(pads) => {
                if pads != stood.pads {
                    did.push(Did::OnTheBus(pads != [false; 2]));
                }
                stood.pads = pads;
            }
            Said::BusClock(open) => {
                if open != stood.bus_clock {
                    did.push(Did::BusClock(open));
                }
                stood.bus_clock = open;
            }
            Said::Phy { clock, reset } => {
                if clock != stood.phy_clock {
                    did.push(Did::PhyClock(clock));
                }
                if reset != stood.reset {
                    did.push(Did::Reset(reset));
                }
                (stood.phy_clock, stood.reset) = (clock, reset);
                // The pulse gives the pads back; the journal's memory is no block.
                if reset {
                    stood.pads = [true; 2];
                }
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
        let on = ready(device::on(console, log));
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
            let on = ready(device::on(console, log));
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
        let on = ready(device::on(console, log));
        drop(on);
        let on = ready(device::on(console, log));
        assert_eq!(on.found(), Found::Differs);
    });
}

#[test]
fn the_interrupt_s_part_can_move_into_the_handler_s_storage() {
    fn handler_static<T: Send + 'static>() {}
    handler_static::<super::ConsoleInterrupt>();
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
