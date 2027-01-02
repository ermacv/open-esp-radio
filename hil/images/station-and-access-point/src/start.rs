//! The start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything but the networks and places it. What stays for good on hart 0 then lies in the frames of the two
//! functions behind it, neither of which returns: the futures of the radio in [`runs`], and those of the console in [`users`],
//! which has the executor run all of them. Both networks are made on hart 1, in [`networks`].

use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::access_point::{ClientsWatch, NetworkWatch};
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::station as joins;
use oer::esp32s31::station::{Caps, Random};
use oer::esp32s31::station_and_access_point::{
    self as radio, Each, Heard, NetPort, NetworkBrand, OursNetPort, OursNetworkBrand,
    TellsLevel as Level,
};
use oer::esp32s31::{
    Chip, Cores, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name, restart_chip,
    secondary::{self, HartAlarm1, OnHart1},
};
use oer::network::Eui48;
use oer::network::core::NoServer;
use oer::network::core::{Interface, Mtu, NetworkClaim, Server};
use oer::network::runtime::ConfigurationWatch;
use oer::station::{Engines, Pair, StationWatch};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Either, Mount, RadioTells, Writer};
use oer_hil_echo::link::{Moves, NothingRead};
use oer_hil_echo::place::{AGE, Ends};
use oer_hil_echo::radio::{self as behind, Made, NEIGHBORS_OF_BOTH, Places};
use oer_hil_echo::speed::Idles;
use oer_hil_echo::users::{self as echo, Address};
use oer_hil_images_access_point::commands::{self as ours, OfAccessPoint, asked_to_restart};
use oer_hil_images_access_point::{network as own_network, stands as own_stands};
use oer_hil_images_station::commands::{self as its, OfStation};
use oer_hil_images_station::random::Watched;
use oer_hil_images_station::stands as its_stands;
use oer_hil_services_access_point::CLIENTS;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::one_context::{Bell, Latest};
use oer_portable_memory_placement::{Next, Place, Right, pinned, zeroed::zeroed};

use crate::commands::Commands;
use crate::services;
use crate::settings::start::{PHY, SETTINGS};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = radio::OfProgram;
type OfJoined = Next<OfWriter>;
/// The network that the station joins, in memory the boot zeroes. Hart 1 alone reaches it, and what is said of our own below.
static JOINED: Place<OfJoined, Places<NetworkBrand, NetPort, NoServer, NEIGHBORS_OF_BOTH>> =
    Place::new(zeroed());
type OfServed = Next<OfJoined>;
/// Our own, which leases addresses.
static SERVED: Place<
    OfServed,
    Places<OursNetworkBrand, OursNetPort, Server<'static>, NEIGHBORS_OF_BOTH>,
> = Place::new(zeroed());
type OfAddress = Next<OfServed>;
/// The station's address, as its network says it.
static ADDRESS: Place<OfAddress, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
type OfLeases = Next<OfAddress>;
/// The addresses that our own leased.
static LEASES: Place<OfLeases, own_network::Table> =
    Place::new(own_network::Table::new(own_network::TERMS));
type OfItsNamed = Next<OfLeases>;
/// The network that the host named the station last.
static ITS_NAMED: Place<OfItsNamed, its::NamedNetwork<Caps>> = Place::new(None);
type OfOwnNamed = Next<OfItsNamed>;
/// And our access point.
static OWN_NAMED: Place<OfOwnNamed, ours::NamedNetwork> = Place::new(None);
type OfSpeed = Next<OfOwnNamed>;
type OfStreams = Next<OfSpeed>;
type OfLease = Next<OfStreams>;
type OfErrand = Next<OfLease>;
secondary::placed_static! {
    /// The host's questions for datagrams, to the owner of the socket in the station's network.
    static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new()), in critical_data "speed";
    /// Those for a stream, to the owner of the server's seat there.
    static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new()), in critical_data "streams";
    /// The console's question for the station's address, to the users of its network.
    static LEASE: Place<OfLease, Exchange<(), Address>> = Place::new(Exchange::new()), in critical_data "lease";
    /// What hart 1 is lent.
    static ERRAND: Place<OfErrand, MaybeUninit<Errand>> = Place::new(MaybeUninit::uninit()), in critical_data "errand";
}

/// What hart 1 is lent.
enum Errand {
    /// Make both networks and run them.
    Networks(Parts),
    /// It has them, and gives nothing back.
    Runs,
}

/// What both networks are made of, and what their users have.
struct Parts {
    joined: Joined,
    served: Served,
    /// Where their numbers begin.
    seed: u64,
    alarm: HartAlarm1,
}

/// The network that the station joins.
struct Joined {
    network: NetworkClaim<NetworkBrand>,
    memory: Right<OfJoined>,
    own: Eui48,
    port: &'static mut NetPort,
    address: Right<OfAddress>,
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    streams: Answering<'static, MoveStream, StreamMoved>,
    lease: Answering<'static, (), Address>,
}

