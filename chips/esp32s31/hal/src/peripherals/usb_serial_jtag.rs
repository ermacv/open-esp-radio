//! The USB Serial/JTAG console on this chip: the early writer before the
//! console's driver exists, the parts the driver is built from, and the
//! fatal note.
//!
//! Platform startup installs the reset root's console parts once ([`install`]) in this
//! chip's one [`Ownership`](oer_chips_family_drivers_usb_serial_jtag::ownership::Ownership):
//! each early record borrows the endpoint while it writes, until the
//! console's driver takes the parts for good ([`retire_early_writer`]);
//! then every early record goes through the driver
//! ([`oer_chips_family_drivers_usb_serial_jtag::Endpoint`]). The fatal note
//! ([`fatal_note`]) takes only a free block, for good. A record before the
//! root installed the parts is counted as lost.
//!
//! The driver's endpoint and pads stay on the hart that took them: neither
//! is `Send`, so no other hart's task or handler reaches them
//! (`tests/ui/usb_console_parts_stay_on_their_hart.rs`).
//!
//! The interrupt's part moves once, into the handler's storage, which needs
//! it `Send`; the image's interrupt table routes that handler to the
//! driver's hart. Enabling events takes that part's `Bound` or `Silent`
//! proof, including when the task registers are used directly.

use core::marker::PhantomData;

use oer_chips_esp32s31_pac::{
    cnnt_sys::UsbSerialJtagPhyClockReset,
    hp_sys_clkrst::UsbSerialJtagBusClock,
    instances,
    ownership::UsbSerialJtagPeripherals,
    usb_serial_jtag::{UsbSerialJtagIrq, UsbSerialJtagPads, UsbSerialJtagTask},
};
pub use oer_chips_family_drivers_usb_serial_jtag::ownership::RetireError;
use oer_chips_family_drivers_usb_serial_jtag::ownership::{Console, Ownership};
use oer_chips_family_drivers_usb_serial_jtag::{EndpointRegisters, Events, InterruptRegisters};
use oer_portable_diagnostics::{Note, Patience, Written};
use oer_portable_time::Duration;

use crate::system::boot::{CpuProfile, XTAL_HZ};
use oer_portable_mmio::{Fixed, InterruptSource, Placement};

#[cfg(test)]
mod tests;

/// Where the device's USB Serial/JTAG block lies.
pub type UsbSerialJtagPlacement = Fixed<{ instances::usb_device::BASE }>;

/// Where the block's bus clock lies (`HP_SYS_CLKRST`).
pub type UsbBusClockPlacement = Fixed<{ instances::hp_sys_clkrst::BASE }>;

/// Where the block's PHY clock and reset lie (`CNNT_SYS`).
pub type UsbPhyClockResetPlacement = Fixed<{ instances::cnnt_sys::BASE }>;

/// The block's clocks and reset: its bus clock, its 48 MHz full-speed PHY
/// clock and its reset. They are held with the pads, so that no other
/// owner writes them; nothing here writes them yet. The bootloader hands
/// the block over running, and the console's owner is what will read them
/// at its take and set them up and take them down.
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
    task: Endpoint<P>,
    irq: UsbSerialJtagIrq<P>,
    pads: UsbSerialJtagPads<P>,
    clocks: UsbClocks<B, C>,
}

/// The task's registers of the block, which the early and fatal writers
/// borrow.
pub struct Endpoint<P: Placement = UsbSerialJtagPlacement>(UsbSerialJtagTask<P>);

/// What an early record may wait for room in the FIFO, at the CPU's
/// fastest rate: the host takes a packet in about a millisecond, so ten
/// leave it time for some packets. At a slower CPU the same cycles last
/// longer, up to [`EARLY_RECORD_LONGEST`]; at the fastest the wait is this.
const EARLY_WAIT: Duration = Duration::from_millis(10);

/// The CPU's fastest rate on this chip: the 320 MHz profile, the most any
/// image of ours or the vendor's runs at.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_system/port/soc/esp32s31/Kconfig.cpu` (the CPU's
/// frequencies: 40, 240 and 320 MHz) and [`CpuProfile::Mhz320`].
const FASTEST_CPU_HZ: u32 = CpuProfile::Mhz320.clock().rates.cpu_hz;

/// The CPU's slowest rate while the bootstrap runs: the crystal, on which
/// the ROM runs after a power-on reset; no profile of ours is slower.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/bootloader_support/src/bootloader_clock_init.c:23-25`
/// ("the ROM bootloader is running at 40 MHz" on a power-on reset) and
/// [`XTAL_HZ`].
const SLOWEST_BOOT_CPU_HZ: u32 = XTAL_HZ;

const MICROS_PER_SECOND: u64 = 1_000_000;

