//! The USB Serial/JTAG console on this chip: what the block's driver is given
//! of the chip, its clocks and its reset, and the names of its owners in their
//! order.
//!
//! The root gives the block as [`ConsoleParts`]. The bootstrap compares it and
//! sets it up where it differs, and makes the one early writer of it
//! ([`EarlyConsole`]); a program's root makes the writer of the block as its
//! bootstrap left it. The console's driver takes the writer whole
//! ([`early::Early::retire`]), and no line is written by it any more. No path
//! that ends the program has the console: it writes its record, and the next
//! start says it.
//!
//! The writer and the driver's block stay on the hart that took them: neither
//! is `Send` (`tests/ui/usb_console_parts_stay_on_their_hart.rs`). The
//! interrupt's part moves once, into the handler's storage, which needs it
//! `Send`; the image's interrupt table routes that handler to the driver's
//! hart. The events' enable is the task's own: alone it lets nobody in.

use oer_ip_espressif_usb_serial_jtag_block::{Handler, registers};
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
use oer_soc_espressif_family_drivers_usb_serial_jtag::early::{self, Patience, Waits};

use crate::system::boot::{FASTEST_CPU, SLOWEST_CPU};
use oer_portable_machine_mmio::{At, Placement, StandsOn};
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

/// The wait of an early record: [`EARLY_PATIENCE`] on the CPU's cycle counter.
pub struct EarlyWaits;

impl Waits for EarlyWaits {
    type Counter = HartCycles;
    const PATIENCE: Patience<HartCycles> = EARLY_PATIENCE;

    fn cycles() -> Reading<HartCycles> {
        #[cfg(target_arch = "riscv32")]
        {
            oer_portable_machine_riscv::cycle32()
        }
        // The host writes no early record on the chip's block. The arm lets
        // host builds type-check the writer.
        #[cfg(not(target_arch = "riscv32"))]
        {
            Reading::new(0)
        }
    }
}

/// The console's block as the root gives it.
pub type ConsoleParts = early::Parts<UsbSerialJtagPlacement, UsbClocks>;

/// The console before its driver: the one early writer, in the bootstrap and in a program's
/// start.
pub type EarlyConsole = early::Early<UsbSerialJtagPlacement, UsbClocks, EarlyWaits>;

// The writer goes from hand to hand: its parts are places fixed at build and
// take no room.
const _: () = {
    if size_of::<EarlyConsole>() > 2 * size_of::<usize>() {
        panic!("the early writer goes from hand to hand in two words");
    }
};

/// The console's block, of no user: the driver's, which stays on its hart.
pub type UsbConsole = early::Block<UsbSerialJtagPlacement, UsbClocks>;

/// The root's console partition.
pub(crate) const fn parts(peripherals: UsbSerialJtagPeripherals) -> ConsoleParts {
    let UsbSerialJtagPeripherals {
        usb_serial_jtag_task,
        usb_serial_jtag_irq,
        usb_serial_jtag_pads,
        usb_serial_jtag_bus_clock,
        usb_serial_jtag_phy_clock_reset,
    } = peripherals;
    early::Parts {
        fifo: usb_serial_jtag_task,
        handler: Handler::new(usb_serial_jtag_irq),
        device: device::Device::new(
            usb_serial_jtag_pads,
            UsbClocks {
                bus: usb_serial_jtag_bus_clock,
                phy: usb_serial_jtag_phy_clock_reset,
            },
        ),
    }
}

/// The driver's interrupt handler registers, which name the console's source.
pub type ConsoleInterrupt = Handler<UsbSerialJtagPlacement>;

/// The driver's device: the block's pads, with the chip's clocks and reset.
pub type ConsoleDevice = device::Device<UsbSerialJtagPlacement, UsbClocks>;

pub use oer_ip_espressif_usb_serial_jtag_block::{Event, LEAVE};

/// The right to run from the PLL that gives the block's 48 MHz clock.
pub type UsbClockShare = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Share<
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::node::BasebandPll,
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::holder::Console,
>;

/// The proof that the console's bus clock is open: [`UsbClocks`] alone makes one, as it opens the clock or finds it
/// open.
pub struct UsbOpen(());

/// [`UsbClocks`] has the gate of this instance.
impl StandsOn<registers::clocks::Bus, UsbOpen> for UsbSerialJtagPlacement {}

impl<B: Placement, C: Placement> ClocksAndReset for UsbClocks<B, C> {
    type Open = UsbOpen;

    fn found_open(&self) -> Option<UsbOpen> {
        let bus = self.bus.read_usb_device_ctrl0();
        (bus.reg_usb_device_apb_clk_en() == ClockGate::Enabled).then_some(UsbOpen(()))
    }

    fn compare(&self) -> Option<UsbOpen> {
        let phy = self.phy.read_sys_hp_usb_device_ctrl();
        self.found_open().filter(|_| {
            phy.sys_usb_device_48m_clk_en() == ClockGate::Enabled
                && phy.sys_usb_device_rst_en() == Reset::Released
        })
    }

    fn open(&mut self) -> UsbOpen {
        self.bus.modify_usb_device_ctrl0(|w| {
            w.set_reg_usb_device_apb_clk_en(ClockGate::Enabled);
        });
        self.phy.modify_sys_hp_usb_device_ctrl(|w| {
            w.set_sys_usb_device_48m_clk_en(ClockGate::Enabled)
                .set_sys_usb_device_rst_en(Reset::Released);
        });
        UsbOpen(())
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
