//! The harts taken to the crystal, their PLL off, and brought back under the running program.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use oer_hil_services_last_boot::{HartsClock, Root, Stands, Trouble};
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_drivers_automatic_voltage::{
    self as automatic_voltage, AutomaticVoltage, Devices, LoopDistance,
};
use oer_soc_espressif_esp32s31_drivers_cpu_clock::{self as cpu_clock, CpuClockDevices};
use oer_soc_espressif_esp32s31_hal::system::{
    boot::{BOOT_BUDGET, CpuProfile, HartsClock as Lent},
    root::CoreVoltageParts,
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BusDividers, CpuRoot, MemDivider};
use oer_soc_espressif_family_boot::wait::BootDeadline;

use crate::gates::{Owners, Told};

/// The harts' clock on its way to the console: a word of its rate, two of its registers' octets and one
/// of flags. The console's root and the writer's are tasks of one executor, so none is read half written.
pub struct Harts {
    cycles: AtomicU32,
    dividers: AtomicU32,
    /// The PLL's pair.
    pll: AtomicU32,
    flags: AtomicU32,
}

const ON: [u32; 3] = [1, 2, 4];
const CRYSTAL: u32 = 64;
const CPU_PLL: u32 = 128;
const TROUBLE: [(Trouble, u32); 3] = [
    (Trouble::Down, 8),
    (Trouble::Up, 16),
    (Trouble::Voltage, 32),
];

impl Harts {
    pub const fn new() -> Self {
        Self {
            cycles: AtomicU32::new(0),
            dividers: AtomicU32::new(0),
            pll: AtomicU32::new(0),
            flags: AtomicU32::new(0),
        }
    }

    pub fn read(&self) -> HartsClock {
        let [feedback, reference, _, _] = self.pll.load(SeqCst).to_le_bytes();
        let flags = self.flags.load(SeqCst);
        HartsClock {
            cycles_per_ms: self.cycles.load(SeqCst),
            root: match flags & (CRYSTAL | CPU_PLL) {
                CRYSTAL => Root::Crystal,
                CPU_PLL => Root::CpuPll,
                _ => Root::Another,
            },
            dividers: self.dividers.load(SeqCst).to_le_bytes(),
            pair: [feedback, reference],
            pll: ON.map(|flag| {
                if flags & flag == 0 {
                    Stands::Shut
                } else {
                    Stands::Open
                }
            }),
            trouble: TROUBLE
                .iter()
                .find(|(_, flag)| flags & flag != 0)
                .map(|(trouble, _)| *trouble),
        }
    }
}

/// How long the hart counts its cycles, without a wait: a hart that waits may count none. An
/// interrupt between a reading of the timer and the counter's beside it moves the count by some
/// microseconds, so the stretch is long against that.
const COUNTED: Duration = Duration::from_millis(20);

/// What the hart counts in a millisecond, by the time that passed between the two readings.
fn cycles_per_ms(timer: &Timer<'_>) -> u32 {
    let read = || (timer.now(), oer_portable_machine_riscv::cycle32());
    let (from, began) = read();
    let end = from.saturating_add(COUNTED);
    let (to, ended) = loop {
        let (now, cycles) = read();
        if now >= end {
            break (now, cycles);
        }
    };
    let micros = to.saturating_duration_since(from).as_micros().max(1);
    let cycles = u64::from(ended.since(began).count());
    let rate = cycles.saturating_mul(1_000).checked_div(micros);
    rate.and_then(|rate| u32::try_from(rate).ok())
        .unwrap_or(u32::MAX)
}

/// The flag of `root`; none for one that is neither the crystal nor the CPU PLL.
const fn root_flag(root: CpuRoot) -> u32 {
    match root {
        CpuRoot::Xtal => CRYSTAL,
        CpuRoot::Cpll => CPU_PLL,
        CpuRoot::RcFast | CpuRoot::PllF240m => 0,
    }
}

