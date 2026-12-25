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
use oer_ip_espressif_usb_serial_jtag_block::{
    Fifo, LEAVE, Standing, Wiring,
    registers::{Events, Outputs},
};
use oer_portable_memory_placement::Right;
use oer_portable_records_diagnostics::{Note, Patience, Written};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, hold};
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_bounded::Set;
use oer_portable_values_counter::{Hertz, Reading, Ticks};
use oer_soc_espressif_esp32s31_pac::{
    cnnt_sys::UsbSerialJtagPhyClockReset,
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::UsbSerialJtagBusClock,
    instances,
    ownership::UsbSerialJtagPeripherals,
};
pub use oer_soc_espressif_family_drivers_usb_serial_jtag::ownership::RetireError;
use oer_soc_espressif_family_drivers_usb_serial_jtag::ownership::{Console, Ownership};
use oer_soc_espressif_family_drivers_usb_serial_jtag::{
    Bus, EndpointRegisters, Event, InterruptRegisters,
};

use crate::system::boot::{FASTEST_CPU, SLOWEST_CPU};
use crate::system::cycles::CycleCounter;
use oer_portable_machine_mmio::{At, InterruptSource, Placement};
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
    task: Endpoint<P>,
    irq: Events<P>,
    level: UsbLevel<P, B, C>,
}

/// The task's registers of the block, which the early and fatal writers
/// borrow.
pub struct Endpoint<P: Placement = UsbSerialJtagPlacement>(Fifo<P>);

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
    type Endpoint = Endpoint<P>;
    type Counter = HartCycles;
    const PATIENCE: Patience<HartCycles> = EARLY_PATIENCE;

    fn endpoint(&mut self) -> &mut Endpoint<P> {
        &mut self.task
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
            task: Endpoint(Fifo::new(usb_serial_jtag_task)),
            irq: usb_serial_jtag_irq,
            level: UsbLevel {
                pads: Wiring::new(usb_serial_jtag_pads),
                clocks: UsbClocks {
                    bus: usb_serial_jtag_bus_clock,
                    phy: usb_serial_jtag_phy_clock_reset,
                },
            },
        }
    }
}

/// The holder of the chip's block.
static OWNERSHIP: Ownership<ConsoleRegisters, Right<ConsoleParts>> = Ownership::new();

/// The console's parts and the right to install them, as the root gives them.
pub type ConsoleSetup = (ConsoleRegisters, Right<ConsoleParts>);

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
pub struct UsbInterrupt<P: Placement = UsbSerialJtagPlacement>(Events<P>);

impl InterruptSource for UsbInterrupt {
    const SOURCE: oer_portable_machine_mmio::SourceNumber =
        <instances::UsbDevice as Outputs>::EVENT;
}

/// The right to run from the PLL that gives the block's 48 MHz clock.
pub type UsbClockShare = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Share<
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::node::BasebandPll,
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::holder::Console,
>;

/// What makes the block a device on the host's bus: its pads, its clocks and
/// its reset.
struct UsbLevel<P: Placement, B: Placement, C: Placement> {
    pads: Wiring<P>,
    clocks: UsbClocks<B, C>,
}

/// How a take of the console found the block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    /// Every compared word as wanted: nothing was written, and the host's
    /// session lives.
    AsWanted,
    /// Another word: the one set-up ran, and the host finds the device anew.
    SetUp,
}

impl Found {
    /// The word of the bootstrap's line.
    pub const fn word(self) -> &'static str {
        match self {
            Self::AsWanted => "kept",
            Self::SetUp => "set-up",
        }
    }
}

impl<P: Placement, B: Placement, C: Placement> UsbLevel<P, B, C> {
    /// Compare the block with what is wanted, which is what its reset leaves
    /// with both clocks on. The events' enables are not compared: they are a
    /// step of the driver's start.
    fn take<K: SettleCounter>(&mut self, settle: &K) -> Found {
        if self.stands() && !TRY_KEEP.load(core::sync::atomic::Ordering::SeqCst) {
            Found::AsWanted
        } else {
            self.set_up(settle);
            Found::SetUp
        }
    }