/// The early writer's patience: [`EARLY_WAIT`] in cycles of the fastest
/// CPU, rounded up.
pub const EARLY_PATIENCE: Patience = const {
    let cycles = (EARLY_WAIT.as_micros() * FASTEST_CPU_HZ as u64).div_ceil(MICROS_PER_SECOND);
    if cycles > u32::MAX as u64 {
        panic!("the early wait's cycles fit the 32-bit counter");
    }
    // The counter's difference is read modulo 2^32: the wait must stay well
    // below one wrap at the fastest rate.
    if cycles > (u32::MAX / 2) as u64 {
        panic!("the early wait lies within half the counter's wrap");
    }
    Patience::cycles(cycles as u32)
};

/// The longest an early record waits for room: [`EARLY_PATIENCE`]'s cycles
/// at the slowest rate the CPU runs at during the boot, rounded up. A faster
/// CPU waits shorter. The bootstrap's watchdog counts it after the boot's
/// deadline.
pub const EARLY_RECORD_LONGEST: Duration = Duration::from_micros(
    (EARLY_PATIENCE.get() as u64 * MICROS_PER_SECOND).div_ceil(SLOWEST_BOOT_CPU_HZ as u64),
);

impl<P: Placement, B: Placement, C: Placement> Console for ConsoleRegisters<P, B, C> {
    type Endpoint = Endpoint<P>;
    const PATIENCE: Patience = EARLY_PATIENCE;

    fn endpoint(&mut self) -> &mut Endpoint<P> {
        &mut self.task
    }

    fn cycles() -> u32 {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_riscv::cycle32()
        }
        // The host writes no early record over installed parts: its tests
        // install them only. The arm lets host builds type-check the writer.
        #[cfg(not(target_arch = "riscv32"))]
        {
            0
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
            task: Endpoint(usb_serial_jtag_task),
            irq: usb_serial_jtag_irq,
            pads: usb_serial_jtag_pads,
            clocks: UsbClocks {
                bus: usb_serial_jtag_bus_clock,
                phy: usb_serial_jtag_phy_clock_reset,
            },
        }
    }
}

/// The holder of the chip's block.
static OWNERSHIP: Ownership<ConsoleRegisters> = Ownership::new();

/// The driver's task registers.
pub type ConsoleEndpoint = UsbEndpoint;

/// The driver's interrupt handler registers.
pub type ConsoleInterrupt = UsbInterrupt;

/// Keeps a part on the hart that took it: not `Send`.
type ThisHart = PhantomData<*const ()>;

/// The task's registers of the console, which stay on their hart.
pub struct UsbEndpoint<P: Placement = UsbSerialJtagPlacement>(Endpoint<P>, ThisHart);

/// The interrupt handler's registers of the console; the part names the
/// console's interrupt source.
pub struct UsbInterrupt<P: Placement = UsbSerialJtagPlacement>(UsbSerialJtagIrq<P>);

impl<P: Placement> InterruptSource for UsbInterrupt<P> {
    const SOURCE: u16 = <UsbSerialJtagIrq<P> as InterruptSource>::SOURCE;
}

/// The console's pads, with the block's clocks and reset, which stay on
/// their hart.
pub struct UsbPads<
    P: Placement = UsbSerialJtagPlacement,
    B: Placement = UsbBusClockPlacement,
    C: Placement = UsbPhyClockResetPlacement,
> {
    pads: UsbSerialJtagPads<P>,
    clocks: UsbClocks<B, C>,
    hart: ThisHart,
}

/// The block's words as the bootloader handed them over: its pads'
/// configuration, its bus clock, its PHY clock and its reset. Nothing of
/// ours writes the clocks and the reset, and only [`UsbPads::disconnect`]
/// the pads, so they read as received until then.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UsbReceived {
    pub pads: oer_chips_esp32s31_pac::usb_serial_jtag::conf0::R,
    pub bus_clock: oer_chips_esp32s31_pac::hp_sys_clkrst::usb_device_ctrl0::R,
    pub phy_clock_reset: oer_chips_esp32s31_pac::cnnt_sys::sys_hp_usb_device_ctrl::R,
}

impl<P: Placement, B: Placement, C: Placement> UsbPads<P, B, C> {
    /// The block's words as received ([`UsbReceived`]); it writes nothing.
    #[must_use]
    pub fn received(&self) -> UsbReceived {
        UsbReceived {
            pads: self.pads.read_conf0(),
            bus_clock: self.clocks.bus.read_usb_device_ctrl0(),
            phy_clock_reset: self.clocks.phy.read_sys_hp_usb_device_ctrl(),
        }
    }

    /// Takes the USB Serial/JTAG off its pads and drops its pull-ups: the
    /// host sees the device leave USB. The block's clocks and reset are left
    /// as they are.
    pub fn disconnect(self) {
        let Self { mut pads, .. } = self;
        pads.modify_conf0(|pads| {
            pads.set_pad_pull_override()
                .clear_dp_pullup()
                .clear_dm_pullup()
                .clear_usb_pad_enable();
        });
    }
}

