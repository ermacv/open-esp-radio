//! The USB Serial/JTAG console on this chip: the early writer before the
//! console's driver exists, the parts the driver is built from, and the
//! fatal note.
//!
//! Platform startup installs the reset root's console parts once ([`install`]) in this
//! chip's one [`Ownership`](oer_soc_espressif_family_drivers_usb_serial_jtag::ownership::Ownership):
//! each early record borrows the endpoint while it writes, until the
//! console's driver takes the parts for good ([`retire_early_writer`]);
//! then every early record goes through the driver
//! ([`oer_soc_espressif_family_drivers_usb_serial_jtag::Endpoint`]). The fatal note
//! ([`fatal_note`]) takes only a free block, for good. A record before the
//! root installed the parts is counted as lost.
//!
//! The driver's block stays on the hart that took it: it is not `Send`, so no other hart's task or handler reaches them
//! (`tests/ui/usb_console_parts_stay_on_their_hart.rs`).
//!
//! The interrupt's part moves once, into the handler's storage, which needs
//! it `Send`; the image's interrupt table routes that handler to the
//! driver's hart. The events' enable is the task's own: alone it lets nobody in.

use core::marker::PhantomData;

use crate::system::root::rights::ConsoleParts;
use oer_ip_espressif_usb_serial_jtag_block::{Fifo, Handler, Wiring};
use oer_portable_memory_placement::Right;
use oer_portable_records_diagnostics::{Note, Patience, Written};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::{Hertz, Reading, Ticks};
use oer_soc_espressif_esp32s31_pac::{
    cnnt_sys::UsbSerialJtagPhyClockReset,
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::UsbSerialJtagBusClock,
    instances,
    ownership::UsbSerialJtagPeripherals,
};
pub use oer_soc_espressif_family_drivers_usb_serial_jtag::device::Found;
use oer_soc_espressif_family_drivers_usb_serial_jtag::device::{self, ClocksAndReset};
pub use oer_soc_espressif_family_drivers_usb_serial_jtag::ownership::RetireError;
use oer_soc_espressif_family_drivers_usb_serial_jtag::ownership::{Console, Ownership};

use crate::system::boot::{FASTEST_CPU, SLOWEST_CPU};
use oer_portable_machine_mmio::{At, Placement};
use oer_portable_machine_riscv::HartCycles;

#[cfg(test)]
mod tests;

/// Where the device's USB Serial/JTAG block lies.
pub type UsbSerialJtagPlacement = At<instances::UsbDevice>;

/// Where the block's bus clock lies (`HP_SYS_CLKRST`).
pub type UsbBusClockPlacement = At<instances::HpSysClkrst>;

/// Where the block's PHY clock and reset lie (`CNNT_SYS`).
pub type UsbPhyClockResetPlacement = At<instances::CnntSys>;

/// The block's clocks and reset: its bus clock, its 48 MHz full-speed PHY
/// clock and its reset.
pub struct UsbClocks<B: Placement = UsbBusClockPlacement, C: Placement = UsbPhyClockResetPlacement>
{
    bus: UsbSerialJtagBusClock<B>,
    phy: UsbSerialJtagPhyClockReset<C>,
}

/// The console's parts as the root installs them: they may reach any hart's
/// early record or fatal note, so they are `Send`; the driver's parts made
/// from them stay on its hart.
pub struct ConsoleRegisters<
    P: Placement = UsbSerialJtagPlacement,
    B: Placement = UsbBusClockPlacement,
    C: Placement = UsbPhyClockResetPlacement,
> {
    fifo: Fifo<P>,
    handler: Handler<P>,
    device: device::Device<P, UsbClocks<B, C>>,
}

/// What an early record may wait for room in the FIFO, at the CPU's
/// fastest rate ([`FASTEST_CPU`]): the host takes a packet in about a millisecond, so ten
/// leave it time for some packets. At a slower CPU the same cycles last
/// longer, up to [`EARLY_RECORD_LONGEST`]; at the fastest the wait is this.
const EARLY_WAIT: Duration = Duration::from_millis(10);

/// The early writer's patience: [`EARLY_WAIT`] in cycles of the fastest
/// CPU, rounded up.
pub const EARLY_PATIENCE: Patience<HartCycles> = const {
    let Some(cycles) = CounterRate::new(FASTEST_CPU).ticks_up(EARLY_WAIT).narrow() else {
        panic!("the early wait's cycles fit the 32-bit counter");
    };
    // The span is read modulo 2^32: the wait must stay well below one wrap at
    // the fastest rate.
    if cycles.reaches(Ticks::new(u32::MAX / 2)) {
        panic!("the early wait lies within half the counter's wrap");
    }
    Patience::cycles(cycles)
};

/// The longest an early record waits for room: [`EARLY_PATIENCE`]'s cycles
/// at the slowest rate the CPU runs at ([`SLOWEST_CPU`]), rounded up. A faster
/// CPU waits shorter. The bootstrap's watchdog counts it after the boot's
/// deadline.
pub const EARLY_RECORD_LONGEST: Duration = early_record_at(SLOWEST_CPU);

