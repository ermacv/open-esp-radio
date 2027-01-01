//! The image's start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything but the network and places it. What stays for good on hart 0 then lies in the frames
//! of the two functions behind it, neither of which returns: the futures of the radio in [`runs`], those of the
//! console in [`users`], which has the executor run all of them. The network is made on hart 1, in [`network`].

use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::station::{
    self, Addresses, Caps, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
    secondary::{self, OnHart1},
};
use oer::network::Eui48;
use oer::network::core::NetworkClaim;
use oer::network::core::{Interface, Mtu};
use oer::network::runtime::ConfigurationWatch;
use oer::station::{Engines, Pair, StationWatch};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, RadioTells, Writer};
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
use oer_portable_memory_placement::{Next, Place, Right, pinned, zeroed::zeroed};

use oer_hil_images_station::commands::{Commands, NamedNetwork};
use oer_hil_images_station::random::Watched;
use oer_hil_images_station::services;
use oer_hil_images_station::settings::start::{PHY, SETTINGS};
use oer_hil_images_station::stands::{NOTHING, Reads, follow};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = station::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes. Hart 1 alone reaches it.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort>> = Place::new(zeroed());
type OfAddress = Next<OfMemory>;
/// The network's address, as it says it on hart 1.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
type OfSpeed = Next<OfAddress>;
type OfStreams = Next<OfSpeed>;
type OfLease = Next<OfStreams>;
type OfErrand = Next<OfLease>;
secondary::placed_static! {
    /// The host's questions for datagrams, to the owner of the network's socket.
    static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new()), in critical_data "speed";
    /// Those for a stream, to the owner of the server's seat.
    static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new()), in critical_data "streams";
    /// The console's question for the network's address, to the network's users.
    static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new()), in critical_data "lease";
    /// What hart 1 is lent.
    static ERRAND: Place<OfErrand, MaybeUninit<Errand>> = Place::new(MaybeUninit::uninit()), in critical_data "errand";
}

type OfNamed = Next<OfErrand>;
/// The network that the host named last.
static NAMED: Place<OfNamed, NamedNetwork<Caps>> = Place::new(None);

/// MEASURE (764/10): what hart 1 does in a window, but for its buses.
struct Hart1<'a> {
    hart: &'a oer_portable_machine_riscv::OnHart<1>,
    from: core::cell::Cell<[u64; 2]>,
}

fn own_counts() -> [u64; 2] {
    [
        oer_portable_machine_riscv::cycle64().count(),
        oer_portable_machine_riscv::instret64(),
    ]
}

const NO_BUS: told::Bus = told::Bus {
    lines_filled: 0,
    cycles_waited: 0,
    overflowed: false,
};

impl Idles for Hart1<'_> {
    fn idle(&self) -> Option<oer::time::Duration> {
        idle_of(self.hart).map(|account| account.idle)
    }
    fn begins_here(&self) {
        self.from.set(own_counts());
    }
    fn spent_here(&self) -> Option<told::Spent> {
        let ([cycles, instructions], [c0, i0]) = (own_counts(), self.from.get());
        let none = told::Work {
            cycles: 0,
            instructions: 0,
            entries: 0,
        };
        Some(told::Spent {
            us: 0,
            idle_us: 0,
            all: told::Work {
                cycles: cycles.wrapping_sub(c0),
                instructions: instructions.wrapping_sub(i0),
                entries: 0,
            },
            level: none,
            handlers: none,
            code: NO_BUS,
            data: NO_BUS,
        })
    }
}

/// MEASURE (764/10): the whole of hart 0, and hart 1's buses.
struct Hart0<'a, C> {
    hart: &'a oer_portable_machine_riscv::OnHart<0>,
    window: HartWindow,
    clock: C,
    begun: oer::time::Instant,
}

impl<C: Clock> Idles for Hart0<'_, C> {
    fn idle(&self) -> Option<oer::time::Duration> {
        idle_of(self.hart).map(|account| account.idle)
    }
    fn begins(&mut self) {
        self.begun = self.clock.now();
        self.window.begins();
    }
    fn spent(&mut self) -> Option<told::Spent> {
        let us = self.clock.now().saturating_duration_since(self.begun);
        let us = u32::try_from(us.as_micros()).unwrap_or(u32::MAX);
        Some(oer_hil_echo::spent_of!(self.window.spent(), us))
    }
    fn buses_of_hart_1(&self) -> Option<[told::Bus; 2]> {
        let (code, data) = self.window.of_hart_1();
        Some([
            told::Bus {
                lines_filled: code.lines_filled,
                cycles_waited: code.waited.count(),
                overflowed: code.overflowed,
            },
            told::Bus {
                lines_filled: data.lines_filled,
                cycles_waited: data.waited.count(),
                overflowed: data.overflowed,
            },
        ])
    }
}

/// What hart 1 is lent.
enum Errand {
    /// Make the network and run it.
    Network(Parts),
    /// It has the network, and gives nothing back.
    Runs,
}

/// What the network is made of, and what it and its users have.
struct Parts {
    network: NetworkClaim<NetworkBrand>,
    memory: Right<OfMemory>,
    /// The station's address, and where its numbers begin.
    own: (Eui48, u64),
    port: &'static mut NetPort,
    address: Right<OfAddress>,
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    streams: Answering<'static, MoveStream, StreamMoved>,
    lease: Answering<'static, (), Address>,
    alarm: secondary::HartAlarm1,
}

#[cfg(oer_profile)]
use oer::esp32s31::sampler::{self, Harts, Memory, Opened, SAMPLES, SampleToken};
#[cfg(oer_profile)]
use oer_hil_services_profile::sampler as profile;

