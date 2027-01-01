//! The start on the ESP32-S31 of an image on one hart, and the one module that names the chip.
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
    self, Addresses, Caps, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
};
use oer::network::Eui48;
use oer::network::core::{Interface, Mtu};
use oer::network::runtime::ConfigurationWatch;
use oer::station::{Engines, Pair};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, Writer};
use oer_hil_echo::link::{Moves, NothingRead};
use oer_hil_echo::place::{AGE, Ends};
use oer_hil_echo::radio::{self, Made, Places};
use oer_hil_echo::speed::Idles;
use oer_hil_echo::users::{self as echo, Address};
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_hil_services_station::Request;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::one_context::Latest;
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use crate::commands::{AsksStanding, Commands};
use crate::random::Watched;
use crate::services;
use crate::settings::start::{PHY, SETTINGS};
use crate::stands::{NOTHING, Reads, follow};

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
type OfStreams = Next<OfSpeed>;
/// Those for a stream, to the owner of the server's seat.
static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new());
type OfLease = Next<OfStreams>;
/// The console's question for the network's address, to the network's users.
static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new());

#[cfg(oer_cpu_load)]
use oer::esp32s31::account::HartWindow;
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
/// The link's service and the station's.
type Own = oer_hil_agent::Either<oer_hil_services_link::Request, Request>;
#[cfg(oer_profile)]
type Requests = oer_hil_agent::Either<profile::Request, Own>;
#[cfg(not(oer_profile))]
type Requests = Own;

/// Nothing of the profile is a command.
#[cfg(oer_profile)]
struct NoCommand;
#[cfg(oer_profile)]
impl profile::Commander for NoCommand {}

/// Start the image on `chip`, whose radio and network share hart 0.
///
/// # Errors
///
/// The step that refused.
pub fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
        ecc,
        data,
        data_alarm,
        wifi,
        #[cfg(oer_profile)]
        sample,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let random_failures = Latest::new(0);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (level_alarm, _group) = chip.timg0_alarm.take();
    let (station, rights) = station::start(
        &hart,
        chip.rights,
        station::Rows {
            data,
            data_alarm,
            wifi,
            ecc,
        },
        station::Devices {
            radio: chip.radio,
            reference: shares.radio,
            mac_events: chip.mac_events,
            alarm: level_alarm,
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
    );
    let (writer, rights) = rights.next();
    let (memory, rights) = rights.next();
    let (address, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (streams, rights) = rights.next();
    let (lease, rights) = rights.next();
    #[cfg(oer_profile)]
    let (rest, mut ticks) = {
        let (memory, _rights) = rights.next();
        let (ticking, _group) = chip.timg1_alarm.take();
        sampler::sampler(SAMPLER.take(memory), ticking, sample, (&hart, Harts::Own))
    };
    #[cfg(not(oer_profile))]
    drop(rights);
    #[cfg(oer_profile)]
    let on_hart = hart.on_hart();
    #[cfg(oer_profile)]
    let sampler = rest.on(&mut ticks, &on_hart);
    #[cfg(not(oer_profile))]
    let sampler = core::marker::PhantomData::<&()>;
    let station::Parts {
        session,
        controller,
        mut controller_ends,
        curve,
        asks,
        secrets,
        counted,
        network,
        net,
    } = station;
    let seed = u64::from(seed);
    let made = radio::network(
        network,
        NETWORK.take(memory),
        Interface::dhcp(addresses.station.get(), Mtu::ETHERNET, AGE, seed),
        seed,
    );

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    #[cfg(oer_cpu_load)]
    let whole = account::WholeHart::over(
        HartWindow::over(hart.on_hart(), chip.cache_counters),
        time.clock,
    );
    #[cfg(not(oer_cpu_load))]
    let whole = oer_hil_echo::speed::NothingBeside;
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    let (ask_lease, lease_answers) = LEASE.take(lease).split();
    let (commands, standing) = Commands::over(asks, secrets, PHY, time.clock);
    let moves = Moves::over(counted, (ask_speed, ask_streams), (time.clock, whole));
    let mut commands = serving((moves, commands));
    match runs(
        (session, (controller, &mut controller_ends), curves),
        (
            &mut engines,
            &mut Watched {
                source: Random(entropy),
                count: |random: &Random| random.0.failures(),
                failures: &random_failures,
            },
        ),
        &timer,
        Beside {
            network: made,
            address: ADDRESS.take(address),
            port: net,
            speed,
            streams,
            lease: lease_answers,
            host: Host {
                runner: Runner {
                    hart,
                    own,
                    watchdog: chip.watchdogs.rtc,
                    line: lines.line0,
                    wake,
                    irq: lines.irq0,
                },
                random_failures: &random_failures,
                own: addresses.station.get(),
                clock: time.clock,
                console,
                boot,
                last: &last,
                writer: WRITER.take(writer),
                lease: ask_lease,
                sampler,
                standing,
                commands: &mut commands,
            },
        },
    ) {}
}

/// What the users of the radio have.
struct Beside<'a, C, I> {
    network: Made<NetworkBrand, NetPort>,
    address: &'static mut ConfigurationWatch,
    port: &'static mut NetPort,
    /// The host's questions for datagrams.
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    /// And those for a stream.
    streams: Answering<'static, MoveStream, StreamMoved>,
    /// The end that answers for the network's address.
    lease: Answering<'static, (), Address>,
    host: Host<'a, C, I>,
}

