//! The 480 MHz PLL switched off and brought back under the running program, the console off USB.
//!
//! The console runs from the PLL, so nothing can be asked meanwhile: what the turn did, and the PLL's
//! words before it and behind it, lie in memory that a reset keeps. The next start tells them where this
//! one does not get its console back.

use oer_hil_services_last_boot::{
    ANALOG, Baseband, BasebandRecord, CALIBRATED, CALIBRATION_STOPPED, GATE_480M, OFF_FOR_MS,
    POWER, POWER_I2C, REFERENCE_160M, Reached,
};
use oer_portable_machine_mmio::{Placement, write_volatile};
use oer_portable_memory_placement::retained::RetainedGuard;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::{console::ConsoleClock, start::Timer};
use oer_soc_espressif_esp32s31_drivers_baseband_pll::{self as baseband_pll, Devices};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::crypto_clocks::CryptoSource,
    system::boot::{BOOT_BUDGET, BootClockTree, RestingClocks},
};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, ClockGate, Shares};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Plls};
use oer_soc_espressif_family_boot::wait::BootDeadline;

use crate::gates::{Owners, Told};

oer_soc_espressif_family_contracts_layout::retained_static! {
    /// The last turn's record.
    static RECORD: Record;
}

/// What tells a record from what another image, or none, left here.
const MARK: u32 = 0x6262_706c;

/// The record as the memory has it: every bit pattern is a value.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Record {
    mark: u32,
    reached: u32,
    calibrated_us: u32,
    before: Words,
    back: Words,
    off: u32,
}

#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Words {
    switches: u32,
    /// Whether the analog registers were read.
    read: u32,
    analog: [u32; ANALOG.len()],
}

impl Words {
    const NONE: Self = Self {
        switches: 0,
        read: 0,
        analog: [0; ANALOG.len()],
    };

    fn of(switches: u8, analog: Option<[u8; ANALOG.len()]>) -> Self {
        Self {
            switches: switches.into(),
            read: analog.is_some().into(),
            analog: analog.map_or([0; ANALOG.len()], |values| values.map(u32::from)),
        }
    }

    fn told(&self) -> Baseband {
        Baseband {
            switches: self.switches.to_le_bytes()[0],
            analog: (self.read == 1).then(|| self.analog.map(|value| value.to_le_bytes()[0])),
        }
    }
}

const REACHED: [Reached; 7] = [
    Reached::Kept,
    Reached::ConsoleOff,
    Reached::FlashOnTheCrystal,
    Reached::Off,
    Reached::On,
    Reached::Back,
    Reached::Heard,
];

/// The record held by one turn.
struct Kept(RetainedGuard<'static, Record>);

impl Kept {
    /// A new record with the words `before`; none while another turn has it, which none does.
    fn new(before: Words) -> Option<Self> {
        let mut record = RECORD.try_lock()?;
        write_volatile(
            &mut *record,
            Record {
                mark: MARK,
                reached: 0,
                calibrated_us: 0,
                before,
                back: Words::NONE,
                off: 0,
            },
        );
        Some(Self(record))
    }

    /// `step` is over.
    fn reached(&mut self, step: Reached) {
        let at = REACHED.iter().position(|reached| *reached == step);
        let at = at.and_then(|at| u32::try_from(at).ok()).unwrap_or(0);
        write_volatile(&mut self.0.reached, at);
    }
}

/// The record of the last turn, of this start or one before.
pub fn record() -> BasebandRecord {
    const NONE: Baseband = Baseband {
        switches: 0,
        analog: None,
    };
    let none = BasebandRecord {
        reached: None,
        before: NONE,
        off: 0,
        back: NONE,
        calibrated_us: 0,
    };
    let Some(record) = RECORD.try_lock() else {
        return none;
    };
    if record.mark != MARK {
        return none;
    }
    BasebandRecord {
        reached: REACHED.iter().zip(0..).find_map(|(reached, at)| {
            let is_it: bool = record.reached == at;
            is_it.then_some(*reached)
        }),
        before: record.before.told(),
        off: record.off.to_le_bytes()[0],
        back: record.back.told(),
        calibrated_us: record.calibrated_us,
    }
}

/// The PLL's switches as the service has them.
fn switches<P: Placement>(
    clocks: &BootClocks,
    gates: &PllGates,
    active: &ActivePower<Plls, P>,
) -> u8 {
    let [power, power_i2c] = active.keeps_baseband_pll();
    [
        (gates.bbpll_480m_is_open(), GATE_480M),
        (power, POWER),
        (power_i2c, POWER_I2C),
        (
            clocks.observe_reference_160m() == ClockGate::Enabled,
            REFERENCE_160M,
        ),
        (clocks.baseband_pll_calibrated(), CALIBRATED),
        (
            clocks.baseband_pll_calibration_is_stopped(),
            CALIBRATION_STOPPED,
        ),
    ]
    .into_iter()
    .filter(|(is_set, _)| *is_set)
    .fold(0, |switches, (_, flag)| switches | flag)
}

/// What comes behind the off.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Then {
    Back,
    /// MEASURE: nothing, and the watchdog ends the program.
    StaysOff,
}