#[cfg(oer_profile)]
sampler::placed_static! {
    /// The samples of the program counter, until the host has them.
    static SAMPLER: Place<Next<OfNamed>, Memory<SAMPLES>> = Place::new(Memory::new()), in critical_data "sampler";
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

use oer::esp32s31::account::HartWindow;
use oer_hil_services_link as told;

oer::esp32s31::entry!(main);
secondary::second!(Second: &'static mut Errand => second, table InterruptTable);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        alarm1,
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
    let (errand, rights) = rights.next();
    let (named, rights) = rights.next();
    #[cfg(oer_profile)]
    let (rest, mut ticks) = {
        let (memory, _rights) = rights.next();
        let both = Harts::Both(hart1.counter(chip.counters));
        let (ticking, _group) = chip.timg1_alarm.take();
        sampler::sampler(SAMPLER.take(memory), ticking, sample, (&hart, both))
    };
    #[cfg(not(oer_profile))]
    drop(rights);
    let station::Parts {
        session,
        controller,
        mut controller_ends,
        curve,
        handles,
        secrets,
        counted,
        radio,
        network,
        net,
    } = station;
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    let (ask_lease, lease) = LEASE.take(lease).split();
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm0);
    // The network runs there for good, so the end of the run is nobody's to wait for.
    let _running = hart1.run(ERRAND.take(errand).write(Errand::Network(Parts {
        network,
        memory,
        own: (addresses.station().get(), u64::from(seed)),
        port: net,
        address,
        speed,
        streams,
        lease,
        alarm,
    })));

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: station::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let on_hart = hart.on_hart();
    let on_hart_too = hart.on_hart();
    #[cfg(oer_profile)]
    let sampler = rest.on(&mut ticks, &on_hart);
    #[cfg(not(oer_profile))]
    let sampler = core::marker::PhantomData::<&()>;
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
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
            runner: Runner {
                hart,
                own,
                watchdog: chip.watchdogs.rtc,
                line: lines.line0,
                wake,
                irq: lines.irq0,
            },
            random_failures: &random_failures,
            own: addresses.station().get(),
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            lease: ask_lease,
            sampler,
            station: Commands::over(
                (handles, radio),
                (secrets, NAMED.take(named)),
                PHY,
                time.clock,
            ),
            moves: Moves::over(
                counted,
                (ask_speed, ask_streams),
                (
                    time.clock,
                    Hart0 {
                        hart: &on_hart,
                        window: HartWindow::over(on_hart_too, chip.cache_counters),
                        clock: time.clock,
                        begun: time.clock.now(),
                    },
                ),
            ),
        },
    ) {}
}

/// What the console has.
struct Beside<'a, C, I> {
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
    /// The host's commands, and where the station stands.
    station: (Commands<'static, Caps, C>, StationWatch<'static>),
    /// Their questions of the link.
    moves: Moves<'static, Heard, RadioTells, Level, C, I>,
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

/// Those of the console lie here, and the executor runs all of them for good.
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
        runner,
        random_failures,
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        lease,
        sampler,
        station: (commands, standing),
        moves,
    } = beside;
    let on_hart = runner.hart.on_hart();
    let stands = Latest::new(NOTHING);
    let reads = Reads {
        stands: &stands,
        random_failures,
        own,
        clock: &clock,
    };
    #[cfg(oer_profile)]
    let (mut reads, mut commands) = (
        (
            oer_hil_agent::profile::served(sampler),
            (NothingRead, reads),
        ),
        (NoCommand, (moves, commands)),
    );
    #[cfg(not(oer_profile))]
    let (core::marker::PhantomData, mut reads, mut commands) =
        (sampler, (NothingRead, reads), (moves, commands));
    pinned!(follows = follow(standing, lease, &clock, &stands));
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
                    commander: &mut commands,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    runner.run((
        (Root::new(radio), (Root::new(control), Root::new(curves))),
        (Root::new(follows), Root::new(host)),
    ))
}

/// Hart 1: the network is made here, where its task runs, and runs for good.
fn second(hart: &mut OnHart1<'_, Second>, errand: &'static mut Errand) -> &'static mut Errand {
    if let Errand::Network(parts) = core::mem::replace(errand, Errand::Runs) {
        network(hart, parts);
    }
    errand
}

/// Make the network of `parts` and run it with its users.
fn network(hart: &mut OnHart1<'_, Second>, parts: Parts) {
    let Parts {
        network,
        memory,
        own,
        port,
        address,
        mut speed,
        streams: mut asked_streams,
        mut lease,
        alarm,
    } = parts;
    let (own, seed) = own;
    let interface = Interface::dhcp(own, Mtu::ETHERNET, AGE, seed);
    let Made { mut service, ends } = radio::network(network, NETWORK.take(memory), interface, seed);
    let Ends { mut udp, mut tcp } = ends;
    let address = service.watch(ADDRESS.take(address));
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let idles = Hart1 {
        hart: &on_hart,
        from: core::cell::Cell::new([0; 2]),
    };
    {
        pinned!(
            net = async {
                // Nobody stops it: whatever ends a run, the next goes on.
                loop {
                    service.run(port, &timer, &mut ()).await;
                }
            }
        );
        pinned!(
            echoes = async {
                pinned!(datagrams = echo::datagrams(&mut udp, &mut speed, &timer, &idles));
                pinned!(streams = echo::streams(&mut tcp, &mut asked_streams, &timer, &idles));
                pinned!(addresses = echo::addresses(address, &mut lease));
                select(select(datagrams, streams), addresses).await;
            }
        );
        let _alarm = hart.run(own, (Root::new(net), Root::new(echoes)));
    }
}