/// The questions of the link and the station's commands.
type OfTheLink<C, I> = (
    Moves<'static, Heard, Level, C, I>,
    Commands<'static, Caps, C>,
);
/// What serves the host's commands: those, and beside the profile's service, which has none.
#[cfg(oer_profile)]
type Serves<C, I> = (NoCommand, OfTheLink<C, I>);
#[cfg(not(oer_profile))]
type Serves<C, I> = OfTheLink<C, I>;

#[cfg(oer_profile)]
const fn serving<C, I>(of_the_link: OfTheLink<C, I>) -> Serves<C, I> {
    (NoCommand, of_the_link)
}
#[cfg(not(oer_profile))]
const fn serving<C, I>(of_the_link: OfTheLink<C, I>) -> Serves<C, I> {
    of_the_link
}

/// What the console has, and the runner of all.
struct Host<'a, C, I> {
    runner: Runner<'a>,
    /// How often the random source was refused by its own health tests.
    random_failures: &'a Latest<u32>,
    /// The station's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    /// The end that asks for the network's address.
    lease: Asking<'static, (), Address>,
    sampler: Sampler<'a>,
    /// The end that asks where the station stands.
    standing: AsksStanding<'static>,
    /// What serves the host's commands. It stays where the start made it.
    commands: &'a mut Serves<C, I>,
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock, I: Idles>(
    (session, (controller, ends), curves): (
        station::Session,
        (station::Controller, &mut station::ControllerEnds),
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut impl RandomSource),
    timer: &impl Timer,
    beside: Beside<'_, C, I>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(ends, engines, random, timer));
    users((radio, control, curves), timer, beside)
}

/// Those of the network lie here.
fn users<C: Clock, I: Idles>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    timer: &impl Timer,
    beside: Beside<'_, C, I>,
) -> Infallible {
    let Beside {
        network: Made { mut service, ends },
        address,
        port,
        mut speed,
        streams: mut asked_streams,
        lease: mut leased,
        host,
    } = beside;
    let Ends { mut udp, mut tcp } = ends;
    let on_hart = host.runner.hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
    let address = service.watch(address);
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
            pinned!(streams = echo::streams(&mut tcp, &mut asked_streams, timer, &idles));
            pinned!(addresses = echo::addresses(address, &mut leased));
            select(select(datagrams, streams), addresses).await;
        }
    );
    consoles((radio, control, curves), (net, echoes), timer, host)
}

/// Those of the console lie here, apart from the others, so that no frame of a call has them all; and the executor runs
/// each for good.
fn consoles<C: Clock, I: Idles>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    (net, echoes): (
        Pin<&mut impl Future<Output = ()>>,
        Pin<&mut impl Future<Output = ()>>,
    ),
    timer: &impl Timer,
    host: Host<'_, C, I>,
) -> Infallible {
    let Host {
        runner,
        random_failures,
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        lease: ask_lease,
        sampler,
        standing,
        commands,
    } = host;
    let on_hart = runner.hart.on_hart();
    let stands = Latest::new(NOTHING);
    let reads = Reads {
        stands: &stands,
        random_failures,
        own,
        clock: &clock,
    };
    #[cfg(oer_profile)]
    let mut reads = (
        oer_hil_agent::profile::served(sampler),
        (NothingRead, reads),
    );
    #[cfg(not(oer_profile))]
    let (core::marker::PhantomData, mut reads) = (sampler, (NothingRead, reads));
    pinned!(follows = follow(standing, ask_lease, &clock, &stands));
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, timer).await;
            oer_hil_agent::serve::<Requests, _, _>(
                console.stream(),
                boot,
                (last, timer),
                services::IMAGE,
                Mount {
                    writer,
                    observer: &mut reads,
                    commander: commands,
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

/// What the one hart did in a window, as the host is told it.
#[cfg(oer_cpu_load)]
mod account {
    use oer::esp32s31::account::{HartWindow, Spent, Work};
    use oer::time::{Clock, Duration, Instant};
    use oer_hil_services_link as told;

    use oer_hil_echo::speed::{Idles, whole};

    /// The one hart, which is the console's and the network's.
    pub struct WholeHart<C> {
        window: HartWindow,
        clock: C,
        begun: Instant,
    }

    impl<C: Clock> WholeHart<C> {
        pub fn over(window: HartWindow, clock: C) -> Self {
            Self {
                window,
                begun: clock.now(),
                clock,
            }
        }
    }

    impl<C: Clock> Idles for WholeHart<C> {
        /// The hart is the network's too, whose account the answer has.
        fn idle(&self) -> Option<Duration> {
            None
        }

        fn begins(&mut self) {
            self.begun = self.clock.now();
            self.window.begins();
        }

        fn spent(&mut self) -> Option<told::Spent> {
            let spent = self.window.spent();
            Some(told::Spent {
                us: whole(self.clock.now().saturating_duration_since(self.begun)),
                idle_us: whole(spent.idle),
                all: work(spent.all, 0),
                level: entered(spent.level),
                handlers: entered(spent.handlers),
                code: told::Bus {
                    lines_filled: spent.code.lines_filled,
                    cycles_waited: spent.code.waited.count(),
                    overflowed: spent.code.overflowed,
                },
                data: told::Bus {
                    lines_filled: spent.data.lines_filled,
                    cycles_waited: spent.data.waited.count(),
                    overflowed: spent.data.overflowed,
                },
            })
        }
    }

    const fn entered(spent: Spent) -> told::Work {
        work(spent.work, spent.entries)
    }

    const fn work(work: Work, entries: u32) -> told::Work {
        told::Work {
            cycles: work.cycles.count(),
            instructions: work.instructions.count(),
            entries,
        }
    }
}
