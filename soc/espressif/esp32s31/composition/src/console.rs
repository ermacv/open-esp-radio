//! The owned S31 console binding. Images select its interrupt entries.
use crate::Esp32s31;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::Place;
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_host_link_wire::Before;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag as hw;
use oer_soc_espressif_esp32s31_hal::system::root::{ConsoleAtStart, ConsoleEvents};
use oer_soc_espressif_family_drivers_usb_serial_jtag::{Endpoint, Events, Hears, Raises, device};
use oer_soc_espressif_family_interrupt_table::{
    Controller, Entry, Leaves, Line, LineByte, Open, Router, Table, WithPend,
};
use oer_soc_espressif_family_platform_executor::HandlerNotify;

/// The console's byte stream, of one task, while the console is on.
pub type Console<'d> = Endpoint<
    'd,
    HandlerNotify<Esp32s31>,
    hw::UsbSerialJtagPlacement,
    device::On<'d, hw::UsbSerialJtagPlacement, hw::UsbClocks>,
>;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// What the console's handler tells its stream.
    static EVENTS: Place<ConsoleEvents, Events<HandlerNotify<Esp32s31>>> = Place::new(Events::new()), in critical_data "console_usb";
}

/// The part of the console's entry: its events' words, and what tells its stream of them.
pub type Part = WithPend<hw::ConsoleInterrupt, Raises<'static, HandlerNotify<Esp32s31>>>;

/// The handler of the console's entry: it leaves nothing it read.
pub fn interrupt(part: &mut Part) -> Leaves {
    oer_soc_espressif_family_drivers_usb_serial_jtag::service(&mut part.part, &part.pend);
    Leaves::Over
}

/// The console's share of the PLL its device runs from.
pub type ConsoleClock = hw::UsbClockShare;

/// The console, off or as the boot handed it over: its block, the right to its handler, and
/// its share of the PLL. It is lent to its user by [`Self::on`].
#[must_use = "the console's block goes back to nobody"]
pub struct Device<I: Entry> {
    block: hw::UsbConsole,
    line: Line<I>,
    hears: Hears<'static, HandlerNotify<Esp32s31>>,
    /// What the link goes on from, which the first stream is given.
    before: Before,
    runs_from: ConsoleClock,
}

/// The console off, without its share of the PLL, which may go off now. It goes back into
/// a [`Device`] by the share alone.
#[must_use = "the console's block goes back to nobody"]
pub struct AtRest<I: Entry> {
    block: hw::UsbConsole,
    line: Line<I>,
    hears: Hears<'static, HandlerNotify<Esp32s31>>,
    before: Before,
}

impl<I: Entry> AtRest<I> {
    /// The console with its share of the PLL again. Writes nothing.
    pub fn sharing(self, clock: ConsoleClock) -> Device<I> {
        let Self {
            block,
            line,
            hears,
            before,
        } = self;
        Device {
            block,
            line,
            hears,
            before,
            runs_from: clock,
        }
    }
}

impl<I: Entry> Device<I> {
    /// Give the console's share of the PLL back. It is off by then: its last guard ([`On`]) took it off the
    /// host's bus and closed its clocks. A console no guard of this program had is on, as the
    /// boot handed it over, and goes with the PLL without a leave.
    pub fn rest(self) -> (AtRest<I>, ConsoleClock) {
        let Self {
            block,
            line,
            hears,
            before,
            runs_from,
        } = self;
        let rest = AtRest {
            block,
            line,
            hears,
            before,
        };
        (rest, runs_from)
    }
}

impl<I: Entry<Byte: LineByte<0>>> Device<I> {
    /// How the block stands. Writes nothing.
    pub fn compare(&mut self) -> hw::Found {
        self.block.compare()
    }

    /// Have the console for as long as the guard lives. The block is compared with what is
    /// wanted. One that stands so, as every start finds it behind its bootstrap, waits for
    /// nothing; one that differs is set up, which waits on `timer` for the host to see the
    /// device leave ([`On::found`]). Then its events are enabled, and its line opened last. Let
    /// go before its end, it leaves the console off.
    pub async fn on<'d, W: Timer>(&'d mut self, hart: &'d OnHart<0>, timer: &W) -> On<'d, I> {
        let Self {
            block,
            line,
            hears,
            before,
            ..
        } = self;
        let (fifo, device) = block.halves();
        let device = device::on(device, timer).await;
        let stream = Endpoint::new(fifo, device, hears, core::mem::take(before));
        On {
            _line: line.open(hart),
            stream,
        }
    }
}

/// The console, on. Its end closes the line, masks the events, takes the device off the host's
/// bus and closes its clocks, in this order: that of its fields.
#[must_use = "the console is on for as long as its guard lives"]
pub struct On<'d, I: Entry<Byte: LineByte<0>>> {
    _line: Open<'d, I, 0>,
    /// With the device, which goes off behind the stream's end.
    stream: Console<'d>,
}

impl<'d, I: Entry<Byte: LineByte<0>>> On<'d, I> {
    /// The byte stream.
    pub fn stream(&mut self) -> &mut Console<'d> {
        &mut self.stream
    }

    /// How the console was found as it was switched on.
    pub const fn found(&self) -> hw::Found {
        self.stream.on().found()
    }
}

/// The console's device, its entry bound, of the early writer: no line is written by it
/// any more.
pub fn device<C: Controller, I, T: Table>(
    router: &Router<C, 0, T>,
    ConsoleAtStart { early, events }: ConsoleAtStart,
    token: I,
    clock: ConsoleClock,
) -> Device<I>
where
    C::Byte: LineByte<0>,
    I: Entry<Part = Part, Table = T, Byte = C::Byte>,
{
    let (block, handler, before) = early.retire();
    let (raises, hears) = EVENTS.take(events).split();
    let part = WithPend {
        part: handler,
        pend: raises,
    };
    Device {
        block,
        line: router.bind(token, part),
        hears,
        before,
        runs_from: clock,
    }
}
