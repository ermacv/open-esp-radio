//! The image's start on the ESP32-S31, and the one module that names the chip.

use core::cell::Cell;
use core::convert::Infallible;
use core::future::Future;

use oer::esp32s31::{
    Chip, Controller, Cycles, Entropy, First, InterruptTable, Interrupts, Name, Root, StartFault,
    Time, Waits, console, name, program_fault,
};
use oer::network::core::{ImageNetwork, NetworkClaim};
use oer_hil_agent::{Mount, Writer};
use oer_hil_services_ethernet::{Carrier, Cycles as Spent, Request, Work, Worked};
use oer_portable_machine_riscv::{cycle32, instret64};
use oer_portable_memory_placement::{Next, Place, pinned, zeroed::zeroed};
use oer_soc_espressif_esp32s31_hal::peripherals::cache_counters::{Bus, Buses, CacheCounters};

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

    let trial = Trial::new(chip.cache_counters);
    let trial = &trial;
    let timer = own.timer();
    pinned!(
        network = async {
            let mut idle = ();
            let mut run = core::pin::pin!(service.run(&timer, &mut idle));
            core::future::poll_fn(|cx| trial.around(|| run.as_mut().poll(cx))).await;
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
            pinned!(work = echo::work(|told| trial.told(told), asked.here(), counts));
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

/// The measuring image's: what the caches did inside the network's polls.
struct Trial {
    counters: CacheCounters,
    sums: Cell<[u64; 8]>,
}

impl Trial {
    fn new(mut counters: CacheCounters) -> Self {
        counters.start(Buses::of_present([(true, Bus::Ibus0), (true, Bus::Dbus0)]));
        Self {
            counters,
            sums: Cell::new([0; 8]),
        }
    }

    fn words(&self) -> [u32; 8] {
        let s = self.counters.snapshot();
        [
            cycle32().count(),
            instret64() as u32,
            s.ibus0.next_level_reads,
            s.ibus0.misses,
            s.ibus0.conflicts,
            s.ibus0.hits,
            s.dbus0.next_level_reads,
            s.dbus0.conflicts,
        ]
    }

    fn around<T>(&self, poll: impl FnOnce() -> T) -> T {
        let begun = self.words();
        let polled = poll();
        let ended = self.words();
        let mut sums = self.sums.get();
        for (sum, (ended, begun)) in sums.iter_mut().zip(ended.into_iter().zip(begun)) {
            *sum = sum.wrapping_add(u64::from(ended.wrapping_sub(begun)));
        }
        self.sums.set(sums);
        polled
    }

    /// `walked`: the code cache's size; `told`: its line, its ways and the L2 bypass;
    /// `materialised`: the data cache's size. The eight sums lie in the stages.
    fn told(&self, told: Worked) -> Worked {
        let g = self.counters.geometry();
        let [cycles, run, lines, missed, conflicts, hits, data, waited] = self.sums.replace([0; 8]);
        Worked {
            turns: told.turns,
            walked: g.l1_icache.size_bytes.unwrap_or(0),
            told: g.l1_icache.line_bytes.unwrap_or(0)
                | (g.l1_icache_ways << 16)
                | (u32::from(g.l2_bypassed) << 24),
            materialised: g.l1_dcache.size_bytes.unwrap_or(0),
            cycles: Spent {
                intake: cycles,
                returns: run,
                receive: lines | (hits << 32),
                publish: missed | (conflicts << 32),
                settle: data,
                waiting: waited,
            },
        }
    }
}
