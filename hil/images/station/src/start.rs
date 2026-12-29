//! The image's start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything and places it. What stays for good then lies in the frames of the two functions
//! behind it, neither of which returns: the futures of the radio in [`runs`], those of its users in
//! [`users`], which has the executor run all of them.

use core::convert::Infallible;
use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::station::{
    self, Addresses, Caps, Heard, NetPort, NetworkBrand, On, Random, RfPolicy, Settings,
    TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
};
use oer::network::Eui48;
use oer::network::runtime::ConfigurationWatch;
use oer::station::{
    ArbiterPolicy, Decibels, Engines, Pair, PhyFormat, ScanChannel, ScanChannels, ScanEnds,
    StaPhyRequest, StationListenInterval, Width,
};
use oer::time::{Clock, Duration, Timer};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_station::{DatagramsMoved, MoveDatagrams, Request};
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::one_context::Latest;
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use oer_hil_images_station::commands::{AsksStanding, Commands};
use oer_hil_images_station::place::{self, Ends, Made, Places};
use oer_hil_images_station::speed::NothingBeside;
use oer_hil_images_station::stands::{Address, NOTHING, Reads, follow};
use oer_hil_images_station::{echo, services, settings};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = station::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort>> = Place::new(zeroed());
type OfAddress = Next<OfMemory>;
/// The network's address, as it says it.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
type OfSpeed = Next<OfAddress>;
/// The host's questions for datagrams, to the owner of the network's socket.
static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new());
type OfLease = Next<OfSpeed>;
/// The console's question for the network's address, to the network's users.
static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new());

static CHANNELS: [ScanChannel<On>; settings::CHANNELS.len()] =
    match station::scanned(&settings::DOMAIN, settings::CHANNELS) {
        Ok(channels) => channels,
        Err(_) => panic!("the domain or the chip refuses a channel"),
    };

static WIDE: [On; settings::WIDE.len()] = match station::wide(&settings::DOMAIN, settings::WIDE) {
    Ok(channels) => channels,
    Err(_) => panic!("the domain or the chip refuses a wide channel"),
};

