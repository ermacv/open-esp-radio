//! The image's start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything and places it. What stays for good then lies in the frames of the two functions
//! behind it, neither of which returns: the futures of the radio in [`runs`], those of the console in
//! [`users`], which has the executor of hart 0 run all of them. Hart 1 has the network ([`network`]), made there.

use core::convert::Infallible;
use core::future::Future;
use core::mem::MaybeUninit;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::access_point::{ClientsWatch, Engines, NetworkWatch, Pair};
use oer::esp32s31::access_point::{
    self, Addresses, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::{
    Chip, Cores, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name, restart_chip,
    secondary::{self, OnHart1},
};
use oer::network::Eui48;
use oer::network::core::{NetworkClaim, Server};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, RadioTells, Writer};
use oer_hil_echo::link::{Moves, NothingRead};
use oer_hil_echo::place::Ends;
use oer_hil_echo::radio::{self, Made, Places};
use oer_hil_echo::speed::Idles;
use oer_hil_echo::users as echo;
use oer_hil_services_access_point::Request;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_memory_hand_over::one_context::Bell;
use oer_portable_memory_placement::{Next, Place, Right, pinned, zeroed::zeroed};

use oer_hil_images_access_point::commands::{Commands, NamedNetwork, asked_to_restart};
use oer_hil_images_access_point::network::{self as own_network, serving};
use oer_hil_images_access_point::services;
use oer_hil_images_access_point::settings::start::SETTINGS;
use oer_hil_images_access_point::stands::{Reads, Said, follow};

/// The console's state: only the console's future touches it.
static WRITER: Place<OfWriter, Writer> = Place::new(Writer::new());
type OfWriter = access_point::OfProgram;
type OfMemory = Next<OfWriter>;
/// The network, in memory the boot zeroes. Hart 1 alone reaches it.
static NETWORK: Place<OfMemory, Places<NetworkBrand, NetPort, Server<'static>>> =
    Place::new(zeroed());
type OfLeases = Next<OfMemory>;
/// The addresses that it leased, which hart 1 alone reaches too.
static LEASES: Place<OfLeases, own_network::Table> =
    Place::new(own_network::Table::new(own_network::TERMS));
type OfNamed = Next<OfLeases>;
/// The network that the host named last.
static NAMED: Place<OfNamed, NamedNetwork> = Place::new(None);
type OfSpeed = Next<OfNamed>;
type OfStreams = Next<OfSpeed>;
type OfErrand = Next<OfStreams>;
secondary::placed_static! {
    /// The host's questions for datagrams, to the owner of the network's socket.
    static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new()), in critical_data "speed";
    /// Those for a stream, to the owner of the server's seat.
    static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new()), in critical_data "streams";
    /// What hart 1 is lent.
    static ERRAND: Place<OfErrand, MaybeUninit<Errand>> = Place::new(MaybeUninit::uninit()), in critical_data "errand";
}

/// What hart 1 is lent.
enum Errand {
    /// Make the network and run it.
    Network(Parts),
    /// It has the network, and gives nothing back.
    Runs,
}

/// What the network is made of, and what its users have.
struct Parts {
    network: NetworkClaim<NetworkBrand>,
    memory: Right<OfMemory>,
    leases: Right<OfLeases>,
    /// The access point's address, and where its numbers begin.
    own: (Eui48, u64),
    port: &'static mut NetPort,
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    streams: Answering<'static, MoveStream, StreamMoved>,
    alarm: secondary::HartAlarm1,
}

/// The link's service and the access point's.
type Requests = oer_hil_agent::Either<oer_hil_services_link::Request, Request>;