/// The longest an early record waits for room while the CPU runs at `cpu`, rounded up.
pub const fn early_record_at(cpu: Hertz) -> Duration {
    CounterRate::new(cpu).time_up(EARLY_PATIENCE.get().wide())
}

impl<P: Placement, B: Placement, C: Placement> Console for ConsoleRegisters<P, B, C> {
    type Counter = HartCycles;
    const PATIENCE: Patience<HartCycles> = EARLY_PATIENCE;

    fn has_room(&self) -> bool {
        self.fifo.has_room()
    }

    fn push(&mut self, byte: u8) {
        self.fifo.push(byte);
    }

    fn send(&mut self) {
        self.fifo.send();
    }

    fn cycles() -> Reading<HartCycles> {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_machine_riscv::cycle32()
        }
        // The host writes no early record over installed parts: its tests
        // install them only. The arm lets host builds type-check the writer.
        #[cfg(not(target_arch = "riscv32"))]
        {
            Reading::new(0)
        }
    }
}

impl ConsoleRegisters {
    /// The root's console partition.
    pub(crate) fn new(peripherals: UsbSerialJtagPeripherals) -> Self {
        let UsbSerialJtagPeripherals {
            usb_serial_jtag_task,
            usb_serial_jtag_irq,
            usb_serial_jtag_pads,
            usb_serial_jtag_bus_clock,
            usb_serial_jtag_phy_clock_reset,
        } = peripherals;
        Self {
            fifo: Fifo::new(usb_serial_jtag_task),
            handler: Handler::new(usb_serial_jtag_irq),
            device: device::Device::new(
                Wiring::new(usb_serial_jtag_pads),
                UsbClocks {
                    bus: usb_serial_jtag_bus_clock,
                    phy: usb_serial_jtag_phy_clock_reset,
                },
            ),
        }
    }
}

pub use oer_ip_espressif_usb_serial_jtag_block::{Event, LEAVE};

/// The holder of the chip's block.
static OWNERSHIP: Ownership<ConsoleRegisters, Right<ConsoleParts>> = Ownership::new();

/// The console's parts and the right to install them, as the root gives them.
pub type ConsoleSetup = (ConsoleRegisters, Right<ConsoleParts>);

/// The driver's interrupt handler registers, which name the console's source.
pub type ConsoleInterrupt = Handler<UsbSerialJtagPlacement>;

/// The driver's device: the block's pads, with the chip's clocks and reset.
pub type ConsoleDevice = device::Device<UsbSerialJtagPlacement, UsbClocks>;

/// Keeps a part on the hart that took it: not `Send`.
type ThisHart = PhantomData<*const ()>;

/// The right to run from the PLL that gives the block's 48 MHz clock.
pub type UsbClockShare = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Share<
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::node::BasebandPll,
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::holder::Console,
>;

impl<B: Placement, C: Placement> ClocksAndReset for UsbClocks<B, C> {
    fn compare(&self) -> Found {
        let phy = self.phy.read_sys_hp_usb_device_ctrl();
        let bus = self.bus.read_usb_device_ctrl0();
        if bus.reg_usb_device_apb_clk_en() == ClockGate::Enabled
            && phy.sys_usb_device_48m_clk_en() == ClockGate::Enabled
            && phy.sys_usb_device_rst_en() == Reset::Released
        {
            Found::AsWanted
        } else {
            Found::Differs
        }
    }

    fn open(&mut self) {
        self.bus.modify_usb_device_ctrl0(|w| {
            w.set_reg_usb_device_apb_clk_en(ClockGate::Enabled);
        });
        self.phy.modify_sys_hp_usb_device_ctrl(|w| {
            w.set_sys_usb_device_48m_clk_en(ClockGate::Enabled)
                .set_sys_usb_device_rst_en(Reset::Released);
        });
    }

    /// The reset gives the block's pads back, and masks every event.
    ///
    /// SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
    fn reset(&mut self) {
        for reset in [Reset::Asserted, Reset::Released] {
            self.phy.modify_sys_hp_usb_device_ctrl(|w| {
                w.set_sys_usb_device_rst_en(reset);
            });
        }
    }

    fn close(&mut self) {
        self.phy.modify_sys_hp_usb_device_ctrl(|w| {
            w.set_sys_usb_device_48m_clk_en(ClockGate::Disabled);
        });
        self.bus.modify_usb_device_ctrl0(|w| {
            w.set_reg_usb_device_apb_clk_en(ClockGate::Disabled);
        });
    }
}

/// The console's block, of no user: the driver's task registers and what puts
/// the device on the host's bus, which stay on their hart.
pub struct UsbConsole<
    P: Placement = UsbSerialJtagPlacement,
    B: Placement = UsbBusClockPlacement,
    C: Placement = UsbPhyClockResetPlacement,
> {
    fifo: Fifo<P>,
    device: device::Device<P, UsbClocks<B, C>>,
    hart: ThisHart,
}