/// The numbers of the radio's composition, none of them tuned.
static SETTINGS: Settings = Settings {
    channels: match ScanChannels::new(&CHANNELS) {
        Some(channels) => channels,
        None => panic!("there is one"),
    },
    wide_channels: &WIDE,
    first: CHANNELS[0].channel(),
    power_cap: None,
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &settings::FAILING,
    station: settings::STATION,
    arbiter: match ArbiterPolicy::DEFAULT.alone::<Caps>() {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    dwell: Duration::from_millis(120),
    scan_ends: ScanEnds::BehindTheLast,
    skipped_absences: 3,
    access_point_margin: Decibels::new(10),
    listen_interval: StationListenInterval::DEFAULT,
    block_ack: &settings::BLOCK_ACK,
    joins: settings::JOINS,
};

/// The formats that the station asks for: 40 MHz where the network has them, without HE, which the image's set
/// has not.
const PHY: StaPhyRequest<Caps> = match StaPhyRequest::new(
    PhyFormat::NonHt.set().union(PhyFormat::Ht.set()),
    Width::Mhz40,
) {
    Ok(phy) => phy,
    Err(_) => panic!("the chip has them"),
};

const _: () = {
    if place::COPIES != station::COPIES {
        panic!("the pool has a block for each place that the radio's level copies into");
    }
};

#[cfg(oer_profile)]
use oer::esp32s31::sampler::{self, Harts, Memory, Opened, SAMPLES, SampleToken};
#[cfg(oer_profile)]
use oer_hil_services_profile::sampler as profile;

#[cfg(oer_profile)]
sampler::placed_static! {
    /// The samples of the program counter, until the host has them.
    static SAMPLER: Place<Next<OfLease>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
}

/// What an image of the class `profile` serves beside its own: the sampler.
#[cfg(oer_profile)]
type Sampler<'a> = Opened<'a, SampleToken, SAMPLES>;
#[cfg(not(oer_profile))]
type Sampler<'a> = core::marker::PhantomData<&'a ()>;
#[cfg(oer_profile)]
type Requests = oer_hil_agent::Either<profile::Request, Request>;
#[cfg(not(oer_profile))]
type Requests = Request;

/// Nothing of the profile is a command.
#[cfg(oer_profile)]
struct NoCommand;
#[cfg(oer_profile)]
impl profile::Commander for NoCommand {}

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
        ecc,
        radio,
        radio_alarm,
        wifi,
        #[cfg(oer_profile)]
        sample,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (station, rights) = station::start(
        &hart,
        chip.rights,
        station::Rows {
            radio,
            radio_alarm,
            wifi,
            ecc,
        },
        station::Devices {
            radio: chip.radio,
            reference: shares.radio,
            mac_events: chip.mac_events,
            alarm: chip.timg0_alarm.take(),
            ecc: chip.ecc,
            pend_lines: chip.pend_lines,
            cycles: chip.cycles,
        },
        (
            station::Identity {
                addresses,
                seed,
                slow_clock: station::slow_clock_period()?,
            },
            time.clock,
        ),
        &SETTINGS,
    )?;
    let (writer, rights) = rights.next();
    let (memory, rights) = rights.next();
    let (address, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (lease, rights) = rights.next();
    #[cfg(oer_profile)]
    let (rest, mut ticks) = {
        let (memory, _rights) = rights.next();
        sampler::sampler(
            SAMPLER.take(memory),
            chip.timg1_alarm.take(),
            sample,
            (&hart, Harts::Own),
        )
    };
    #[cfg(not(oer_profile))]
    drop(rights);
    #[cfg(oer_profile)]
    let on_hart = hart.on_hart();
    #[cfg(oer_profile)]
    let sampler = rest.on(&mut ticks, &on_hart);
    #[cfg(not(oer_profile))]
    let sampler = core::marker::PhantomData::<&()>;
    let station::Station {
        session,
        controller,
        curve,
        asks,
        secrets,
        counted,
        network,
        net,
    } = station;
    let made = place::network(
        network,
        NETWORK.take(memory),
        (addresses.station.get(), u64::from(seed)),
    );

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
    let (ask_speed, speed) = SPEED.take(speed).split();
    match runs(
        (session, controller, curves),
        (&mut engines, &mut Random(entropy)),
        &timer,
        Beside {
            runner: Runner {
                hart,
                own,
                watchdog: chip.watchdogs.rtc,
                line: lines.line0,
                wake,
                irq: lines.irq0,
            },
            own: addresses.station.get(),
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            network: made,
            address: ADDRESS.take(address),
            port: net,
            speed,
            lease: LEASE.take(lease).split(),
            sampler,
            station: Commands::over(
                asks,
                secrets,
                (counted, ask_speed),
                PHY,
                (time.clock, NothingBeside),
            ),
        },
    ) {}
}

/// What the users of the radio have.
struct Beside<'a, C> {
    runner: Runner<'a>,
    /// The station's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    network: Made<NetworkBrand, NetPort>,
    address: &'static mut ConfigurationWatch,
    port: &'static mut NetPort,
    /// The host's questions for datagrams.
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    /// The end that asks for the network's address, and the one that answers.
    lease: (
        Asking<'static, (), Address>,
        Answering<'static, (), Address>,
    ),
    sampler: Sampler<'a>,
    /// The host's commands, and where the station stands.
    station: (
        Commands<'static, Caps, Heard, Level, C, NothingBeside>,
        AsksStanding<'static>,
    ),
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock>(
    (session, controller, curves): (
        station::Session,
        station::Controller,
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut Random),
    timer: &impl Timer,
    beside: Beside<'_, C>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(engines, random, timer));
    users((radio, control, curves), timer, beside)
}

/// Those of its users lie here, and the executor runs all of them for good.
fn users<C: Clock>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    timer: &impl Timer,
    beside: Beside<'_, C>,
) -> Infallible {
    let Beside {
        runner,
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        network: Made { service, ends },
        address,
        port,
        mut speed,
        lease: (ask_lease, mut leased),
        sampler,
        station: (commands, standing),
    } = beside;
    let Ends { mut udp, mut tcp } = ends;
    let on_hart = runner.hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
    let address = service.watch(address);
    let stands = Latest::new(NOTHING);
    let reads = Reads {
        stands: &stands,
        own,
        clock: &clock,
    };
    #[cfg(oer_profile)]
    let (mut reads, mut commands) = (
        (oer_hil_agent::profile::served(sampler), reads),
        (NoCommand, commands),
    );
    #[cfg(not(oer_profile))]
    let (core::marker::PhantomData, mut reads, mut commands) = (sampler, reads, commands);
    pinned!(
        net = async {
            // Nobody stops it: whatever ends a run, the next goes on.
            loop {
                service.run(port, timer, &mut ()).await;
            }
        }
    );
    pinned!(
        echoes = async {
            pinned!(datagrams = echo::datagrams(&mut udp, &mut speed, timer, &idles));
            pinned!(streams = echo::streams(&mut tcp, timer));
            pinned!(addresses = echo::addresses(address, &mut leased));
            select(select(datagrams, streams), addresses).await;
        }
    );
    pinned!(follows = follow(standing, ask_lease, &clock, &stands));
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, timer).await;
            oer_hil_agent::serve::<Requests, _, _>(
                console.stream(),
                boot,
                last,
                services::IMAGE,
                Mount {
                    writer,
                    observer: &mut reads,
                    commander: &mut commands,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    runner.run((
        (Root::new(radio), (Root::new(control), Root::new(curves))),
        (
            (Root::new(net), Root::new(echoes)),
            (Root::new(follows), Root::new(host)),
        ),
    ))
}