oer::esp32s31::entry!(main);
secondary::second!(Second: &'static mut Errand => second, table InterruptTable);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

/// Start the image on `chip`, whose radio has hart 0 and whose network hart 1.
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
    let (named, rights) = rights.next();
    let (speed, rights) = rights.next();
    let (streams, rights) = rights.next();
    let (errand, _rights) = rights.next();
    let access_point::Parts {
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
    } = parts;
    let (ask_speed, speed) = SPEED.take(speed).split();
    let (ask_streams, streams) = STREAMS.take(streams).split();
    let alarm = hart1.alarm(time.clock, alarm1, time.alarm0);
    // The network runs there for good, so the end of the run is nobody's to wait for.
    let _running = hart1.run(ERRAND.take(errand).write(Errand::Network(Parts {
        network,
        memory,
        leases,
        own: (addresses.access_point().get(), u64::from(seed)),
        port: net,
        speed,
        streams,
        alarm,
    })));

    let mut clocks = chip.crypto_clocks.sharing(shares.crypto);
    let mut clocks = clocks.on(CryptoSource::Reference240);
    let clocks = clocks.lend();
    let (mut blocks, mut hashes) = (chip.aes.into_polled(), chip.sha.into_polled());
    let mut engines = Pair {
        aes: aes_engine(&mut blocks, clocks.aes, chip.cycles),
        hash: access_point::sha_engine(&mut hashes, clocks.sha, chip.cycles),
    };
    let on_hart = hart.on_hart();
    let console = console::device(&hart, chip.console, console_usb, shares.console);
    let (timer, curve_timer) = (own.timer(), own.timer());
    let lines = chip.software_interrupts;
    pinned!(curves = curve.run(clocks.ecc, curve_timer));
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
            own: addresses.access_point().get(),
            clock: time.clock,
            console,
            boot,
            last: &last,
            writer: WRITER.take(writer),
            access_point: Commands::over(
                (handles, radio),
                (secrets, NAMED.take(named)),
                time.clock,
                &restarts,
            ),
            ends: (&restarts, chip.cores),
            moves: Moves::over(
                counted,
                (ask_speed, ask_streams),
                (time.clock, || idle_of(&on_hart).map(|account| account.idle)),
            ),
        },
    ) {}
}

/// What the console has.
struct Beside<'a, C, I> {
    runner: Runner<'a>,
    /// The access point's address.
    own: Eui48,
    clock: C,
    console: console::ConsoleDevice,
    boot: u64,
    last: &'a Last,
    writer: &'static mut Writer,
    /// The host's commands, where the network stands and who is on it.
    access_point: (
        Commands<'a, C>,
        NetworkWatch<'static>,
        ClientsWatch<'static, 'static, { access_point::CLIENTS }>,
    ),
    /// What ends the program, as the host asks: the bell that says so, and the harts.
    ends: (&'a Bell, Cores),
    /// Their questions of the link.
    moves: Moves<'static, Heard, RadioTells, Level, C, I>,
}

/// The radio's futures lie here, and none of them ends.
fn runs<C: Clock, I: Idles>(
    (session, (controller, ends), curves): (
        access_point::Session,
        (access_point::Controller, &mut access_point::ControllerEnds),
        Pin<&mut impl Future<Output = ()>>,
    ),
    (engines, random): (&mut impl Engines, &mut Random),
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
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        access_point: (commands, standing, clients),
        ends: (restarts, cores),
        moves,
    } = beside;
    let on_hart = runner.hart.on_hart();
    let said = Said::new();
    let reads = Reads {
        said: &said,
        own,
        clock: &clock,
    };
    let (mut reads, mut commands) = ((NothingRead, reads), (moves, commands));
    pinned!(follows = follow(standing, clients, &said));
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
        leases,
        own: (own, seed),
        port,
        mut speed,
        streams: mut asked_streams,
        alarm,
    } = parts;
    let interface = serving(own, LEASES.take(leases));
    let Made {
        mut service, ends, ..
    } = radio::network(network, NETWORK.take(memory), interface, seed);
    let Ends { mut udp, mut tcp } = ends;
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let on_hart = hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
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
                select(datagrams, streams).await;
            }
        );
        let _alarm = hart.run(own, (Root::new(net), Root::new(echoes)));
    }
}
