//! The transmit hot path's work per frame, as the image that loads the air
//! composes it: the real service and core with a local
//! producer of load datagrams, unpaced, to one peer, whose frames the medium
//! settles a Block Ack of 32 at a time. The service's diagnostics and the
//! producer count the work; each case bounds it per frame.
//!
//! The counts are the work's shape, not its time: what each step costs on a
//! hart the counts do not say. A host run of these cases under an
//! instruction counter weighs them (see the crate's README).

use super::*;
use core::task::Poll;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_network_core::NoTcp;
use oer_protocols_network_wire::address::Ipv4Address;

use oer_protocols_network_core::{
    BlockStorage, DatagramSize, Declined, Payload, SendRefusal, TagState, Undelivered,
};
use oer_protocols_network_runtime::{
    Diagnosis, Diagnostics, Interest, LocalEnd, Next, Offer, Produce, Producer, Work,
};
use oer_protocols_network_runtime::{Reading, TurnEnd};

/// The network geometry of a load image: one sender's sockets and buffers.
const LOAD_SIZE: usize = 1472;
const LOAD_SOCKETS: usize = 2;
const LOAD_CREDITS: usize = 32;
const LOAD_RECEIVED: usize = 8;
const LOAD_NEIGHBORS: usize = 4;
const LOAD_BLOCKS: usize = 64;
/// The settlements one Block Ack tells.
const AGGREGATE: usize = 32;
/// Frames the port holds: the image's network buffers.
const AT_THE_PORT: usize = 63;
/// The UDP payload of a load datagram, which fills one frame.
const DATAGRAM: usize = 1472;
/// The load header's length (a run and a sequence number), and its filler.
const HEADER: usize = 28;
const FILLER: u8 = 0x5a;
const LOAD_PORT: u16 = 5001;
/// How long the load runs.
const RUN: u64 = SECOND / 10;

/// What the producer was asked.
#[derive(Clone, Copy, Debug, Default)]
struct Asked {
    offers: u64,
    fills: u64,
    states: u64,
    generations: u64,
    registers: u64,
    ended: u64,
    refused: u64,
}

/// Datagrams without end, each a load header and filler, to one peer.
#[derive(Clone)]
struct Load {
    to: Remote,
    next: u64,
    asked: Rc<RefCell<Asked>>,
}

impl Produce for Load {
    type Tag = u64;

    fn generation(&self) -> u32 {
        self.asked.borrow_mut().generations += 1;
        0
    }

    fn state(&self, _tag: u64) -> TagState {
        self.asked.borrow_mut().states += 1;
        TagState::Current
    }

    fn offer(&mut self, _now: Instant) -> Result<Offer<u64>, Next> {
        self.asked.borrow_mut().offers += 1;
        let tag = self.next;
        self.next += 1;
        Ok(Offer {
            remote: self.to,
            length: DatagramSize::new(DATAGRAM).unwrap(),
            tag,
        })
    }

    fn fill(
        &mut self,
        _now: Instant,
        work: Work<u64>,
        data: &mut Payload<'_>,
    ) -> Result<(), Declined> {
        self.asked.borrow_mut().fills += 1;
        let mut header = [0; HEADER];
        header[12..20].copy_from_slice(&work.tag.to_be_bytes());
        data.put(&header).map_err(|_| Declined::Unwritable)?;
        data.put(&vec![FILLER; data.remaining()])
            .map_err(|_| Declined::Unwritable)
    }

    fn refused(&mut self, _tag: u64, _reason: SendRefusal) {
        self.asked.borrow_mut().refused += 1;
    }

    fn ended(&mut self, _work: Work<u64>, _outcome: Outcome) {
        self.asked.borrow_mut().ended += 1;
    }

    fn undelivered(&mut self, word: Undelivered) {
        panic!("every peer is there: {word:?}");
    }

    fn register(&mut self, _cx: &mut Context<'_>, _interest: Interest) -> Poll<()> {
        self.asked.borrow_mut().registers += 1;
        // Always more: the sender is unpaced.
        Poll::Ready(())
    }
}

/// Diagnostics always on, summing every turn's count.
#[derive(Clone, Default)]
struct Counted(Rc<RefCell<Diagnosis>>);

impl Diagnostics for Counted {
    fn on(&mut self) -> bool {
        true
    }

    fn clock(&mut self) -> Reading {
        Reading::new(0)
    }

    fn add(&mut self, counted: &Diagnosis) {
        self.0.borrow_mut().accumulate(counted);
    }
}

/// The frames the port took and the turns that took them.
#[derive(Clone, Copy, Debug, Default)]
struct Moved {
    accepted: u64,
    turns: u64,
    /// Passes of the service's wait, and its yields after a turn.
    waits: u64,
    ready_waits: u64,
    yields: u64,
}

struct MovedSink(Rc<RefCell<Moved>>);

impl EventSink<NetEvent> for MovedSink {
    fn event(&mut self, _: NetEvent) {}
}

impl EventSink<ServiceEvent> for MovedSink {
    fn event(&mut self, event: ServiceEvent) {
        let mut moved = self.0.borrow_mut();
        match event {
            ServiceEvent::Accepted => moved.accepted += 1,
            ServiceEvent::TurnEnded(TurnEnd { .. }) => moved.turns += 1,
            ServiceEvent::Waited { ready } => {
                moved.waits += 1;
                moved.ready_waits += u64::from(ready);
            }
            ServiceEvent::Yielded => moved.yields += 1,
            _ => {}
        }
    }
}