    /// Whether every compared word is as wanted. The block's own word is read
    /// behind an open clock and a released reset alone.
    fn stands(&self) -> bool {
        let phy = self.clocks.phy.read_sys_hp_usb_device_ctrl();
        self.clocks
            .bus
            .read_usb_device_ctrl0()
            .reg_usb_device_apb_clk_en()
            == ClockGate::Enabled
            && phy.sys_usb_device_48m_clk_en() == ClockGate::Enabled
            && phy.sys_usb_device_rst_en() == Reset::Released
            && self.pads.standing() == Standing::AsReset
    }

    /// The one set-up: the clocks on, the device off the bus for [`LEAVE`],
    /// the block's reset. The reset gives the pads back, so that the device
    /// is on the bus again, and masks every event.
    ///
    /// SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
    fn set_up<K: SettleCounter>(&mut self, settle: &K) {
        self.clocks.bus.modify_usb_device_ctrl0(|w| {
            w.set_reg_usb_device_apb_clk_en(ClockGate::Enabled);
        });
        self.clocks.phy.modify_sys_hp_usb_device_ctrl(|w| {
            w.set_sys_usb_device_48m_clk_en(ClockGate::Enabled)
                .set_sys_usb_device_rst_en(Reset::Released);
        });
        self.pads.leave();
        let micros = TRY_MICROS.load(core::sync::atomic::Ordering::SeqCst);
        if micros == 0 {
            hold(Settle::new(LEAVE, settle));
        } else {
            #[cfg(target_arch = "riscv32")]
            {
                let from = oer_portable_machine_riscv::cycle32();
                while oer_portable_machine_riscv::cycle32().since(from).count()
                    < micros.wrapping_mul(320)
                {}
            }
        }
        for reset in [Reset::Asserted, Reset::Released] {
            self.clocks.phy.modify_sys_hp_usb_device_ctrl(|w| {
                w.set_sys_usb_device_rst_en(reset);
            });
        }
    }

    /// The device off the bus, then its clocks off. Its events are masked.
    fn take_down(&mut self) {
        if TRY_KEEP.load(core::sync::atomic::Ordering::SeqCst) {
            // The clocks stay, and the pads until the set-up: only another word, so that it runs.
            self.clocks.phy.modify_sys_hp_usb_device_ctrl(|w| {
                w.set_sys_usb_device_48m_clk_en(ClockGate::Enabled);
            });
            return;
        }
        self.pads.leave();
        self.clocks.phy.modify_sys_hp_usb_device_ctrl(|w| {
            w.set_sys_usb_device_48m_clk_en(ClockGate::Disabled);
        });
        self.clocks.bus.modify_usb_device_ctrl0(|w| {
            w.set_reg_usb_device_apb_clk_en(ClockGate::Disabled);
        });
    }
}

/// Throwaway: how long the leave is, zero for the constant.
pub static TRY_MICROS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// Throwaway: whether the take-down does nothing, so that the leave is the set-up's alone.
pub static TRY_KEEP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The settle of the console's set-up, in cycles of the fastest CPU: a slower
/// one waits longer, before an executor exists.
const SETTLE: CycleCounter = CycleCounter::new(CounterRate::new(FASTEST_CPU));

/// The console's block, of no user: the driver's task registers and what puts
/// the device on the host's bus, which stay on their hart.
pub struct UsbConsole<
    P: Placement = UsbSerialJtagPlacement,
    B: Placement = UsbBusClockPlacement,
    C: Placement = UsbPhyClockResetPlacement,
> {
    endpoint: UsbEndpoint<P>,
    level: UsbLevel<P, B, C>,
}

impl UsbConsole {
    /// Take the block: the driver's registers, and the guard that holds the
    /// device on the host's bus. It compares, and sets up what differs
    /// ([`Found`]).
    pub fn on(&mut self) -> (&mut ConsoleEndpoint, UsbOn<'_>) {
        self.on_by(&SETTLE)
    }
}

impl<P: Placement, B: Placement, C: Placement> UsbConsole<P, B, C> {
    fn on_by<K: SettleCounter>(&mut self, settle: &K) -> (&mut UsbEndpoint<P>, UsbOn<'_, P, B, C>) {
        let Self { endpoint, level } = self;
        let found = level.take(settle);
        (endpoint, UsbOn { level, found })
    }
}