impl<P: Placement, B: Placement, C: Placement> UsbConsole<P, B, C> {
    /// How the block stands. Writes nothing.
    pub fn compare(&self) -> Found {
        self.device.compare()
    }

    /// What the driver's two halves work on: the endpoint, which has a use
    /// while the device is on, and the device.
    pub fn halves(&mut self) -> (&mut Fifo<P>, &mut device::Device<P, UsbClocks<B, C>>) {
        (&mut self.fifo, &mut self.device)
    }
}

/// The driver's block and interrupt of the console's parts.
fn parts<P: Placement, B: Placement, C: Placement>(
    registers: ConsoleRegisters<P, B, C>,
) -> (UsbConsole<P, B, C>, Handler<P>) {
    let ConsoleRegisters {
        fifo,
        handler,
        device,
    } = registers;
    (
        UsbConsole {
            fifo,
            device,
            hart: PhantomData,
        },
        handler,
    )
}

/// Compare the block that the loader or the program before left, before the
/// first early record. Writes nothing.
pub fn compare((registers, _): &ConsoleSetup) -> Found {
    registers.device.compare()
}

/// Set the block up, before an executor exists: `wait` holds for [`LEAVE`]
/// ([`device::set_up`]).
///
/// # Errors
/// `wait`'s own.
pub fn set_up<E>(
    (registers, _): &mut ConsoleSetup,
    wait: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    device::set_up(&mut registers.device, wait)
}

/// Install the console's parts for the early writer, the fatal note and
/// the driver, once, from the reset root.
pub fn install((registers, right): ConsoleSetup) {
    OWNERSHIP.fill(right, registers);
}

/// Writes `note` as one `OER-DIAG:01` line through the early writer, or
/// drops and counts it while another record holds the block or before the
/// root installed the parts. Only [`Written::Whole`] acknowledges the note;
/// [`Written::Retired`] means the driver or the fatal path took the block:
/// the driver writes notes after [`retire_early_writer`].
pub fn early_note(note: &Note<'_>) -> Written {
    OWNERSHIP.write(|writer| writer.note(note))
}

/// Writes `bytes` as they are, for the bootstrap's `OER_BOOT` lines, with
/// the outcomes of [`early_note`].
pub fn early_text(bytes: &[u8]) -> Written {
    OWNERSHIP.write(|writer| writer.text(bytes))
}

/// Bytes the early writer dropped since the last call, for the driver's
/// owner to report: a loss is never silent.
pub fn take_early_lost() -> u32 {
    OWNERSHIP.take_lost()
}

/// Give the block to the console's driver for good, if no one holds it: the
/// driver's block and interrupt; no early record takes the block
/// after this call. Never waits.
///
/// # Errors
/// No parts were installed ([`RetireError::Empty`]), an early record holds
/// the block now ([`RetireError::Busy`]), or the driver or the fatal path
/// took it before ([`RetireError::Taken`]).
pub fn retire_early_writer() -> Result<(UsbConsole, ConsoleInterrupt), RetireError> {
    OWNERSHIP.retire().map(parts)
}

/// Where a fatal note went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a held note is kept for the next boot by the caller"]
pub enum FatalNote {
    /// The block was free: the note went to the host, and the block stays
    /// the fatal path's for good.
    Written,
    /// The console's driver, an early record or an earlier fatal note
    /// holds the block, or the root installed no parts: nothing touched
    /// it, and the caller keeps the note for the next boot.
    Held,
}

/// Writes `note` without waiting, if no one holds the block; the block then
/// stays the fatal path's for good. It never takes the block from its
/// holder, so the console's driver, on any hart, keeps the only owner of
/// the block. Takes no lock and masks nothing.
pub fn fatal_note(note: &Note<'_>) -> FatalNote {
    if OWNERSHIP.write_fatal(note) {
        FatalNote::Written
    } else {
        FatalNote::Held
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a>
    ConsoleRegisters<
        oer_portable_machine_mmio::Host<'a>,
        oer_portable_machine_mmio::Host<'a>,
        oer_portable_machine_mmio::Host<'a>,
    >
{
    /// The console's parts over host memory from each block's base: one
    /// memory for the task's words, one for the shared status and clear
    /// words, one for the pads, one for the bus clock's block and one for the
    /// PHY clock's.
    pub fn host(
        words: &'a mut [u32],
        events: &'a mut [u32],
        pads: &'a mut [u32],
        bus: &'a mut [u32],
        phy: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        Ok(Self {
            fifo: Fifo::new(
                oer_ip_espressif_usb_serial_jtag_block::registers::Endpoint::host(words)?,
            ),
            handler: Handler::new(
                oer_ip_espressif_usb_serial_jtag_block::registers::Events::host(events)?,
            ),
            device: device::Device::new(
                Wiring::new(oer_ip_espressif_usb_serial_jtag_block::registers::Pads::host(pads)?),
                UsbClocks {
                    bus: UsbSerialJtagBusClock::host(bus)?,
                    phy: UsbSerialJtagPhyClockReset::host(phy)?,
                },
            ),
        })
    }
}
