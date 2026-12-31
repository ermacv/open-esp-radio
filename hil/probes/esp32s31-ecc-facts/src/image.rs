//! The image: a staged boot, the boot hart's thread executor with the
//! console and the HIL agent. Every calculation runs in the console's
//! command on the boot hart's thread context, and the sampler, above all
//! levels, says where the time goes when a run asks for a profile.

use core::convert::Infallible;

use oer_hil_services_ecc_facts::{self as service, Request};
use oer_hil_services_profile::sampler as profile;
use oer_portable_machine_riscv::OnHart;
use oer_portable_memory_placement::{Next, Place, pinned};
use oer_portable_time_contracts_settle::{SettleCounter as _, SettleLimit};
use oer_soc_espressif_esp32s31_composition::Esp32s31;
use oer_soc_espressif_esp32s31_composition::console::{self, Device};
use oer_soc_espressif_esp32s31_composition::crypto::EccRight;
use oer_soc_espressif_esp32s31_composition::crypto::{EccEvents, EccPart, ecc_interrupt};
use oer_soc_espressif_esp32s31_composition::sampler::{Harts, Memory, SamplerPart};
use oer_soc_espressif_esp32s31_composition::{
    platform::Entropy,
    start::{self, Alarm0, Chip, Last, StartFault, Time, Timer, Wake0},
};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{EccParts, split};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm0;
use oer_soc_espressif_family_interrupt_table::WithPend;
use oer_soc_espressif_family_platform_executor::{HandlerNotify, Root, Waits};

use crate::bench::{Bench, Crypto};

oer_soc_espressif_family_platform_runtime::interrupt_table! {
    byte: [oer_soc_espressif_esp32s31_hal::system::platform::LineEnable];
    contexts { app: 1; profile: 5; }
    wake: WakeToken = Wake0 => Wake0::enter, line 40, context app, hart 0, Hardware;
    console_usb: ConsoleUsb = console::Part => console::interrupt, line 41, context app, hart 0, Hardware;
    alarm: AppAlarm = Alarm0<SystimerAlarm0> => Alarm0::enter, line 42, context app, hart 0, Hardware;
    ecc: EccDone = EccPart<Told> => ecc_interrupt, line 43, context app, hart 0, Hardware;
    sample: SampleToken = SamplePart => SamplerPart::enter, line 44, context profile, hart 0, Hardware;
}

/// The samples that wait for the host: 85 ms at one in 250 us.
const SAMPLES: usize = 341;

oer_soc_espressif_family_platform_runtime::placed_static! {
    static SAMPLER: Place<Next<start::First>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
    /// What the accelerator's handler tells of an end.
    static CURVE: Place<Next<Next<start::First>>, EccEvents<Told>> = Place::new(EccEvents::new()), in critical_data "ecc_facts";
}

/// What tells the task that waits for an end.
pub(crate) type Told = HandlerNotify<Esp32s31>;

/// The part of the sampler's entry.
type SamplePart = SamplerPart<SAMPLES>;

oer_soc_espressif_esp32s31_composition::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// One microsecond, by which the hart's cycles are counted.
const MICROSECOND: SettleLimit = SettleLimit::constant::<1>();

/// Bring the probe up and run it for good.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        ecc,
        sample,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm0);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;
    let EccParts {
        engine,
        operands,
        status,
        memories,
        surroundings,
    } = chip.ecc;
    let (block, done) = split(engine, operands, status);
    let (writer, rights) = chip.rights.next();
    let (right, rights) = rights.next();
    let (curve, _rights) = rights.next();
    let (ends, hears) = CURVE.take(curve).split();
    let done = WithPend {
        part: done,
        pend: ends,
    };
    let line = hart.router().bind(ecc, done);
    let (_clocks, shares) = chip.clocks.running();
    let bench = Bench::new(
        Crypto {
            ecc: block.served(EccRight::new(line, hart.on_hart())),
            memories,
            hears,
            surroundings,
            // Its blocks are polled: no entry of the table binds the AES interrupt.
            aes: chip.aes.into_polled(),
            // Its blocks too.
            sha: chip.sha.into_polled(),
            clocks: chip.crypto_clocks.sharing(shares.crypto),
        },
        chip.cycles,
        chip.cycles.cycles(MICROSECOND),
        own.timer(),
    );
    let on_hart = hart.on_hart();
    let (ticking, _group) = chip.timg1_alarm.take();
    let (sampler, ticks) = SAMPLER.take(right).split(ticking, Harts::Own);
    let mut ticks = hart.router().bind(sample, ticks);
    let sampler = sampler.on(&mut ticks, &on_hart);
    let console = console::device(hart.router(), chip.console, console_usb, shares.console);
    let mut host = Host {
        console,
        hart: hart.on_hart(),
        timer: own.timer(),
        boot,
        last,
        writer: WRITER.take(writer),
        observing: (oer_hil_agent::profile::served(sampler), Observing),
        commanding: (NoCommand, Owner(bench)),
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
    /// The probe: the base module, the ECC facts' requests and the sampler's.
    KEYS = [profile::Request, Request]
}

const IMAGE: oer_hil_agent::Image = oer_hil_agent::Image {
    keys: KEYS,
    well: oer_hil_agent::SaysWell::Link,
};

/// The console's state: only the console's task touches it.
static WRITER: Place<start::First, oer_hil_agent::Writer> =
    Place::new(oer_hil_agent::Writer::new());

/// The image's requests: the profile's, answered at once, and the facts'.
type Requests = oer_protocols_host_link_device::service::Either<profile::Request, Request>;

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

    async fn look(&mut self, request: service::Look) -> service::Looked {
        self.0.look(&request)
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

    async fn hash(&mut self, request: service::Hash) -> service::Hashed {
        self.0.hash(&request)
    }

    async fn step(&mut self, request: service::Step) -> service::Stepped {
        self.0.step(&request)
    }

    fn derive(&mut self, request: service::Derive) -> impl Future<Output = service::Derived> {
        let bench = &mut self.0;
        async move { bench.derive(&request).await }
    }

    async fn compress(&mut self, request: service::Compress) -> service::Compressed {
        crate::hashes::compress(&request, || self.0.sample())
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
    commanding: (NoCommand, Owner<'t>),
}

/// The application level's task: the HIL console, which runs each command
/// on the accelerators' owner.
async fn serve(host: &mut Host<'_>) {
    let mut console = host.console.on(&host.hart, &host.timer).await;
    oer_hil_agent::serve::<Requests, _, _>(
        console.stream(),
        host.boot,
        (&host.last, &host.timer),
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