/// The console's device on the host's bus. Its end takes the device off and
/// closes its clocks: what uses the driver's registers has ended before it.
#[must_use = "the device is on the host's bus for as long as its guard lives"]
pub struct UsbOn<
    'd,
    P: Placement = UsbSerialJtagPlacement,
    B: Placement = UsbBusClockPlacement,
    C: Placement = UsbPhyClockResetPlacement,
> {
    level: &'d mut UsbLevel<P, B, C>,
    found: Found,
}

impl<P: Placement, B: Placement, C: Placement> UsbOn<'_, P, B, C> {
    /// How the take found the block.
    pub const fn found(&self) -> Found {
        self.found
    }
}

impl<P: Placement, B: Placement, C: Placement> Drop for UsbOn<'_, P, B, C> {
    fn drop(&mut self) {
        self.level.take_down();
    }
}

/// The driver's block and interrupt of the console's parts.
fn parts<P: Placement, B: Placement, C: Placement>(
    registers: ConsoleRegisters<P, B, C>,
) -> (UsbConsole<P, B, C>, UsbInterrupt<P>) {
    let ConsoleRegisters { task, irq, level } = registers;
    (
        UsbConsole {
            endpoint: UsbEndpoint(task, PhantomData),
            level,
        },
        UsbInterrupt(irq),
    )
}

impl<P: Placement> EndpointRegisters for Endpoint<P> {
    fn has_room(&self) -> bool {
        self.0.has_room()
    }

    fn push(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn send(&mut self) {
        self.0.send();
    }

    fn bus(&self) -> Bus {
        if self.0.bus_stands() {
            Bus::Stands
        } else {
            Bus::InReset
        }
    }

    fn has_data(&self) -> bool {
        self.0.has_data()
    }

    fn pop(&mut self) -> u8 {
        self.0.pop()
    }

    fn enable_events(&mut self) {
        self.0.enable_events();
    }

    fn mask_events(&mut self) {
        self.0.mask_events();
    }
}

impl<P: Placement> EndpointRegisters for UsbEndpoint<P> {
    fn has_room(&self) -> bool {
        self.0.has_room()
    }

    fn push(&mut self, byte: u8) {
        self.0.push(byte);
    }

    fn send(&mut self) {
        self.0.send();
    }

    fn bus(&self) -> Bus {
        self.0.bus()
    }

    fn has_data(&self) -> bool {
        self.0.has_data()
    }

    fn pop(&mut self) -> u8 {
        self.0.pop()
    }

    fn enable_events(&mut self) {
        self.0.enable_events();
    }

    fn mask_events(&mut self) {
        self.0.mask_events();
    }
}

impl<P: Placement> InterruptRegisters for UsbInterrupt<P> {
    /// Sample the console's three events and acknowledge exactly those.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_ll.h`
    /// (`usb_serial_jtag_ll_get_intsts_mask`, `usb_serial_jtag_ll_clr_intsts_mask`).
    fn take_events(&mut self) -> Set<Event> {
        let status = self.0.sample_console_events();
        let events = Set::of_present([
            (status.serial_in_empty_int_st(), Event::InEmpty),
            (status.serial_out_recv_pkt_int_st(), Event::OutReceived),
            (status.usb_bus_reset_int_st(), Event::BusReset),
        ]);
        if !status.is_clear() {
            self.0.acknowledge_console_events(status);
        }
        events
    }
}

/// Compare the block that the loader or the program before left, and set it up
/// where it differs: before the first early record.
pub fn take((registers, _): &mut ConsoleSetup) -> Found {
    registers.level.take(&SETTLE)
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
            task: Endpoint(Fifo::new(
                oer_ip_espressif_usb_serial_jtag_block::registers::Endpoint::host(words)?,
            )),
            irq: Events::host(events)?,
            level: UsbLevel {
                pads: Wiring::new(
                    oer_ip_espressif_usb_serial_jtag_block::registers::Pads::host(pads)?,
                ),
                clocks: UsbClocks {
                    bus: UsbSerialJtagBusClock::host(bus)?,
                    phy: UsbSerialJtagPhyClockReset::host(phy)?,
                },
            },
        })
    }
}