/// The divisors less one, as the registers have them; none of them is 256 whole.
fn codes(dividers: Option<BusDividers>) -> [u8; 4] {
    let Some(BusDividers { cpu, mem, sys, apb }) = dividers else {
        return [u8::MAX; 4];
    };
    let mem = match mem {
        MemDivider::Same => 0,
        MemDivider::Half => 1,
    };
    [cpu.code(), mem, sys.code(), apb.code()]
}

impl Owners {
    /// Tell how the harts' clock stands, and what went wrong on the way there.
    pub fn tell_harts(&mut self, told: &Told, trouble: Option<Trouble>, timer: &Timer<'_>) {
        let harts = self.clocks.harts(&mut self.parts);
        let power = harts.active.keeps_cpu_pll();
        let pair = harts.divider.dividers();
        let root = root_flag(harts.clocks.root());
        let [first, second] = power;
        let on = [harts.gates.cpll_300m_is_open(), first, second];
        let flags = on
            .into_iter()
            .zip(ON)
            .chain([(true, root)])
            .chain(TROUBLE.map(|(which, flag)| (trouble == Some(which), flag)))
            .filter(|(is_set, _)| *is_set)
            .fold(0, |flags, (_, flag)| flags | flag);
        let words = &told.harts;
        words
            .dividers
            .store(u32::from_le_bytes(codes(harts.clocks.dividers())), SeqCst);
        words.pll.store(
            u32::from_le_bytes([pair.feedback.to_u8(), pair.reference.to_u8(), 0, 0]),
            SeqCst,
        );
        words.flags.store(flags, SeqCst);
        words.cycles.store(cycles_per_ms(timer), SeqCst);
    }

    /// The voltage's loop stopped, where one runs.
    pub fn stop_loop(&mut self) {
        let CoreVoltageParts {
            supply,
            monitor,
            clock,
            ..
        } = &mut self.core_voltage;
        drop(AutomaticVoltage::handed_over(
            Devices {
                supply,
                monitor,
                clock,
            },
            &mut self.voltage,
        ));
    }

    /// The voltage's loop stopped, then the harts to the crystal and their PLL off.
    pub fn rest_on_crystal(&mut self, timer: &Timer<'_>) -> Option<Trouble> {
        self.stop_loop();
        let Lent {
            clocks,
            divider,
            gates,
            power,
            mut active,
        } = self.clocks.harts(&mut self.parts);
        let devices = CpuClockDevices {
            clocks,
            divider,
            gates,
            power,
            active: &mut active,
            supply: &mut self.core_voltage.supply,
        };
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let down = cpu_clock::take_down(devices, cpu_clock::WAITS, &deadline);
        down.is_err().then_some(Trouble::Down)
    }

    /// The harts to their PLL again by the bootstrap's own set-up, then the voltage's loop.
    pub fn return_to_pll(&mut self, timer: &Timer<'_>) -> Option<Trouble> {
        let Lent {
            clocks,
            divider,
            gates,
            power,
            mut active,
        } = self.clocks.harts(&mut self.parts);
        let devices = CpuClockDevices {
            clocks,
            divider,
            gates,
            power,
            active: &mut active,
            supply: &mut self.core_voltage.supply,
        };
        let profile = CpuProfile::DEFAULT.clock();
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let up = cpu_clock::bring_up(
            devices,
            profile.root,
            profile.dividers,
            profile.pll,
            cpu_clock::WAITS,
            &deadline,
        );
        if up.is_err() {
            return Some(Trouble::Up);
        }
        self.start_loop(timer)
    }

    /// The voltage's loop started again, on a chip that carries its calibration.
    pub fn start_loop(&mut self, timer: &Timer<'_>) -> Option<Trouble> {
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let CoreVoltageParts {
            supply,
            monitor,
            clock,
            fuses,
        } = &mut self.core_voltage;
        let distance = LoopDistance::of(fuses.code_distance()?);
        let devices = Devices {
            supply,
            monitor,
            clock,
        };
        let started = automatic_voltage::start(
            devices,
            &mut self.voltage,
            distance,
            automatic_voltage::WAITS,
            &deadline,
        );
        match started {
            Ok(running) => {
                running.hand_off();
                None
            }
            Err(_) => Some(Trouble::Voltage),
        }
    }
}
