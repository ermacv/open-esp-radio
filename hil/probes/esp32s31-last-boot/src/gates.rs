//! The gates that a start leaves open, shut one at a time under the running console.
//!
//! The console shares no gate with them, by the vendor's sources; a board has to say so. Where the
//! console does die, nobody can ask this program for anything, so it counts what it hears: with
//! nothing heard while a gate was shut, or behind that, it keeps the hart to itself and the RTC
//! watchdog resets the chip.

use crate::harts::Harts;
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use oer_hil_services_last_boot::{Drives, Gate, Gates, SHUT_FOR_MS, Stands};
use oer_portable_memory_placement::Place;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_drivers_automatic_voltage::{AutomaticVoltage, Devices};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::{
        bus_monitor::BusMonitorClock,
        crypto_clocks::{CryptoClocks, CryptoSource},
    },
    system::{boot::RunningClocks, radio_parts::RadioParts, root::CoreVoltageParts},
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{ClockGate, Share, holder, node};
use oer_soc_espressif_esp32s31_ip_pmu_block::Drive;

/// Who may run from the 160 MHz reference: nobody does here but the loop.
type Radio = Share<node::Reference160, holder::Radio>;
pub type Voltage = Share<node::Reference160, holder::Voltage>;

/// The time of a shut gate.
const SHUT_FOR: Duration = Duration::from_millis(SHUT_FOR_MS);

/// What the console's root and the one with the gates tell each other.
pub struct Told {
    /// How many requests the console's root heard.
    heard: AtomicU32,
    /// What [`Gates`] has, a bit each.
    flags: AtomicU32,
    pub harts: Harts,
}

const MONITOR: [u32; 2] = [1, 2];
const LOOP: u32 = 4;
const REFERENCE_160: u32 = 64;
const REFERENCE_240: u32 = 128;
const SHUT: [(Gate, u32); 4] = [
    (Gate::Reference160, 8),
    (Gate::Reference240, 16),
    (Gate::BusMonitor, 32),
    (Gate::CpuPll, 256),
];

impl Told {
    pub const fn new() -> Self {
        Self {
            heard: AtomicU32::new(0),
            flags: AtomicU32::new(0),
            harts: Harts::new(),
        }
    }

    /// How the gates stand, `shut` among them.
    fn tell(
        &self,
        shut: Option<Gate>,
        reference_160m: ClockGate,
        reference_240m: ClockGate,
        [first, second]: [bool; 2],
        drive: Drive,
    ) {
        let [of_first, of_second] = MONITOR;
        let of_gates = SHUT.map(|(gate, flag)| (shut == Some(gate), flag));
        let flags = [
            (first, of_first),
            (second, of_second),
            (drive == Drive::Loop, LOOP),
            (reference_160m == ClockGate::Enabled, REFERENCE_160),
            (reference_240m == ClockGate::Enabled, REFERENCE_240),
        ]
        .into_iter()
        .chain(of_gates)
        .filter(|(is_set, _)| *is_set)
        .fold(0, |flags, (_, flag)| flags | flag);
        self.flags.store(flags, SeqCst);
    }

    /// A request came, and this is how the gates stand.
    pub fn heard(&self) -> Gates {
        self.heard.fetch_add(1, SeqCst);
        let flags = self.flags.load(SeqCst);
        let shut = SHUT.iter().find(|(_, flag)| flags & flag != 0);
        let stands = |flag: u32| {
            if flags & flag == 0 {
                Stands::Shut
            } else {
                Stands::Open
            }
        };
        Gates {
            shut: shut.map(|(gate, _)| *gate),
            reference_160m: stands(REFERENCE_160),
            reference_240m: stands(REFERENCE_240),
            monitor: MONITOR.map(stands),
            voltage: if flags & LOOP == 0 {
                Drives::Register
            } else {
                Drives::Loop
            },
        }
    }
}

/// The place of what the roots tell each other.
pub static TOLD: Place<crate::image::OfTold, Told> = Place::new(Told::new());

/// The owners of the gates.
pub struct Owners {
    pub clocks: RunningClocks,
    pub radio: Radio,
    pub voltage: Voltage,
    pub core_voltage: CoreVoltageParts,
    pub crypto: CryptoClocks,
    pub monitor: BusMonitorClock,
    /// The radio's parts, at rest: no radio runs in this image.
    pub parts: RadioParts,
}

impl Owners {
    /// Tell how the gates stand, `shut` among them.
    pub fn tell(&self, told: &Told, shut: Option<Gate>) {
        told.tell(
            shut,
            self.clocks.observe_reference_160m(),
            self.crypto.read_reference().reg_ref_240m_clk_en(),
            self.monitor.are_open(),
            self.core_voltage.supply.driven_by(),
        );
    }

    /// Shut `gate` for its time and open it again.
    pub async fn shut(self, gate: Gate, told: &Told, timer: &Timer<'_>) -> Self {
        let mut owners = self;
        match gate {
            Gate::Reference160 => {
                let CoreVoltageParts {
                    supply,
                    monitor,
                    clock,
                    ..
                } = &mut owners.core_voltage;
                let devices = Devices {
                    supply,
                    monitor,
                    clock,
                };
                drop(AutomaticVoltage::handed_over(devices, &mut owners.voltage));
                let shut = owners
                    .clocks
                    .shut_reference_160m(owners.radio, owners.voltage);
                told.tell(
                    Some(gate),
                    owners.clocks.observe_reference_160m(),
                    owners.crypto.read_reference().reg_ref_240m_clk_en(),
                    owners.monitor.are_open(),
                    owners.core_voltage.supply.driven_by(),
                );
                alone(told, timer).await;
                (owners.radio, owners.voltage) = owners.clocks.open_reference_160m(shut);
            }
            Gate::Reference240 => {
                drop(owners.crypto.on(CryptoSource::Reference240));
                owners.tell(told, Some(gate));
                alone(told, timer).await;
            }
            Gate::CpuPll => {
                let trouble = owners.rest_on_crystal(timer);
                owners.tell_harts(told, trouble, timer);
                owners.tell(told, Some(gate));
                alone(told, timer).await;
                let trouble = trouble.or(owners.return_to_pll(timer));
                owners.tell_harts(told, trouble, timer);
            }
            Gate::BusMonitor => {
                owners.monitor.close();
                owners.tell(told, Some(gate));
                alone(told, timer).await;
                owners.monitor.open();
            }
        }
        owners.tell(told, None);
        alone(told, timer).await;
        owners
    }
}

/// Wait the time of a shut gate. With no request heard in it the console is dead: the hart is kept,
/// so that nothing feeds the watchdog, which resets the chip.
async fn alone(told: &Told, timer: &Timer<'_>) {
    let before = told.heard.load(SeqCst);
    if let Some(until) = timer.now().checked_add(SHUT_FOR) {
        timer.wait_until(until).await;
    }
    while told.heard.load(SeqCst) == before {
        let _ = timer.now();
    }
}
