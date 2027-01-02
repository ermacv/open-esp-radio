//! The start on the ESP32-S31, and the one module that names the chip.
//!
//! [`start`] makes everything and places it. What stays for good then lies in the frames of the three functions
//! behind it, none of which returns: the futures of the radio in [`runs`], those of the network in [`users`], and those of
//! the console in [`consoles`], which has the executor run all of them.

use core::convert::Infallible;
use core::future::Future;
use core::pin::Pin;

use embassy_futures::select::select;
use oer::access_point::{ClientsWatch, Engines, NetworkWatch, Pair};
use oer::esp32s31::access_point::{
    self, Addresses, Heard, NetPort, NetworkBrand, Random, TellsLevel as Level,
};
#[cfg(oer_cpu_load)]
use oer::esp32s31::account::HartWindow;
use oer::esp32s31::aes::{CryptoSource, aes_engine};
use oer::esp32s31::{
    Chip, Cores, Entropy, InterruptTable, Interrupts, Last, Root, Runner, StartFault, Time, Waits,
    console, idle_of, name, restart_chip,
};
use oer::network::Eui48;
use oer::network::core::Server;
#[cfg(feature = "mdns")]
use oer::network::runtime::{ConfigurationWatch, Watch};
use oer::time::{Clock, Timer};
use oer_hil_agent::{Mount, RadioTells, Writer};
use oer_hil_echo::link::{Moves, NothingRead};
use oer_hil_echo::place::Ends;
use oer_hil_echo::radio::{self, Made, Places, ToBeFound};
use oer_hil_echo::speed::Idles;
#[cfg(oer_cpu_load)]
use oer_hil_echo::speed::{Edge, WholeHart};
use oer_hil_echo::users as echo;
use oer_hil_services_access_point::Request;
use oer_hil_services_link::{DatagramsMoved, MoveDatagrams, MoveStream, StreamMoved};
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_memory_hand_over::one_context::Bell;
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use oer_hil_images_access_point::commands::{Commands, NamedNetwork, asked_to_restart};
use oer_hil_images_access_point::network::{self, serving};
use oer_hil_images_access_point::services;
use oer_hil_images_access_point::settings::start::SETTINGS;
use oer_hil_images_access_point::stands::{Reads, Said, follow};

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
type OfNamed = Next<OfLeases>;
/// The network that the host named last.
static NAMED: Place<OfNamed, NamedNetwork> = Place::new(None);
type OfSpeed = Next<OfNamed>;
/// The host's questions for datagrams, to the owner of the network's socket.
static SPEED: Place<OfSpeed, Exchange<MoveDatagrams, DatagramsMoved>> = Place::new(Exchange::new());
type OfStreams = Next<OfSpeed>;
/// Those for a stream, to the owner of the server's seat.
static STREAMS: Place<OfStreams, Exchange<MoveStream, StreamMoved>> = Place::new(Exchange::new());
/// The network's address, as it says it.
#[cfg(feature = "mdns")]
static ADDRESS: Place<Next<OfStreams>, ConfigurationWatch> = Place::new(ConfigurationWatch::new());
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
    #[cfg(feature = "mdns")]
    let address = ADDRESS.take(rights.next().0);
    #[cfg(not(feature = "mdns"))]
    let (address, _rights) = ((), rights);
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
    let seed = u64::from(seed);
    let made = radio::network(
        network,
        NETWORK.take(memory),
        serving(addresses.access_point().get(), LEASES.take(leases)),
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
    #[cfg(oer_cpu_load)]
    let whole = {
        let mut window = HartWindow::over(hart.on_hart(), chip.cache_counters);
        WholeHart::over(time.clock, move |edge| match edge {
            Edge::Begins => {
                window.begins();
                None
            }
            Edge::Ends(us) => Some(oer_hil_echo::spent_of!(window.spent(), us)),
        })
    };
    #[cfg(not(oer_cpu_load))]
    let whole = oer_hil_echo::speed::NothingBeside;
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
            network: made,
            address,
            port: net,
            speed,
            streams,
            host: Host {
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
                moves: Moves::over(counted, (ask_speed, ask_streams), (time.clock, whole)),
            },
        },
    ) {}
}

/// Where the network says its address, for who has the device found.
#[cfg(feature = "mdns")]
type AddressPlace = &'static mut ConfigurationWatch;
#[cfg(not(feature = "mdns"))]
type AddressPlace = ();

/// What the users of the radio have.
struct Beside<'a, C, I> {
    network: Made<NetworkBrand, NetPort, Server<'static>>,
    address: AddressPlace,
    port: &'static mut NetPort,
    /// The host's questions for datagrams.
    speed: Answering<'static, MoveDatagrams, DatagramsMoved>,
    /// And those for a stream.
    streams: Answering<'static, MoveStream, StreamMoved>,
    host: Host<'a, C, I>,
}

/// What the console has, and the runner of all.
struct Host<'a, C, I> {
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
        network:
            Made {
                mut service,
                ends,
                found,
                ..
            },
        address,
        port,
        mut speed,
        streams: mut asked_streams,
        host,
    } = beside;
    let Ends { mut udp, mut tcp } = ends;
    let on_hart = host.runner.hart.on_hart();
    let idles = || idle_of(&on_hart).map(|account| account.idle);
    #[cfg(feature = "mdns")]
    let watch = service.watch(address);
    #[cfg(not(feature = "mdns"))]
    let (watch, ()) = ((), address);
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
            pinned!(found = is_found(found, watch, timer));
            select(select(datagrams, streams), found).await;
        }
    );
    consoles((radio, control, curves), (net, echoes), timer, host)
}

/// Have the device found by its name.
#[cfg(feature = "mdns")]
async fn is_found(found: ToBeFound<NetworkBrand>, address: Watch<'_>, timer: &impl Timer) {
    let oer_hil_echo::place::ToBeFound {
        socket,
        mut program,
        ..
    } = found;
    echo::found(socket, &mut program, address, timer).await;
}
/// It is not.
#[cfg(not(feature = "mdns"))]
async fn is_found(_: ToBeFound<NetworkBrand>, (): (), _: &impl Timer) {
    core::future::pending().await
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
        own,
        clock,
        mut console,
        boot,
        last,
        writer,
        access_point: (commands, standing, clients),
        ends: (restarts, cores),
        moves,
    } = host;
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
        (
            (Root::new(net), Root::new(echoes)),
            (Root::new(follows), Root::new(host)),
        ),
    ))
}
