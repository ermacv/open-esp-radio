//! The owned S31 console binding. Images select its interrupt entries.
use crate::Esp32s31;
use oer_portable_machine_riscv::OnHart;
use oer_portable_time_contracts_clock::Timer;
use oer_protocols_host_link_wire::Before;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag as hw;
use oer_soc_espressif_family_drivers_usb_serial_jtag::{Endpoint, Interrupt, device};
use oer_soc_espressif_family_interrupt_table::{
    Controller, Entry, InterruptSource, Leaves, Line, LineByte, Open, Router, Table,
    signal::IrqSignal,
};
use oer_soc_espressif_family_platform_executor::Executor;

/// The console's byte stream, of a task of hart 0's executor, while the console is on.
pub type Console<'d> = Endpoint<
    'd,
    Executor<Esp32s31, 0>,
    hw::UsbSerialJtagPlacement,
    device::On<'d, hw::UsbSerialJtagPlacement, hw::UsbClocks>,
>;

/// What the console's interrupt raises, and its stream waits on.
type Signal = IrqSignal<Executor<Esp32s31, 0>, hw::Event>;

/// The console's share of the PLL its device runs from.
pub type ConsoleClock = hw::UsbClockShare;

/// The console, off or as the boot handed it over: its block, the right to its handler, and
/// its share of the PLL. It is lent to its user by [`Self::on`].
#[must_use = "the console's block goes back to nobody"]
pub struct Device<I: Entry> {
    block: hw::UsbConsole,
    line: Line<I>,
    signal: &'static Signal,
    /// What the link goes on from, which the first stream is given.
    before: Before,
    _runs_from: ConsoleClock,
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
            signal,
            before,
            ..
        } = self;
        let (fifo, device) = block.halves();
        let device = device::on(device, timer).await;
        let stream = Endpoint::new(fifo, device, signal, core::mem::take(before));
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

pub struct Binding(Interrupt<Executor<Esp32s31, 0>>);
impl Binding {
    pub const fn new<I, W>() -> Self
    where
        I: Entry<Part = hw::ConsoleInterrupt>,
        W: Entry,
        W::Part: InterruptSource,
    {
        Self(Interrupt::new::<_, I, W>())
    }
    /// The handler of the console's entry: it leaves nothing it read.
    pub fn interrupt(&'static self, part: &mut hw::ConsoleInterrupt) -> Leaves {
        self.0.service(part);
        Leaves::Over
    }
    /// The console's device, its entry bound, of the early writer: no line is written by it
    /// any more.
    pub fn device<C: Controller, I, T: Table>(
        &'static self,
        router: &Router<C, 0, T>,
        early: oer_soc_espressif_esp32s31_hal::system::boot::EarlyConsole,
        token: I,
        clock: ConsoleClock,
    ) -> Device<I>
    where
        C::Byte: LineByte<0>,
        I: Entry<Part = hw::ConsoleInterrupt, Table = T, Byte = C::Byte>,
    {
        let (block, handler, before) = early.retire();
        Device {
            block,
            line: router.bind(token, handler),
            signal: self.0.signal(),
            before,
            _runs_from: clock,
        }
    }
}
