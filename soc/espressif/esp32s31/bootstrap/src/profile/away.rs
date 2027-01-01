//! MEASURE: the PSRAM away for half a second between two halves of a start, on the request of the program before:
//! its half sleep with its clocks off, or the whole of it down with its supply cut. What was seen goes
//! into retained memory.

use oer_portable_machine_mmio::{read_volatile, write_volatile};
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_drivers_psram as psram;
use oer_soc_espressif_esp32s31_hal::system::boot;
use oer_soc_espressif_family_boot::wait::BootWait;
use oer_soc_espressif_family_platform_bootstrap::stage_word::saw;

use super::steps::{Active, Deadline};

/// What the program before asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Away {
    HalfSleep,
    Cut,
}

/// The PSRAM's devices, lent again for each operation.
pub(crate) struct Devices<'a, 'b> {
    pub clock: &'a mut boot::SharedClockTree,
    pub analog: &'a mut boot::AnalogBusOn<'b>,
    pub active: &'a mut Active,
    pub controller_clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerClock,
    pub controller: boot::MeasureController,
    pub port: boot::MeasurePort,
    pub pads: boot::MeasurePads,
}

impl Devices<'_, '_> {
    pub(crate) fn lend(&mut self) -> psram::PsramDevices<'_> {
        psram::PsramDevices {
            clocks: self.clock.trunk.clocks(),
            clock: &mut self.controller_clock,
            power: &mut self.clock.power,
            gates: &mut self.clock.gates,
            divider: &mut self.clock.memory_divider,
            active: self.active,
            analog: self.analog.master(),
            controller: &mut self.controller,
            port: &mut self.port,
            pads: &mut self.pads,
        }
    }
}

/// How long the PSRAM is away.
const AWAY_FOR: BootWait = match BootWait::new("psram-away", Duration::from_millis(500)) {
    Ok(wait) => wait,
    Err(_) => panic!("a boot wait has a nonzero bound"),
};

const REACHED: usize = 0;
const OLD_WRONG: usize = 1;
const NEW_WRONG: usize = 2;
const FIRST_WRONG: usize = 3;
const MODES: usize = 4;
const PADS: usize = 5;
const TIMES: usize = 6;
const POINTS: usize = 7;
const MODES_AFTER: usize = 8;

/// A second seed turns each bit of the first.
const OLD: u32 = 0x5a3c_96e1;
const NEW: u32 = !OLD;

const fn word(at: u32, seed: u32) -> u32 {
    at.wrapping_mul(0x9e37_79b1) ^ seed
}

fn write(words: &mut [u32], seed: u32) {
    for (word_, at) in words.iter_mut().zip(0..) {
        write_volatile(word_, word(at, seed));
    }
}

/// How many words are wrong, and the number of the first.
fn wrong(words: &[u32], seed: u32) -> (u32, u32) {
    let (mut wrong, mut first) = (0_u32, u32::MAX);
    for (held, at) in words.iter().zip(0_u32..) {
        if read_volatile(held) != word(at, seed) {
            wrong = wrong.saturating_add(1);
            first = first.min(at);
        }
    }
    (wrong, first)
}

fn modes(devices: &mut Devices<'_, '_>, deadline: &Deadline<'_>) -> [u8; 4] {
    psram::modes(&mut devices.port, super::PSRAM_WAITS, deadline).unwrap_or([0xff; 4])
}

fn pads(devices: &Devices<'_, '_>) -> bool {
    let (held, reset, strobe) = devices.pads.stand();
    saw(PADS, held | reset << 8 | u32::from(strobe) << 16);
    reset == 11 && !strobe
}

/// Take the PSRAM away as `away` says, and bring it back.
pub(crate) fn and_back(
    mut mapped: psram::Mapped,
    away: Away,
    devices: &mut Devices<'_, '_>,
    caches: &mut super::Caches,
    profile: psram::PsramProfile,
    deadline: &Deadline<'_>,
) -> Result<psram::Mapped, psram::PsramStartFailure> {
    let waits = super::PSRAM_WAITS;
    let kind = match away {
        Away::HalfSleep => 0x100,
        Away::Cut => 0x200,
    };
    let reached = |step: u32| saw(REACHED, kind | step);
    for at in REACHED..=MODES_AFTER {
        saw(at, 0);
    }
    reached(1);
    write(mapped.words(), OLD);
    let before = modes(devices, deadline);
    let was = mapped.read_point();
    let now = || deadline.clock().now();
    let since = |then: oer_portable_time_values::DomainInstant<
        oer_soc_espressif_family_boot::wait::Boot,
    >| {
        now()
            .checked_duration_since(then)
            .map_or(u32::MAX, |took| {
                u32::try_from(took.as_micros()).unwrap_or(u32::MAX)
            })
            .min(0xffff)
    };
    let began = now();
    let mut cut = false;
    reached(2);
    let (went, mut mapped, back) = match away {
        Away::HalfSleep => {
            let asleep = match psram::half_sleep(
                mapped,
                devices.lend(),
                caches.device.sync_engine(),
                waits,
                deadline,
            ) {
                Ok(asleep) => asleep,
                Err(
                    psram::NotAsleep::Awake { failure, .. }
                    | psram::NotAsleep::Told { failure, .. },
                ) => return Err(failure),
            };
            let went = since(began);
            pads(devices);
            reached(3);
            deadline.hold(AWAY_FOR)?;
            let back = now();
            let values = profile.memory_pll_analog();
            let mapped = psram::wake(asleep, devices.lend(), values, waits, deadline)
                .map_err(|still| still.failure)?;
            (went, mapped, since(back))
        }
        Away::Cut => {
            let mut rest = psram::take_down(
                mapped,
                devices.lend(),
                caches.device.sync_engine(),
                waits,
                deadline,
            )
            .map_err(|not| not.failure())?;
            let went = since(began);
            // The pads' words first: one that is not at rest keeps the supply on.
            cut = pads(devices);
            if cut {
                rest.cut_supply(&mut devices.clock.power);
                reached(4);
            } else {
                reached(3);
            }
            deadline.hold(AWAY_FOR)?;
            let back = now();
            let mapped = psram::bring_up(
                devices.lend(),
                rest.into_mmu(),
                caches.device.sync_engine(),
                profile,
                waits,
                deadline,
            )
            .map_err(|not| not.failure())?;
            (went, mapped, since(back))
        }
    };
    saw(TIMES, went << 16 | back);
    let after = modes(devices, deadline);
    saw(MODES, u32::from_le_bytes(before));
    saw(MODES_AFTER, u32::from_le_bytes(after));
    let is = mapped.read_point();
    let octet = |point: u32| point & 0xff;
    saw(
        POINTS,
        octet(was.point.number().to_u32())
            | octet(is.point.number().to_u32()) << 8
            | octet(is.window.first().number().to_u32()) << 16
            | octet(is.window.last().number().to_u32()) << 24,
    );
    let (old, first) = wrong(mapped.words(), OLD);
    saw(OLD_WRONG, old);
    saw(FIRST_WRONG, first);
    write(mapped.words(), NEW);
    saw(NEW_WRONG, wrong(mapped.words(), NEW).0);
    reached(0x10 | if cut { 4 } else { 3 });
    Ok(mapped)
}