/// What a run of the load did.
#[derive(Debug)]
struct Account {
    moved: Moved,
    asked: Asked,
    diagnosis: Diagnosis,
    /// Frames the air carried.
    carried: u64,
}

impl Account {
    /// `count` per frame the port took, in thousandths.
    fn per_frame(&self, count: u64) -> Thousandths {
        Thousandths(count.saturating_mul(1000) / self.moved.accepted.max(1))
    }

    fn report(&self) {
        let d = &self.diagnosis;
        println!(
            "frames {} carried {} turns {} | per frame: turns {} waits {} ready {} yields {} \
             walked {} told {} materialised {} | producer per frame: offers {} fills {} \
             states {} generations {} registers {} ended {} refused {}",
            self.moved.accepted,
            self.carried,
            self.moved.turns,
            self.per_frame(self.moved.turns),
            self.per_frame(self.moved.waits),
            self.per_frame(self.moved.ready_waits),
            self.per_frame(self.moved.yields),
            self.per_frame(u64::from(d.walked)),
            self.per_frame(u64::from(d.told)),
            self.per_frame(u64::from(d.materialised)),
            self.per_frame(self.asked.offers),
            self.per_frame(self.asked.fills),
            self.per_frame(self.asked.states),
            self.per_frame(self.asked.generations),
            self.per_frame(self.asked.registers),
            self.per_frame(self.asked.ended),
            self.asked.refused,
        );
    }
}

/// A ratio in thousandths, printed with three decimals.
struct Thousandths(u64);

impl std::fmt::Display for Thousandths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:03}", self.0 / 1000, self.0 % 1000)
    }
}

/// Run the load for [`RUN`] on a medium where a frame costs
/// `each` of air, and count its work.
fn load(each: Duration) -> Account {
    with_local_network(|right| load_on(right, each))
}

fn load_on<B: Brand>(right: NetworkClaim<B>, each: Duration) -> Account {
    let mut spec = peer(1, Duration::ZERO);
    spec.overhead = each;
    let medium = Medium::new(
        Eui48::new(LOCAL),
        Ipv4Address::new(OUR_IP),
        AT_THE_PORT,
        &[spec],
    );
    medium.batch(AGGREGATE);
    let clock = clock();
    let memory = Box::leak(Box::new(BlockStorage::<LOAD_SIZE, LOAD_BLOCKS>::uninit()));
    let (pool, brand) = claim(right, memory);
    let pool = pool.plain();
    let (stop, stopping): (Stopper, _) = Box::leak(Box::new(StopLane::empty())).split();
    let asked = Rc::new(RefCell::new(Asked::default()));
    let producer = Load {
        to: Remote {
            address: spec.address,
            port: 9,
        },
        next: 0,
        asked: asked.clone(),
    };
    let end: &'static LocalEnd = Box::leak(Box::new(LocalEnd::new()));
    let counted = Counted::default();
    type Served<'n, B> = Service<
        'n,
        B,
        LOAD_SIZE,
        LOAD_SOCKETS,
        LOAD_CREDITS,
        LOAD_RECEIVED,
        LOAD_NEIGHBORS,
        Medium,
        NoTcp,
        Counted,
        Producer<'n, B, Load, LOAD_CREDITS>,
    >;
    let room: &mut RoomOf<Served<'_, B>> = Box::leak(Box::default());
    let mut service = Service::place(
        room,
        Opening {
            brand,
            pool,
            interface: interface(),
            groups: &mut [],
            tcp: NoTcp,
            memory: MemoryPolicy::KEEP,
            turn: LongestTurn::CHAIN,
            stop: stopping,
            producer: Producer::new(producer, end),
            diagnostics: counted.clone(),
            seats: (),
            names: (),
        },
    );
    service.bind_local(LOAD_PORT, Dscp::default()).unwrap();
    let moved = Rc::new(RefCell::new(Moved::default()));
    let mut sink = MovedSink(moved.clone());
    let mut port = medium.clone();
    let tasks: Vec<Task<'_>> = vec![Box::pin(async move {
        service.run(&mut port, clock, &mut sink).await;
    })];
    let stop = Cell::new(Some(stop));
    let script: Vec<(u64, Box<dyn FnOnce() + '_>)> = vec![(
        RUN,
        Box::new(|| {
            if let Some(stop) = stop.take() {
                stop.try_send(()).ok().unwrap();
            }
        }),
    )];
    run_tasks(clock, &medium, tasks, script);
    let carried = medium.carried().iter().sum();
    let work = Account {
        moved: *moved.borrow(),
        asked: *asked.borrow(),
        diagnosis: *counted.0.borrow(),
        carried,
    };
    work.report();
    work
}

/// Frames the port takes per microsecond of the medium's air: so fast that
/// the service, never the air, is what bounds the load, as on a hart it
/// saturates.
const FREE_AIR: Duration = Duration::from_micros(1);

#[test]
fn an_unpaced_load_takes_each_frame_once_and_walks_one_place_for_it() {
    let account = load(FREE_AIR);
    let frames = account.moved.accepted;
    assert!(frames > 50_000, "{account:?}");
    let d = &account.diagnosis;
    // Every frame is built whole in its slot. Each but the one request
    // that resolved the peer is the producer's, filled there once.
    assert_eq!(u64::from(d.materialised), frames, "{account:?}");
    assert_eq!(account.asked.fills + 1, frames, "{account:?}");
    // Each offer is taken: an unpaced producer is never refused.
    assert_eq!(account.asked.refused, 0, "{account:?}");
    // The ready work is found where the core's cursor stands: about one
    // place walked a frame, never a walk of every place.
    assert!(u64::from(d.walked) <= 2 * frames, "{account:?}");
}
