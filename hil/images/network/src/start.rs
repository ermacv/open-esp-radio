//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::convert::Infallible;

use oer::esp32s31::{
    Chip, Controller, Cycles, Entropy, First, InterruptTable, Interrupts, Name, Root, StartFault,
    Time, Waits, console, name, program_fault,
};
use oer::network::core::{ImageNetwork, NetworkClaim};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_ethernet::{Carrier, Request, Work, Worked};
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};

use oer_hil_images_network::cable::Cable;
use oer_hil_images_network::channel::{Channel, Notify};
use oer_hil_images_network::place::{self, Ends, Made, NoNetwork, NotPlaced, Places, SEED};
use oer_hil_images_network::port::HostPort;
use oer_hil_images_network::{echo, services};

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
type Wire = Next<First>;
/// The wire: the host's frames to the network, and the network's back.
static WIRE: Place<Wire, Cable> = Place::new(Cable::empty());
type Counted = Next<Wire>;
/// What the network counted, asked by the console.
static COUNTED: Place<Counted, Channel<Work, Worked, 1>> = Place::new(Channel::empty());
/// The right of which the network is.
type Network = Next<Counted>;
type Port = HostPort<Notify, Notify>;
type Memory = Next<Network>;
/// The network, in memory the boot zeroes.
static NETWORK: Place<Memory, Places<ImageNetwork<Network>, Port, Cycles>> = Place::new(zeroed());

oer::esp32s31::entry!(main);

fn main(chip: Chip<Controller>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip<Controller>) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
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
    let (network, rights) = rights.next();
    let (memory, _rights) = rights.next();
    let (host, port) = WIRE.take(wire).split();
    let (asks, asked) = COUNTED.take(counted).split();
    let Made { service, ends } = place::network(
        NetworkClaim::of(network),
        NETWORK.take(memory),
        HostPort::new(port.here()),
        Cycles,
        SEED,
    )
    .map_err(|refused| reason(NoNetwork::NotPlaced(refused)))?;
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let mut carrier = Carrier::new(services::Host(host.here()));
    let mut asks = services::Asks(asks.here());

    let timer = own.timer();
    pinned!(
        network = async {
            service.run(&timer, &mut ()).await;
            program_fault(chip.cores, reason(NoNetwork::Stopped))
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
            echo::until_the_network_ends(datagrams, streams, work).await;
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
        (Root::new(network), (Root::new(users), Root::new(host))),
    )
}

/// The name of the image's end, by which the next start tells it.
const fn reason(ended: NoNetwork) -> Name<32> {
    match ended {
        NoNetwork::NotPlaced(NotPlaced::Listen) => name!("network-listen"; 32),
        NoNetwork::NotPlaced(NotPlaced::Bind) => name!("network-bind"; 32),
        NoNetwork::Stopped => name!("network-stopped"; 32),
    }
}