impl Owners {
    fn baseband(&mut self) -> u8 {
        let harts = self.clocks.harts(&mut self.parts);
        switches(harts.clocks, harts.gates, &harts.active)
    }

    /// The PLL's words into a new record, and nothing changed.
    pub fn read_baseband(&mut self, timer: &Timer<'_>) {
        let analog = crate::analog::read(&mut self.parts, timer);
        let words = Words::of(self.baseband(), analog);
        if let Some(mut kept) = Kept::new(words) {
            kept.reached(Reached::Kept);
        }
    }

    /// One turn, once `console` came: the console's share, its device off USB. The share comes back with
    /// the PLL. Where the PLL or the flash does not come as it should, the hart is kept, so that nothing feeds
    /// the watchdog: the next start tells how far it came.
    pub async fn turn_baseband(
        self,
        console: impl Future<Output = ConsoleClock>,
        then: Then,
        told: &Told,
        timer: &Timer<'_>,
    ) -> (Self, ConsoleClock) {
        let mut owners = self;
        let analog = crate::analog::read(&mut owners.parts, timer);
        let before = Words::of(owners.baseband(), analog);
        let Some(mut kept) = Kept::new(before) else {
            starve(timer)
        };
        kept.reached(Reached::Kept);
        let console = console.await;
        kept.reached(Reached::ConsoleOff);

        owners.stop_loop();
        // Its end shuts the 240 MHz reference.
        drop(owners.crypto.on(CryptoSource::Reference240));
        let (crypto_words, crypto) = owners.crypto.into_parts();
        if crate::flash::rest(&mut owners.flash, &mut owners.cache).is_none() {
            starve(timer);
        }
        kept.reached(Reached::FlashOnTheCrystal);

        let shares = Shares {
            flash: owners.flash_share,
            console,
            radio: owners.radio,
            voltage: owners.voltage,
            crypto,
        };
        let RestingClocks {
            mut tree,
            mut active,
        } = owners.clocks.rejoin(shares, &mut owners.parts);
        baseband_pll::take_down(devices(&mut tree, &mut active));
        let off = switches(&tree.clocks, &tree.gates, &active);
        write_volatile(&mut kept.0.off, off.into());
        kept.reached(Reached::Off);
        if then == Then::StaysOff {
            starve(timer);
        }
        if let Some(until) = timer.now().checked_add(OFF_FOR) {
            timer.wait_until(until).await;
        }

        let began = timer.now();
        let deadline = BootDeadline::start(timer, BOOT_BUDGET);
        let Ok(last) = baseband_pll::bring_up(devices(&mut tree, &mut active), &deadline) else {
            starve(timer)
        };
        let took = timer.now().saturating_duration_since(began).as_micros();
        write_volatile(
            &mut kept.0.calibrated_us,
            u32::try_from(took).unwrap_or(u32::MAX),
        );
        kept.reached(Reached::On);

        let (tree, shares) = tree.share_out(last);
        owners.clocks = tree.running();
        owners.flash_share = shares.flash;
        owners.radio = shares.radio;
        owners.voltage = shares.voltage;
        owners.crypto = crypto_words.sharing(shares.crypto);
        let analog = crate::analog::read(&mut owners.parts, timer);
        let back = Words::of(owners.baseband(), analog);
        write_volatile(&mut kept.0.back, back);
        let _trouble = owners.start_loop(timer);
        owners.tell(told, None);
        kept.reached(Reached::Back);
        (owners, shares.console)
    }
}

/// How long the PLL is off.
const OFF_FOR: Duration = Duration::from_millis(OFF_FOR_MS);

/// The PLL's devices in the resting tree.
fn devices<'a, P: Placement>(
    tree: &'a mut BootClockTree,
    active: &'a mut ActivePower<Plls, P>,
) -> Devices<
    'a,
    oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Placed,
    oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::Placed,
    oer_soc_espressif_esp32s31_ip_pmu_block::Placed,
    P,
> {
    Devices {
        clocks: &mut tree.clocks,
        gates: &mut tree.gates,
        power: &mut tree.power,
        active,
    }
}

/// The host was heard behind the last turn.
pub fn heard() {
    if let Some(record) = RECORD.try_lock() {
        Kept(record).reached(Reached::Heard);
    }
}

/// Keep the hart, so that nothing feeds the watchdog, which resets the chip.
fn starve(timer: &Timer<'_>) -> ! {
    loop {
        let _ = timer.now();
    }
}
