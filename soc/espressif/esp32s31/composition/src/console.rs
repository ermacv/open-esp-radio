//! The owned S31 console binding. Images select its interrupt entries.
use crate::Esp32s31;
use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag as hw;
use oer_soc_espressif_family_drivers_usb_serial_jtag::{Endpoint, Interrupt};
use oer_soc_espressif_family_interrupt_table::{
    Controller, Entry, InterruptSource, Leaves, LineByte, Router, Table,
};
use oer_soc_espressif_family_platform_executor::Executor;

pub struct Pads(hw::UsbPads);
impl Pads {
    /// The console's words as the loader handed them over.
    #[must_use]
    pub fn received(&self) -> hw::UsbReceived {
        self.0.received()
    }
    pub fn disconnect(self) {
        self.0.disconnect();
    }
}

/// The console's byte stream, of a task of hart 0's executor.
pub type Console = Endpoint<Executor<Esp32s31, 0>, hw::ConsoleEndpoint>;
pub struct Binding(Interrupt<Executor<Esp32s31, 0>, hw::ConsoleInterrupt>);
/// Why the early writer kept the block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unavailable {
    Empty,
    Busy,
    Taken,
}
/// The console did not open: why, and the interrupt's token back.
pub struct NotOpened<I> {
    pub why: Unavailable,
    pub token: I,
}
impl Binding {
    pub const fn new<I, W>() -> Self
    where
        I: Entry<Part = hw::ConsoleInterrupt>,
        W: Entry,
        W::Part: InterruptSource,
    {
        Self(Interrupt::new::<I, W>())
    }
    /// The handler of the console's entry: it leaves nothing it read.
    pub fn interrupt(&'static self, part: &mut hw::ConsoleInterrupt) -> Leaves {
        self.0.service(part);
        Leaves::Over
    }
    /// Open the console on `hart`, its line open for the program's life.
    ///
    /// # Errors
    /// [`NotOpened`]: the early writer kept the block.
    pub fn open<const H: u8, C: Controller, I, T: Table>(
        &'static self,
        hart: &OnHart<H>,
        router: &Router<C, H, T>,
        token: I,
    ) -> Result<(Console, Pads), NotOpened<I>>
    where
        C::Byte: LineByte<H>,
        I: Entry<Part = hw::ConsoleInterrupt, Table = T, Byte = C::Byte>,
    {
        let (endpoint, interrupt, pads) = match hw::retire_early_writer() {
            Ok(parts) => parts,
            Err(error) => {
                let why = match error {
                    hw::RetireError::Empty => Unavailable::Empty,
                    hw::RetireError::Busy => Unavailable::Busy,
                    hw::RetireError::Taken => Unavailable::Taken,
                };
                return Err(NotOpened { why, token });
            }
        };
        router.bind(token, interrupt).open_for_good(hart);
        Ok((Endpoint::new(endpoint, self.0.signal()), Pads(pads)))
    }
}
pub fn early(
    note: &oer_portable_records_diagnostics::Note<'_>,
) -> oer_portable_records_diagnostics::Written {
    hw::early_note(note)
}
pub fn early_text(bytes: &[u8]) -> oer_portable_records_diagnostics::Written {
    hw::early_text(bytes)
}
pub fn take_early_lost() -> u32 {
    hw::take_early_lost()
}