/// Our own.
struct Served {
    network: NetworkClaim<OursNetworkBrand>,
    memory: Right<OfServed>,
    leases: Right<OfLeases>,
    own: Eui48,
    port: &'static mut OursNetPort,
}

/// The link's service, the station's and the access point's.
type Requests = Either<
    oer_hil_services_link::Request,
    Either<oer_hil_services_station::Request, oer_hil_services_access_point::Request>,
>;

oer::esp32s31::entry!(main);
secondary::second!(Second: &'static mut Errand => second, table InterruptTable);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Start the image on `chip`, whose radio has hart 0 and whose networks have hart 1.
///
/// # Errors
///
/// The step that refused.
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
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let restarts = Bell::new();
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let random_failures = Latest::new(0);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = joins::Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (level_alarm, _group) = chip.timg0_alarm.take();
    let (parts, rights) = radio::start(
        &hart,
        chip.rights,
        radio::Rows {
            data,
            data_alarm,
            wifi,
            ecc,
        },
        radio::Devices {
            radio: chip.radio,
            reference: shares.radio,
            mac_events: chip.mac_events,
            alarm: level_alarm,
            ecc: chip.ecc,
            pend_lines: chip.pend_lines,
            cycles: chip.cycles,
        },
        (
            joins::Identity {
                addresses,
                seed,
                slow_clock: joins::slow_clock_period()?,
            },
            time.clock,
        ),
        &SETTINGS,
    );
    let (writer, rights) = rights.next();
    let (joined, rights) = rights.next();
    let (served, rights) = rights.next();
    let (address, rights) = rights.next();
    let (leases, rights) = rights.next();
    let (its_named, rights) = rights.next();
    let (own_named, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (streams, rights) = rights.next();
    let (lease, rights) = rights.next();
    let (errand, _rights) = rights.next();
    let radio::Parts {
        session,
        controller,
        mut controller_ends,
        curve,
        handles,
        secrets,
        counted,
        radio,
        network,
        ours: our_network,
        net,
    } = parts;
    let Each {
        station: oer::station::Handles { station, watch },
        access_point:
            oer::access_point::Handles {
                access_point,
                network: stands,
                clients,
            },
    } = handles;
    let seed = u64::from(seed);
    let own_address = Each {
        station: addresses.station().get(),
        access_point: addresses.access_point().get(),
    };
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    let (ask_lease, lease) = LEASE.take(lease).split();
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm0);
    // The networks run there for good, so the end of the run is nobody's to wait for.
    let _running = hart1.run(ERRAND.take(errand).write(Errand::Networks(Parts {
        joined: Joined {
            network,
            memory: joined,
            own: own_address.station,
            port: net.station,
            address,
            speed,
            streams,
            lease,
        },
        served: Served {
            network: our_network,
            memory: served,
            leases,
            own: own_address.access_point,
            port: net.access_point,
        },
        seed,
        alarm,
    })));

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: joins::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
    let on_hart = hart.on_hart();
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
        Host {
            runner: Runner {
                hart,
                own,
                watchdog: chip.watchdogs.rtc,
                line: lines.line0,
                wake,
                irq: lines.irq0,
            },
            random_failures: &random_failures,
            own: own_address,
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            lease: ask_lease,
            commands: Commands {
                station: OfStation {
                    station,
                    named: ITS_NAMED.take(its_named),
                    phy: PHY,
                    clock: time.clock,
                },
                access_point: OfAccessPoint {
                    access_point,
                    named: OWN_NAMED.take(own_named),
                    clock: time.clock,
                    restarts: &restarts,
                },
                radio,
                secrets,
            },
            watches: Watches {
                station: watch,
                network: stands,
                clients,
            },
            ends: (&restarts, chip.cores),
            moves: Moves::over(
                counted,
                (ask_speed, ask_streams),
                (time.clock, || idle_of(&on_hart).map(|account| account.idle)),
            ),
        },
    ) {}
}

/// What stands of both roles.
struct Watches {
    station: StationWatch<'static>,
    network: NetworkWatch<'static>,
    clients: ClientsWatch<'static, 'static, CLIENTS>,
}

