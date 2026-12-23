//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent. Every calculation runs in the console's
//! command on the boot hart's thread context, and the sampler, above all
//! levels, says where the time goes when a run asks for a profile.

use core::{convert::Infallible, pin::pin};

use oer_hil_services_ecc_facts::{self as service, Request};
use oer_hil_services_profile::sampler as profile;
use oer_portable_memory_placement::Place;
use oer_portable_records_diagnostics::{Name, name};
use oer_portable_time_contracts_settle::{SettleCounter as _, SettleLimit};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::sampler::{Storage, Timer0};
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31, reset_causes,
    start::{self, Chip, Hart0Tasks, StartFault},
};
use oer_soc_espressif_esp32s31_hal::peripherals::aes::AesInterrupt;
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{Done, EccPlacement};
use oer_soc_espressif_esp32s31_hal::peripherals::software_interrupt::FromCpu0Irq;
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_esp32s31_hal::peripherals::timg1_alarm::Timg1AlarmInterrupt;
use oer_soc_espressif_esp32s31_hal::peripherals::usb_serial_jtag::ConsoleInterrupt;
use oer_soc_espressif_esp32s31_hal::system::platform::BOOT_HART;
use oer_soc_espressif_esp32s31_platform_board as board;
use oer_soc_espressif_family_platform_executor::Root;

use crate::bench::{Bench, Crypto};
use crate::usb;

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: oer_soc_espressif_family_platform_runtime::interrupts::LINES,
    handler_attributes: [];
    contexts { app: 1; sampler: 6; }
    wake: WakeToken = FromCpu0Irq => oer_soc_espressif_family_platform_executor::wake_handler::<Esp32s31, 0, FromCpu0Irq>, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = ConsoleInterrupt => crate::usb::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = SystimerAlarm0 => oer_soc_espressif_family_platform_executor::alarm_interrupt::<Hart0Tasks, 0, SystimerAlarm0>, line 42, context app, hart 0, Hardware;
    ecc: EccDone = Done<'static, EccPlacement> => crate::bench::interrupt, line 43, context app, hart 0, Hardware;
    sample: SampleToken = Timg1AlarmInterrupt => crate::image::sample, line 44, context sampler, hart 0, Hardware;
}

/// The samples that wait for the host: 85 ms at one in 250 us.
const SAMPLES: usize = 341;

oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLER: Storage<SampleToken, SAMPLES, Timer0> = Storage::new(), in critical_data "sampler";
}

/// The sampler's handler.
fn sample(part: &mut Timg1AlarmInterrupt) {
    SAMPLER.interrupt(part);
}

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// One microsecond, by which the hart's cycles are counted.
const MICROSECOND: SettleLimit = match SettleLimit::new(Duration::from_micros(1)) {
    Some(limit) => limit,
    None => panic!("a microsecond is a settle's length"),
};

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let previous = chip.previous();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable, board::BootstrapPsram)?;
    let causes = reset_causes::read(chip.reset_cause);
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, irq.alarm, timer.alarm0)?;
    let boot = start::identity(chip.entropy, chip.cycles)?;
    // No entry of the table binds the AES interrupt: its blocks are polled.
    let silent = hart.router().silent::<AesInterrupt>();
    // The pads stay held by this frame, which lives as long as the program.
    let (console, _pads) =
        usb::open(hart.router(), irq.console_usb).map_err(|error| error.reason())?;
    let (writer, rights) = chip.rights.next();
    let (status, _rights) = rights.next();
    let (bench, done) = Bench::new(
        Crypto {
            ecc: chip.ecc,
            aes: chip.aes.into_polled(silent),
            clocks: chip.crypto_clocks,
            reference: chip.reference_240,
        },
        chip.cycles,
        chip.cycles.cycles(MICROSECOND),
        time.timer(),
        status,
    );
    let _bound = hart.router().bind(irq.ecc, done);
    let sampler = SAMPLER
        .init(chip.timg1_alarm, hart.router(), irq.sample)
        .ok_or(name!("sampler"; 32))?;
    let mut host = Host {
        console,
        boot,
        records: oer_hil_agent::Records {
            reset_cause: causes.of(BOOT_HART),
            previous_panic: previous.panic,
            previous_exception: previous.exception,
        },
        writer: WRITER.take(writer),
        observing: (oer_hil_agent::profile::served(sampler), Observing),
        commanding: (NoCommand, Owner(bench)),
    };
    let host = pin!(serve(&mut host));
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        irq.wake,
        lines.irq0,
        Root::new(host),
    )
}

oer_protocols_hil_agent::image_keys! {
    /// The probe: the base module, the ECC facts' requests and the sampler's.
    KEYS = [profile::Request, Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image { keys: KEYS };

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// The image's requests: the profile's, answered at once, and the facts'.
type Requests = oer_protocols_hil_agent::base::Either<profile::Request, Request>;

/// What commands of the profile: nothing.
struct NoCommand;

impl profile::Commander for NoCommand {}

/// What the console answers at once of the facts: nothing; every request is
/// a command.
struct Observing;

impl service::Observer for Observing {}

/// The accelerators' owner on the boot hart.
struct Owner<'t>(Bench<'t>);

impl service::Commander for Owner<'_> {
    async fn find(&mut self, _request: service::Find) -> service::Found {
        self.0.found()
    }

    async fn calculate(&mut self, request: service::Calculate) -> service::Calculated {
        self.0.calculate(&request)
    }

    fn operate(&mut self, request: service::Operate) -> impl Future<Output = service::Operated> {
        // The request lies in the future once: an `async fn` holds its
        // argument twice.
        let bench = &mut self.0;
        async move { bench.operate(&request).await }
    }

    async fn chain(&mut self, request: service::Chain) -> service::Chained {
        self.0.chain(&request)
    }

    async fn compute(&mut self, request: service::Compute) -> service::Computed {
        oer_portable_machine_riscv::interrupt_free(|| {
            crate::software::compute(&request, || self.0.sample())
        })
    }

    async fn encrypt(&mut self, request: service::Encrypt) -> service::Encrypted {
        self.0.encrypt(&request)
    }
}

/// What the host's link takes at boot, and the two values the requests are answered
/// by.
struct Host<'t> {
    console: usb::Console,
    boot: u64,
    records: oer_hil_agent::Records,
    writer: &'static mut oer_hil_agent::Writer,
    observing: (
        oer_hil_agent::profile::Serving<SampleToken, Timer0, SAMPLES>,
        Observing,
    ),
    commanding: (NoCommand, Owner<'t>),
}

/// The application level's task: the HIL console, which runs each command
/// on the accelerators' owner.
async fn serve(host: &mut Host<'_>) {
    let Err(Broken) = oer_hil_agent::serve::<_, Requests, _, _, _>(
        &mut host.console,
        host.boot,
        &host.records,
        IMAGE,
        oer_hil_agent::Mount {
            writer: host.writer,
            observer: &mut host.observing,
            commander: &mut host.commanding,
        },
        Broken,
    )
    .await;
    // Without its console the probe serves nobody: the next boot says why.
    ends(name!("console"; 32))
}

/// How the running probe ends by its own fault: the reason is recorded, the chip
/// reset, and the next boot says it.
pub(crate) fn ends(reason: Name<32>) -> ! {
    StartFault::from(reason).record_and_reset()
}

/// The console's transport broke its contract.
struct Broken;
