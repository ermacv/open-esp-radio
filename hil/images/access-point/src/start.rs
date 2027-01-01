//! The start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything and places it. What stays for good then lies in the frames of the two functions
//! behind it, neither of which returns: the futures of the radio in [`runs`], those of its users in
//! [`users`], which has the executor run all of them.

use core::convert::Infallible;
use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::access_point::{ArbiterPolicy, EdcaParameterSet, Engines, Pair, SupportedEdca};
use oer::esp32s31::access_point::{
    self, Addresses, Heard, NetPort, NetworkBrand, Random, RfPolicy, Settings, TellsLevel as Level,
};
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::{
    Chip, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name,
};
use oer::network::Eui48;
use oer::network::core::Server;
use oer::time::{Clock, Duration, Timer};
use oer_hil_agent::{Mount, Writer};
use oer_hil_echo::link::{Moves, NothingRead};
use oer_hil_echo::place::Ends;
use oer_hil_echo::radio::{self, COPIES, Made, Places};
use oer_hil_echo::speed::NothingBeside;
use oer_hil_echo::users as echo;
use oer_hil_services_access_point::Request;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use oer_hil_images_access_point::commands::Commands;
use oer_hil_images_access_point::network::{self, serving};
use oer_hil_images_access_point::stands::{AsksClients, AsksStanding, Reads, Said, Table, follow};
use oer_hil_images_access_point::{services, settings};

/// The numbers of the radio's composition, none of them tuned.
static SETTINGS: Settings = Settings {
    serving: match access_point::serving(&settings::DOMAIN, settings::CHANNEL, None) {
        Ok(serving) => serving,
        Err(_) => panic!("the domain or the chip refuses the channel"),
    },
    rf: RfPolicy::vendor(Duration::from_secs(1)),
    failing: &settings::FAILING,
    retry: &settings::RETRY,
    arbiter: match ArbiterPolicy::DEFAULT.beside(settings::BEACONS) {
        Ok(policy) => policy,
        Err(_) => panic!("the times fit together"),
    },
    edca: match SupportedEdca::new(EdcaParameterSet::WMM_DEFAULT) {
        Some(edca) => edca,
        None => panic!("the chip contends by them"),
    },
    policy: settings::CLIENTS,
};

const _: () = {
    if COPIES != access_point::COPIES {
        panic!("the pool has a block for each place that the data's level copies into");
    }
};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = access_point::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort, Server<'static>>> =
    Place::new(zeroed());
type OfLeases = Next<OfMemory>;
/// The addresses that it leased.
static LEASES: Place<OfLeases, network::Table> = Place::new(network::Table::new(network::TERMS));
type OfClients = Next<OfLeases>;
/// Who is on it, in the place that the application lends.
static CLIENTS: Place<OfClients, Table> = Place::new(Table::nobody());
type OfSpeed = Next<OfClients>;
/// The host's questions for datagrams, to the owner of the network's socket.
static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new());
type OfStreams = Next<OfSpeed>;
/// Those for a stream, to the owner of the server's seat.
static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new());
/// The link's service and the access point's.
type Requests = oer_hil_agent::Either<oer_hil_services_link::Request, Request>;

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Start the image on `chip`, whose radio and network share hart 0.
///
/// # Errors
///
/// The step that refused.
fn start(chip: Chip) -> Result<Infallible, StartFault> {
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
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = oer_hil_agent::boot_identity(&mut entropy)?;
    let seed = entropy.random().map_err(|_| name!("entropy"; 32))?;
    let addresses = Addresses::read(chip.efuse).map_err(|_| name!("address"; 32))?;
    let (_clocks, shares) = chip.clocks.running();
    let (level_alarm, _group) = chip.timg0_alarm.take();
    let (parts, rights) = access_point::start(
        &hart,
        chip.rights,
        access_point::Rows {
            data,
            data_alarm,
            wifi,
            ecc,
        },
        access_point::Devices {
            radio: chip.radio,
            reference: shares.radio,
            mac_events: chip.mac_events,
            alarm: level_alarm,
            ecc: chip.ecc,
            pend_lines: chip.pend_lines,
            cycles: chip.cycles,
        },
        (
            access_point::Identity {
                addresses,
                seed,
                slow_clock: access_point::slow_clock_period()?,
            },
            time.clock,
        ),
        &SETTINGS,
    );
    let (writer, rights) = rights.next();
    let (memory, rights) = rights.next();
    let (leases, rights) = rights.next();
    let (clients, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (streams, _rights) = rights.next();
    let access_point::Parts {
        session,
        controller,
        mut controller_ends,
        curve,
        asks,
        secrets,
        counted,
        network,
        net,
    } = parts;
    let seed = u64::from(seed);
    let made = radio::network(
        network,
        NETWORK.take(memory),
        serving(addresses.access_point.get(), LEASES.take(leases)),
        seed,
    );

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: access_point::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    match runs(
        (session, (controller, &mut controller_ends), curves),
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
            own: addresses.access_point.get(),
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            network: made,
            clients: CLIENTS.take(clients),
            port: net,
            speed,
            streams,
            access_point: Commands::over(asks, secrets, time.clock),
            moves: Moves::over(
                counted,
                (ask_speed, ask_streams),
                (time.clock, NothingBeside),
            ),
        },
    ) {}
}

/// What the users of the radio have.
struct Beside<'a, C> {
    runner: Runner<'a>,
    /// The access point's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    network: Made<NetworkBrand, NetPort, Server<'static>>,
    /// The place of the table of its clients.
    clients: &'static mut Table,
    port: &'static mut NetPort,
    /// The host's questions for datagrams.
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    /// And those for a stream.
    streams: Answering<'static, MoveStream, StreamMoved>,
    /// The host's commands, where the network stands and who is on it.
    access_point: (Commands<C>, AsksStanding, AsksClients),
    /// Their questions of the link.
    moves: Moves<'static, Heard, Level, C, NothingBeside>,
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock>(
    (session, (controller, ends), curves): (
        access_point::Session,
        (access_point::Controller, &mut access_point::ControllerEnds),
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut Random),
    timer: &impl Timer,
    beside: Beside<'_, C>,
) -> Infallible {
    pinned!(radio = session.run(timer));
    pinned!(control = controller.run(ends, engines, random, timer));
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
        network: Made { mut service, ends },
        clients,
        port,
        mut speed,
        streams: mut asked_streams,
        access_point: (commands, standing, asks_clients),
        moves,
    } = beside;
    let Ends { mut udp, mut tcp } = ends;
    let on_hart = runner.hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
    let said = Said::new();
    let reads = Reads {
        said: &said,
        own,
        clock: &clock,
    };
    let (mut reads, mut commands) = ((NothingRead, reads), (moves, commands));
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
            select(datagrams, streams).await;
        }
    );
    pinned!(follows = follow(standing, asks_clients, clients, &said));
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
        (
            (Root::new(net), Root::new(echoes)),
            (Root::new(follows), Root::new(host)),
        ),
    ))
}