/// What the console has, and the runner of all.
struct Host<'a, C, I> {
    runner: Runner<'a>,
    /// How often the random source was refused by its own health tests.
    random_failures: &'a Latest<u32>,
    /// The address of each role.
    own: Each<Eui48, Eui48>,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    /// The end that asks for the station's address.
    lease: Asking<'static, (), Address>,
    commands: Commands<'a, Caps, C>,
    watches: Watches,
    /// What ends the program, as the host asks: the bell that says so, and the harts.
    ends: (&'a Bell, Cores),
    /// The questions of the link.
    moves: Moves<'static, Heard, RadioTells, Level, C, I>,
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock, I: Idles>(
    (session, (controller, ends), curves): (
        radio::Session,
        (radio::Controller, &mut radio::ControllerEnds),
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut impl RandomSource),
    timer: &impl Timer,
    host: Host<'_, C, I>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(ends, engines, random, timer));
    users((radio, control, curves), timer, host)
}

/// Those of the console lie here, and the executor runs all of them for good.
fn users<C: Clock, I: Idles>(
    (radio, control, curves): (
        Pin<&mut impl Future<Output = ()>>,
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
        lease,
        commands,
        watches,
        ends: (restarts, cores),
        moves,
    } = host;
    let on_hart = runner.hart.on_hart();
    let (stands, said) = (Latest::new(its_stands::NOTHING), own_stands::Said::new());
    let mut reads = (
        NothingRead,
        (
            its_stands::Reads {
                stands: &stands,
                random_failures,
                own: own.station,
                clock: &clock,
            },
            own_stands::Reads {
                said: &said,
                own: own.access_point,
                clock: &clock,
            },
        ),
    );
    let mut commands = (moves, commands);
    pinned!(its_follows = its_stands::follow(watches.station, lease, &clock, &stands));
    pinned!(own_follows = own_stands::follow(watches.network, watches.clients, &said));
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, timer).await;
            let mut lanes = oer_hil_agent::lanes::Lanes::none();
            let serves = oer_hil_agent::serve::<Requests, _, _>(
                console.stream(),
                boot,
                (last, timer),
                services::IMAGE,
                Mount {
                    writer,
                    observer: &mut reads,
                    commander: &mut commands,
                    lanes: &mut lanes,
                },
            );
            let ends = async {
                asked_to_restart(restarts, timer).await;
                restart_chip(cores)
            };
            select(serves, ends).await;
        }
    );
    runner.run((
        (Root::new(radio), (Root::new(control), Root::new(curves))),
        (
            (Root::new(its_follows), Root::new(own_follows)),
            Root::new(host),
        ),
    ))
}

/// Hart 1: both networks are made here, where their tasks run, and run for good.
fn second(hart: &mut OnHart1<'_, Second>, errand: &'static mut Errand) -> &'static mut Errand {
    if let Errand::Networks(parts) = core::mem::replace(errand, Errand::Runs) {
        let Parts {
            joined,
            served,
            seed,
            alarm,
        } = parts;
        networks(hart, (joined, served), seed, alarm);
    }
    errand
}

/// Make both and run them with their users. The echoes of our own are for its clients, and the host asks it for nothing.
fn networks(
    hart: &mut OnHart1<'_, Second>,
    (joined, served): (Joined, Served),
    seed: u64,
    alarm: HartAlarm1,
) {
    let Joined {
        network,
        memory,
        own,
        port,
        address,
        mut speed,
        streams: mut asked_streams,
        mut lease,
    } = joined;
    let interface = Interface::dhcp(own, Mtu::ETHERNET, AGE, seed);
    let Made {
        service: mut joins,
        ends: Ends { mut udp, mut tcp },
        ..
    } = behind::network(network, JOINED.take(memory), interface, seed);
    let address = joins.watch(ADDRESS.take(address));
    let Served {
        network,
        memory,
        leases,
        own,
        port: own_port,
    } = served;
    let interface = own_network::serving(own, LEASES.take(leases));
    let Made {
        service: mut serves,
        ends: of_our_own,
        ..
    } = behind::network(network, SERVED.take(memory), interface, !seed);
    let Ends {
        udp: mut own_udp,
        tcp: mut own_tcp,
    } = of_our_own;
    let (mut nothing, mut no_stream) = (Exchange::new(), Exchange::new());
    let ((_asks, mut nothing), (_asks_streams, mut no_stream)) =
        (nothing.split(), no_stream.split());
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
    {
        // Nobody stops a network: whatever ends a run, the next goes on.
        pinned!(
            joined = async {
                loop {
                    joins.run(port, &timer, &mut ()).await;
                }
            }
        );
        pinned!(
            served = async {
                loop {
                    serves.run(own_port, &timer, &mut ()).await;
                }
            }
        );
        pinned!(
            its_echoes = async {
                pinned!(datagrams = echo::datagrams(&mut udp, &mut speed, &timer, &idles));
                pinned!(streams = echo::streams(&mut tcp, &mut asked_streams, &timer, &idles));
                pinned!(addresses = echo::addresses(address, &mut lease));
                select(select(datagrams, streams), addresses).await;
            }
        );
        pinned!(
            own_echoes = async {
                pinned!(datagrams = echo::datagrams(&mut own_udp, &mut nothing, &timer, &idles));
                pinned!(streams = echo::streams(&mut own_tcp, &mut no_stream, &timer, &idles));
                select(datagrams, streams).await;
            }
        );
        let _alarm = hart.run(
            own,
            (
                (Root::new(joined), Root::new(served)),
                (Root::new(its_echoes), Root::new(own_echoes)),
            ),
        );
    }
}
