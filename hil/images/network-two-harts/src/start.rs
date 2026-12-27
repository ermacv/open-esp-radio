//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::{convert::Infallible, future::poll_fn, mem::MaybeUninit};

use embassy_futures::select::select;
use oer::esp32s31::{
    Chip, Controller, Cycles, Entropy, First, InterruptTable, Interrupts, Name, Root, StartFault,
    Time, Waits, console, name, program_fault,
    secondary::{self, OnHart1},
};
use oer::network::core::{ImageNetwork, NetworkClaim};
use oer_hil_agent::{Mount, Writer};
use oer_hil_images_network::{
    cable::{self, Cable},
    channel::{Channel, Half, Notify},
    echo,
    place::{self, Ends, Made, NoNetwork, NotPlaced, Places, SEED},
    port::HostPort,
    services,
};
use oer_hil_services_ethernet::{Carrier, Request, Work, Worked};
use oer_portable_memory_hand_over::one_context::Bell;
use oer_portable_memory_placement::{Next, Place, Right, pinned, zeroed::zeroed};

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
type Wire = Next<First>;
type Counted = Next<Wire>;
type Lent = Next<Counted>;
secondary::placed_static! {
    /// The wire: the host's frames to the network, and the network's back.
    static WIRE: Place<Wire, Cable> = Place::new(Cable::empty()), in critical_data "wire";
    /// What the network counted, asked by the console.
    static COUNTED: Place<Counted, Channel<Work, Worked, 1>> = Place::new(Channel::empty()), in critical_data "counted";
    /// What hart 1 is lent.
    static ERRAND: Place<Lent, MaybeUninit<Errand>> = Place::new(MaybeUninit::uninit()), in critical_data "errand";
}
/// The right of which the network is.
type Network = Next<Lent>;
type Port = HostPort<Notify, Notify>;
type Memory = Next<Network>;
/// The network, in memory the boot zeroes. Hart 1 alone reaches it.
static NETWORK: Place<Memory, Places<ImageNetwork<Network>, Port, Cycles>> = Place::new(zeroed());

/// What hart 1 is lent, and gives back.
enum Errand {
    /// Run the network.
    Network(Parts),
    /// It ended, by this reason.
    Ended(NoNetwork),
}

/// What the network is made of.
struct Parts {
    wire: cable::Half,
    asked: Half<Worked, Work, 1>,
    network: Right<Network>,
    memory: Right<Memory>,
    alarm: secondary::HartAlarm1,
}

oer::esp32s31::entry!(main);
secondary::second!(Second: &'static mut Errand => second, table InterruptTable);

fn main(chip: Chip<Controller>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip<Controller>) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart, hart1) = chip.adopt_both::<Second>(InterruptTable)?;
    let Interrupts {
        alarm,
        alarm1,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let boot = oer_hil_agent::boot_identity(&mut Entropy::new(chip.entropy, chip.cycles))?;

    let (writer, rights) = chip.rights.next();
    let (wire, rights) = rights.next();
    let (counted, rights) = rights.next();
    let (lent, rights) = rights.next();
    let (network, rights) = rights.next();
    let (memory, _rights) = rights.next();
    let (host, wire) = WIRE.take(wire).split();
    let (asks, asked) = COUNTED.take(counted).split();
    let errand = ERRAND.take(lent).write(Errand::Network(Parts {
        wire,
        asked,
        network,
        memory,
        alarm: hart1.alarm(time.clock, alarm1, time.alarm0),
    }));
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let mut carrier = Carrier::new(services::Host(host.here()));
    let mut asks = services::Asks(asks.here());

    let running = hart1.run(errand);
    pinned!(
        network = async {
            // The image has nothing to do without its network, so that is its own end.
            if let (_hart1, Errand::Ended(reason)) = running.ended().await {
                program_fault(chip.cores, named(*reason))
            }
        }
    );
    let console_timer = own.timer();
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    pinned!(
        host = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            oer_hil_agent::serve::<Request, _, _>(
                console.stream(),
                boot,
                &last,
                services::IMAGE,
                Mount {
                    writer: WRITER.take(writer),
                    observer: &mut carrier,
                    commander: &mut asks,
                    lanes: &mut oer_hil_agent::lanes::Lanes::none(),
                },
            )
            .await;
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(network), Root::new(host)),
    )
}

/// Hart 1: the network is made here, where its task runs, and runs until it ends.
fn second(hart: &mut OnHart1<'_, Second>, errand: &'static mut Errand) -> &'static mut Errand {
    // The parts go to the network for good, and its end takes their place.
    let ended = Errand::Ended(NoNetwork::Stopped);
    match core::mem::replace(errand, ended) {
        Errand::Network(parts) => *errand = Errand::Ended(network(hart, parts)),
        Errand::Ended(reason) => *errand = Errand::Ended(reason),
    }
    errand
}

/// Make the network of `parts` and run it with its users: why it ended.
fn network(hart: &mut OnHart1<'_, Second>, parts: Parts) -> NoNetwork {
    let Parts {
        wire,
        asked,
        network,
        memory,
        alarm,
    } = parts;
    let made = place::network(
        NetworkClaim::of(network),
        NETWORK.take(memory),
        HostPort::new(wire.here()),
        Cycles,
        SEED,
    );
    let Made { service, ends } = match made {
        Ok(made) => made,
        Err(refused) => return NoNetwork::NotPlaced(refused),
    };
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let ended = Bell::new();
    {
        pinned!(
            network = async {
                service.run(&timer, &mut ()).await;
                ended.ring();
            }
        );
        pinned!(
            users = async {
                let Ends {
                    mut udp,
                    mut tcp,
                    counts,
                } = ends;
                pinned!(datagrams = echo::datagrams(&mut udp));
                pinned!(streams = echo::streams(&mut tcp));
                pinned!(work = echo::work(asked.here(), counts));
                pinned!(users = echo::until_the_network_ends(datagrams, streams, work));
                // The sockets do not end with a service that nobody retires.
                select(users, poll_fn(|cx| ended.poll(cx))).await;
            }
        );
        let _alarm = hart.run(own, (Root::new(network), Root::new(users)));
    }
    NoNetwork::Stopped
}

/// The name of the image's end, by which the next start tells it.
const fn named(ended: NoNetwork) -> Name<32> {
    match ended {
        NoNetwork::NotPlaced(NotPlaced::Listen) => name!("network-listen"; 32),
        NoNetwork::NotPlaced(NotPlaced::Bind) => name!("network-bind"; 32),
        NoNetwork::Stopped => name!("network-stopped"; 32),
    }
}