/// The driver's endpoint, interrupt and pads of the console's parts.
fn parts<P: Placement, B: Placement, C: Placement>(
    registers: ConsoleRegisters<P, B, C>,
) -> (UsbEndpoint<P>, UsbInterrupt<P>, UsbPads<P, B, C>) {
    let ConsoleRegisters {
        task,
        irq,
        pads,
        clocks,
    } = registers;
    (
        UsbEndpoint(task, PhantomData),
        UsbInterrupt(irq),
        UsbPads {
            pads,
            clocks,
            hart: PhantomData,
        },
    )
}

impl<P: Placement> EndpointRegisters for Endpoint<P> {
    type Interrupt = UsbInterrupt<P>;

    fn has_room(&self) -> bool {
        self.0.read_ep1_conf().serial_in_ep_data_free()
    }

    fn push(&mut self, byte: u8) {
        self.0.push_ep1(byte);
    }

    fn send(&mut self) {
        self.0.trigger_ep1_conf_wr_done();
    }

    fn has_data(&self) -> bool {
        self.0.read_ep1_conf().serial_out_ep_data_avail()
    }

    fn pop(&mut self) -> u8 {
        self.0.pop_ep1()
    }

    fn enable_events(
        &mut self,
        _authority: &impl oer_chips_family_platform_interrupt_table::EventAuthority<Self::Interrupt>,
    ) {
        self.0.modify_int_ena(|enables| {
            enables
                .set_serial_in_empty_int_ena()
                .set_serial_out_recv_pkt_int_ena();
        });
    }
}

impl<P: Placement> EndpointRegisters for UsbEndpoint<P> {
    type Interrupt = UsbInterrupt<P>;

    fn has_room(&self) -> bool {
        self.0.has_room()
    }

    fn push(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn send(&mut self) {
        self.0.send();
    }

    fn has_data(&self) -> bool {
        self.0.has_data()
    }

    fn pop(&mut self) -> u8 {
        self.0.pop()
    }

    fn enable_events(
        &mut self,
        authority: &impl oer_chips_family_platform_interrupt_table::EventAuthority<Self::Interrupt>,
    ) {
        self.0.enable_events(authority);
    }
}

impl<P: Placement> InterruptRegisters for UsbInterrupt<P> {
    /// Sample the console's two events and acknowledge exactly those.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_ll.h`
    /// (`usb_serial_jtag_ll_get_intsts_mask`, `usb_serial_jtag_ll_clr_intsts_mask`).
    fn take_events(&mut self) -> Events {
        let status = self.0.sample_usb_serial_jtag_interrupt();
        let events = Events {
            in_empty: status.serial_in_empty_int_st(),
            out_received: status.serial_out_recv_pkt_int_st(),
        };
        if !status.is_clear() {
            self.0.acknowledge_usb_serial_jtag_interrupt(status);
        }
        events
    }
}

/// The console's parts were installed before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Installed;

/// Install the console's parts for the early writer, the fatal note and
/// the driver, once, from the reset root.
pub fn install(registers: ConsoleRegisters) -> Result<(), Installed> {
    install_in(&OWNERSHIP, registers)
}

fn install_in<T: Console>(ownership: &Ownership<T>, registers: T) -> Result<(), Installed> {
    ownership.install(registers).map_err(|_| Installed)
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
/// driver's endpoint, interrupt and pads; no early record takes the block
/// after this call. Never waits.
///
/// # Errors
/// No parts were installed ([`RetireError::Empty`]), an early record holds
/// the block now ([`RetireError::Busy`]), or the driver or the fatal path
/// took it before ([`RetireError::Taken`]).
pub fn retire_early_writer() -> Result<(ConsoleEndpoint, ConsoleInterrupt, UsbPads), RetireError> {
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
        oer_portable_mmio::Host<'a>,
        oer_portable_mmio::Host<'a>,
        oer_portable_mmio::Host<'a>,
    >
{
    /// The console's parts over host memory from each block's base: one
    /// memory for the task's and the handler's divided words, one for the
    /// pads, one for the bus clock's block and one for the PHY clock's.
    pub fn host(
        words: &'a mut [u32],
        pads: &'a mut [u32],
        bus: &'a mut [u32],
        phy: &'a mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        let (task, irq) = oer_chips_esp32s31_pac::usb_serial_jtag::usb_device_host(words)?;
        Ok(Self {
            task: Endpoint(task),
            irq,
            pads: UsbSerialJtagPads::host(pads)?,
            clocks: UsbClocks {
                bus: UsbSerialJtagBusClock::host(bus)?,
                phy: UsbSerialJtagPhyClockReset::host(phy)?,
            },
        })
    }
}
