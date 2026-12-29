//! The image: a staged boot, the boot hart's thread executor with the console
//! and the HIL agent, the timer whose handler spends its share, the sampler
//! above all levels, and hart 1, which turns by itself.

use core::convert::Infallible;

use oer_hil_services_profile::sampler as profile;
use oer_hil_services_profile_shares as shares;
use oer_portable_machine_riscv::{HartCycles, OnHart};
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_settle::{SettleCounter as _, SettleLimit};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_esp32s31_composition::console::{Binding, Device};
use oer_soc_espressif_esp32s31_composition::sampler::{self, Harts, Memory, SamplerPart};
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    second,
    secondary::{OnHart1, Wake1},
    start::{self, Alarm0, Chip, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{
    AlarmInterrupt, AlarmParts, Group0,
};
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_family_interrupt_table::Leaves;
use oer_soc_espressif_family_platform_executor::{Root, Waits};

use crate::spins::{self, Spins};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; spins: 2; profile: 5; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::image::on_usb, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    spin: SpinToken = AlarmInterrupt<Group0> => crate::spins::interrupt, line 43, context spins, hart 0, Hardware;
    sample: SampleToken = SamplePart => SamplerPart::enter, line 44, context profile, hart 0, Hardware;
    wake1: Wake1Token = Wake1 => Wake1::enter, line 40, context app, hart 1, Rest;
}

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// The console, whose interrupt raises its endpoint's signal.
    static CONSOLE: Binding = Binding::new::<ConsoleUsb, WakeToken>(), in critical_data "console_usb";
}

/// The console's handler.
fn on_usb(part: &mut ConsoleInterrupt) -> Leaves {
    CONSOLE.interrupt(part)
}

/// The samples that wait for the host: 85 ms at one in 250 us.
const SAMPLES: usize = 341;

oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLER: Place<Next<start::First>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
    static SAMPLED: sampler::Signal = sampler::signal::<SAMPLES, SampleToken, WakeToken>(), in critical_data "sampler_signal";
}

/// The part of the sampler's entry.
type SamplePart = SamplerPart<SAMPLES>;

oer_soc_espressif_esp32s31_composition::entry!(main);
second!(Second: Ticks<HartCycles> => second, table InterruptTable);

/// What hart 1 does: its turns, which have no end.
fn second(_: &mut OnHart1<'_, Second>, per_micro: Ticks<HartCycles>) -> Ticks<HartCycles> {
    spins::turns(per_micro)
}

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// One microsecond, by which the hart's cycles are counted.
const MICROSECOND: SettleLimit = SettleLimit::constant::<1>();

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        sample,
        spin,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let AlarmParts {
        mut alarm,
        interrupt,
    } = chip.timg0_alarm.take();
    let mut spin = hart.router().bind(spin, interrupt);
    let on_hart = hart.on_hart();
    let alarm = alarm.on();
    let _spins = spin.open(&on_hart);
    let (writer, rights) = chip.rights.next();
    let (right, _rights) = rights.next();
    let (sampler, ticks) = SAMPLER.take(right).split(
        chip.timg1_alarm.take(),
        Harts::Both(hart1.counter(chip.counters)),
        &SAMPLED,
    );
    let mut ticks = hart.router().bind(sample, ticks);
    let sampler = sampler.on(&mut ticks, &on_hart);
    // Let go, its run goes on for the program's life.
    let _hart1 = hart1.run(chip.cycles.cycles(MICROSECOND));
    let (_clocks, shares) = chip.clocks.running();
    let console = CONSOLE.device(hart.router(), chip.console, console_usb, shares.console);
    let mut host = Host {
        console,
        hart: hart.on_hart(),
        timer: own.timer(),
        boot,
        last,
        writer: WRITER.take(writer),
        observing: (oer_hil_agent::profile::served(sampler), Observing),
        commanding: (
            NoCommand,
            Spins::new(alarm, chip.cycles.cycles(MICROSECOND), own.timer()),
        ),
    };
    pinned!(host = serve(&mut host));
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        Root::new(host),
    )
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module, the spins' request and the sampler's.
    KEYS = [profile::Request, shares::Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// The image's requests: the profile's, answered at once, and the spins'.
type Requests = oer_protocols_host_link_device::service::Either<profile::Request, shares::Request>;

/// What the console answers at once of the spins: nothing.
struct Observing;

impl shares::Observer for Observing {}

/// What commands of the profile: nothing.
struct NoCommand;

impl profile::Commander for NoCommand {}

impl shares::Commander for Spins<'_> {
    async fn spin(&mut self, request: shares::Spin) -> shares::Spun {
        Self::spin(self, request).await
    }
}

/// What the host's link takes at boot, and the two values the requests are answered
/// by.
struct Host<'t> {
    console: Device<ConsoleUsb>,
    hart: OnHart<0>,
    timer: Timer<'t>,
    boot: u64,
    last: Last,
    writer: &'static mut oer_hil_agent::Writer,
    observing: (
        oer_hil_agent::profile::Serving<'t, SampleToken, SAMPLES>,
        Observing,
    ),
    commanding: (NoCommand, Spins<'t>),
}

/// The application level's task: the HIL console, which runs each command.
async fn serve(host: &mut Host<'_>) {
    let mut console = host.console.on(&host.hart, &host.timer).await;
    oer_hil_agent::serve::<Requests, _, _>(
        console.stream(),
        host.boot,
        &host.last,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
            lanes: &mut oer_hil_agent::lanes::Lanes::none(),
        },
    )
    .await
}
