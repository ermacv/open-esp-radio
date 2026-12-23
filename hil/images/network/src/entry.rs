// The network's boot: the console and the wire's end in the application, the
// network and its echoes in the group.

use core::pin::pin;

use oer::network::core::{ImageNetwork, NetworkClaim};
use oer::{
    AppNotify, Boot, Channel, Console, Cycles, Error, GroupBoot, GroupNotify, GroupPeripherals,
    GroupStarted, Peripherals, ProgramRight, Started,
};
use oer_hil_agent::{Mount, Records, Writer};
use oer_hil_services_ethernet::{Carrier, Frame, Request, Work, Worked};
use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_portable_time_embassy::EmbassyClock;
use static_cell::ConstStaticCell;

use place::{Ends, Made, Places};
use port::{DEPTH, HostPort};

/// The console's state: only the console's task touches it.
static WRITER: ConstStaticCell<Writer> = ConstStaticCell::new(Writer::new());
/// The wire: the host's frames to the network, and the network's back.
static WIRE: Channel<Frame, Frame, DEPTH> = Channel::new();
/// What the network counted, asked by the console.
static COUNTED: Channel<Work, Worked, 1> = Channel::new();

type Port = HostPort<GroupNotify, AppNotify>;
/// The network, in memory the boot zeroes.
static PLACE: ZeroedStatic<Places<ImageNetwork<ProgramRight>, Port, Cycles>> = ZeroedStatic::new();

/// What the DHCP client's transaction numbers and the first sequence numbers
/// begin from. A constant: this wire has one host, which is no stranger.
const SEED: u64 = 0x0724_0862;

oer::entry!(boot, group = group);

fn boot(p: Peripherals, mut boot: Boot) -> Result<impl Started, Error> {
    let mut console = Console::open(p.console, &mut boot)?;
    let evidence = boot.evidence();
    let records = Records {
        reset_cause: evidence.reset_cause,
        previous_panic: evidence.previous_panic,
        previous_exception: evidence
            .previous_exception
            .map(|record| (record.trap, record.observed)),
    };
    let writer = WRITER.try_take().ok_or(Error::Storage)?;
    let wire = WIRE.application(&mut boot)?;
    let counted = COUNTED.application(&mut boot)?;
    Ok(boot.run(move || async move {
        let mut carrier = Carrier::new(services::Host(wire));
        let mut asks = services::Asks(counted);
        // Pinned where it is made: a future awaited by value is moved.
        pin!(oer_hil_agent::serve::<Request, _, _>(
            &mut console,
            oer::boot_id(),
            &records,
            services::IMAGE,
            Mount {
                writer,
                observer: &mut carrier,
                commander: &mut asks,
            },
        ))
        .await
    }))
}

fn group(p: GroupPeripherals, mut boot: GroupBoot) -> Result<impl GroupStarted, Error> {
    let port = HostPort::new(WIRE.group(&mut boot)?);
    let counted = COUNTED.group(&mut boot)?;
    let place = PLACE.try_take().ok_or(Error::Storage)?;
    let (right, _rights) = p.rights.next();
    let right = NetworkClaim::of(right);
    let Made { service, ends } =
        place::network(right, place, port, p.cycles, SEED).map_err(|_| Error::Network)?;
    let Ends {
        udp, tcp, counts, ..
    } = ends;
    Ok(boot
        .network(move || async move {
            // It ends by a fault of its port alone: nobody stops it.
            let _cause = service.run(&EmbassyClock, &mut ()).await;
            Err(Error::Network)
        })
        .run(move || async move {
            echo::until_the_network_ends(
                pin!(echo::datagrams(udp)),
                pin!(echo::streams(tcp)),
                pin!(echo::work(counted, counts)),
            )
            .await;
            Err(Error::Network)
        }))
}
