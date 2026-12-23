//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::{convert::Infallible, pin::pin};

use oer::esp32s31::{
    Chip, Controller, Cycles, Entropy, First, InterruptTable, Interrupts, Root, StartFault,
    console, program_fault,
};
use oer::network::core::{ImageNetwork, NetworkClaim};
use oer::network::runtime::EndCause;
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_ethernet::{Carrier, Frame, Request, Work, Worked};
use oer_portable_memory_placement::{Next, Place, zeroed::zeroed};
use oer_portable_records_diagnostics::name;

use crate::channel::{Channel, Notify};
use crate::place::{self, Ends, Made, NotPlaced, Places};
use crate::port::{DEPTH, HostPort};
use crate::{echo, services};

/// The console's state: only the console's future touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
type Wire = Next<First>;
/// The wire: the host's frames to the network, and the network's back.
static WIRE: Place<Wire, Channel<Frame, Frame, DEPTH>> = Place::new(Channel::new());
type Counted = Next<Wire>;
/// What the network counted, asked by the console.
static COUNTED: Place<Counted, Channel<Work, Worked, 1>> = Place::new(Channel::new());
/// The right of which the network is.
type Network = Next<Counted>;
type Port = HostPort<Notify, Notify>;
type Memory = Next<Network>;
/// The network, in memory the boot zeroes.
static NETWORK: Place<Memory, Places<ImageNetwork<Network>, Port, Cycles>> = Place::new(zeroed());

/// What the DHCP client's transaction numbers and the first sequence numbers
/// begin from. A constant: this wire has one host, which is no stranger.
const SEED: u64 = 0x0724_0862;

oer::esp32s31::entry!(main);

fn main(chip: Chip<Controller>) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip<Controller>) -> Result<Infallible, StartFault> {
    let last = chip.last();
    let (chip, irq, mut hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let timer = chip.system_timer;
    let time = hart.start_timer(timer.counter, timer.comparators, alarm, timer.alarm1)?;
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
        HostPort::new(port),
        Cycles,
        SEED,
    )
    .map_err(|refused| match refused {
        NotPlaced::Listen => name!("network-listen"; 32),
        NotPlaced::Bind => name!("network-bind"; 32),
    })?;

    // The pads stay held by this frame, which lives as long as the program.
    let (mut console, _pads) = console::open(hart.router(), console_usb)?;
    let mut carrier = Carrier::new(services::Host(host));
    let mut asks = services::Asks(asks);

    let timer = time.timer();
    let network = pin!(async {
        // It ends by a fault of its port alone: nobody stops it. The image has nothing
        // to do without its network, so that is its own end.
        let reason = match service.run(&timer, &mut ()).await {
            EndCause::PortContract => name!("network-port-contract"; 32),
            EndCause::PortFault => name!("network-port-fault"; 32),
            EndCause::Stopped => name!("network-stopped"; 32),
        };
        program_fault(chip.cores, reason)
    });
    let users = pin!(async {
        let Ends { udp, tcp, counts } = ends;
        echo::until_the_network_ends(
            pin!(echo::datagrams(udp)),
            pin!(echo::streams(tcp)),
            pin!(echo::work(asked, counts)),
        )
        .await;
    });
    let serve = pin!(oer_hil_agent::serve::<Request, _, _>(
        &mut console,
        boot,
        &last,
        services::IMAGE,
        Mount {
            writer: WRITER.take(writer),
            observer: &mut carrier,
            commander: &mut asks,
        },
    ));
    // The future is pinned where it is made; the root holds a pointer to it,
    // and ends in `()` by its type, though `serve` never ends.
    let host = pin!(async {
        serve.await;
    });
    let lines = chip.software_interrupts;
    hart.run(
        &time,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(network), (Root::new(users), Root::new(host))),
    )
}
