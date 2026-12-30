//! The server and many clients over an air that loses, repeats and reorders:
//! this core's own client, and one that sends what no careful client would.
//!
//! The witness is not the server's table. It counts a client as an
//! address's holder from the ACK the client received to the end of its lease
//! by the client's own clock, which runs fast or slow; and after every step
//! no address may have two.

use super::*;
use crate::DhcpState;

/// One step of the simulated time.
const STEP: u32 = 250;
/// The longest a message is on its way.
const LATE: u32 = 3000;

/// SplitMix64.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u32) -> u32 {
        (self.next() % u64::from(bound)) as u32
    }

    fn one_in(&mut self, times: u32) -> bool {
        self.below(times) == 0
    }
}

/// How the air treats a frame.
#[derive(Clone, Copy)]
enum Air {
    Clear,
    /// One in five lost, one in eight repeated, one in three late.
    Bad,
}

/// Frames on their way, each due at its time.
struct Way {
    air: Air,
    frames: Vec<(u32, Vec<u8>)>,
}

impl Way {
    fn new(air: Air) -> Self {
        Self {
            air,
            frames: vec![],
        }
    }

    fn put(&mut self, now: u32, random: &mut Random, frame: &[u8]) {
        let copies = match self.air {
            Air::Clear => 1,
            Air::Bad if random.one_in(5) => 0,
            Air::Bad if random.one_in(8) => 2,
            Air::Bad => 1,
        };
        for _ in 0..copies {
            let late = match self.air {
                Air::Bad if random.one_in(3) => random.below(LATE),
                Air::Clear | Air::Bad => 0,
            };
            self.frames.push((now + late, frame.to_vec()));
        }
    }

    fn due(&mut self, now: u32) -> Vec<Vec<u8>> {
        let (due, later) = core::mem::take(&mut self.frames)
            .into_iter()
            .partition::<Vec<_>, _>(|(at, _)| *at <= now);
        self.frames = later;
        due.into_iter().map(|(_, frame)| frame).collect()
    }
}

/// A clock that started elsewhere and runs `drift` parts in a thousand fast.
#[derive(Clone, Copy)]
struct Clock {
    start: u32,
    drift: i32,
}

impl Clock {
    fn at(self, now: u32) -> u32 {
        let run = i64::from(now) * (1000 + i64::from(self.drift)) / 1000;
        self.start + u32::try_from(run).unwrap()
    }
}

/// A client on the air.
trait Client {
    fn hardware(&self) -> [u8; 6];
    /// Take `frames` at `now` and give what goes out.
    fn step(&mut self, now: u32, random: &mut Random, frames: &[Vec<u8>]) -> Vec<Vec<u8>>;
    /// The address it holds by its own clock.
    fn holds(&self, now: u32) -> Option<[u8; 4]>;
    /// Its radio joins anew: it asks to keep what it holds.
    fn rejoins(&mut self);
    /// Whether an ACK stands behind its address since it last joined.
    fn confirmed(&self) -> bool;
}

/// This core's own client, on a station that leaves, comes back and loses
/// power at random.
struct Own<'n, B> {
    stack: Option<Stack<'n, B>>,
    hardware: [u8; 6],
    clock: Clock,
    epoch: u64,
    up: bool,
    /// Steps between its station's turns of life, on average.
    restless: Option<u32>,
}

impl<'n, B: Brand + 'n> Own<'n, B> {
    fn new(right: NetworkClaim<B>, number: u8, clock: Clock, restless: Option<u32>) -> Self {
        let hardware = [2, 0, 0, 0, 1, number];
        let (pool, brand) = claimed(right);
        Self {
            stack: Some(NetworkOwner::new(
                brand,
                Self::interface(hardware, 1),
                pool,
                Port::default(),
            )),
            hardware,
            clock,
            epoch: 1,
            up: true,
            restless,
        }
    }

    fn interface(hardware: [u8; 6], epoch: u64) -> Interface {
        let seed = u64::from(hardware[5]) << 32 | epoch;
        Interface::dhcp(Eui48::new(hardware), Mtu::ETHERNET, AGE, seed)
    }

    /// Power off and on: what it leased is forgotten, and used no more.
    fn restarts(&mut self) {
        self.epoch += 1;
        self.stack.as_mut().unwrap().again();
        self.up = true;
    }
}

impl<'n, B: Brand + 'n> Client for Own<'n, B> {
    fn hardware(&self) -> [u8; 6] {
        self.hardware
    }

    fn step(&mut self, now: u32, random: &mut Random, frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
        if let Some(steps) = self.restless
            && random.one_in(steps)
        {
            match random.below(4) {
                0 => self.restarts(),
                _ if self.up => self.up = false,
                _ => self.rejoins(),
            }
        }
        let local = at(self.clock.at(now));
        let stack = self.stack.as_mut().unwrap();
        stack.port_mut().up = self.up.then_some(self.epoch);
        stack.observe_link(local);
        if self.up {
            for frame in frames {
                stack.input(local, frame, &mut ());
            }
        }
        stack.tick(local, &mut ());
        let mut passes = Passes::default();
        while let Some(demand) = stack.poll_demand(local) {
            passes.one();
            stack
                .transmit(local, demand.grant(), unproduced, |_| true, &())
                .unwrap();
        }
        core::mem::take(&mut stack.port_mut().sent)
    }

    fn holds(&self, now: u32) -> Option<[u8; 4]> {
        let lease = self.stack.as_ref()?.configuration().lease()?;
        (at(self.clock.at(now)) < lease.expires).then(|| lease.ipv4.address().octets())
    }

    fn rejoins(&mut self) {
        self.epoch += 1;
        self.up = true;
    }

    fn confirmed(&self) -> bool {
        matches!(
            self.stack.as_ref().unwrap().configuration().address,
            crate::AddressState::Dhcp(
                DhcpState::Bound(_) | DhcpState::Renewing(_) | DhcpState::Rebinding(_)
            )
        )
    }
}

/// A client that sends whatever it likes in its own name, often what no state
/// of RFC 2131 would, and believes the ACK of its last message.
struct Wild {
    number: u8,
    clock: Clock,
    xid: u32,
    /// When it sent the message of `xid`, by its clock.
    asked: u32,
    /// Its address and when its lease ends, by its clock.
    lease: Option<([u8; 4], u32)>,
    /// It says nothing before this: a later message must not overtake its
    /// RELEASE, which the order of one link keeps.
    silent: u32,
    offered: Option<[u8; 4]>,
}

impl Wild {
    fn new(number: u8, clock: Clock) -> Self {
        Self {
            number,
            clock,
            xid: u32::from(number) << 24,
            asked: 0,
            lease: None,
            silent: 0,
            offered: None,
        }
    }

    fn says(&mut self, local: u32, message: Ask) -> Vec<u8> {
        self.xid += 1;
        self.asked = local;
        Ask {
            xid: self.xid,
            ..message
        }
        .with(OptionCode::CLIENT_IDENTIFIER, &[0, 0xAA, self.number])
        .frame()
    }

    fn hears(&mut self, told: &Told) -> Option<Vec<u8>> {
        if told.message().fixed.xid != self.xid || told.message().fixed.chaddr[5] != self.number {
            return None;
        }
        match told.kind() {
            MessageType::Offer => self.offered = Some(told.address()),
            MessageType::Ack => {
                self.lease = Some((told.address(), self.asked + told.lease().unwrap() * 1000));
            }
            MessageType::Nak => self.lease = None,
            other => panic!("{other:?} from a server"),
        }
        None
    }
}

impl Client for Wild {
    fn hardware(&self) -> [u8; 6] {
        [2, 0, 0, 0, 2, self.number]
    }

    fn step(&mut self, now: u32, random: &mut Random, frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
        for told in frames.iter().filter_map(|frame| Told::parse(frame)) {
            let _nothing = self.hears(&told);
        }
        let local = self.clock.at(now);
        if now < self.silent || !random.one_in(12) {
            return vec![];
        }
        let hardware = self.hardware();
        let any = leased(random.below(6) as u8);
        let own = self.lease.map_or(any, |(address, _)| address);
        let message = match random.below(12) {
            0..=2 => Ask::discover(hardware),
            3..=5 => Ask::select(hardware, self.offered.take().unwrap_or(any)),
            6 => Ask::renew(hardware, own),
            7 => Ask::rebind(hardware, own),
            8 => Ask::verify(hardware, own),
            9 => Ask::renew(hardware, any),
            10 => {
                self.silent = now + 2 * LATE;
                self.lease = None;
                Ask::release(hardware, own)
            }
            _ => {
                self.silent = now + 2 * LATE;
                self.lease = None;
                Ask::decline(hardware, own)
            }
        };
        vec![self.says(local, message)]
    }

    fn holds(&self, now: u32) -> Option<[u8; 4]> {
        self.lease
            .filter(|(_, until)| self.clock.at(now) < *until)
            .map(|(address, _)| address)
    }

    fn rejoins(&mut self) {}

    fn confirmed(&self) -> bool {
        self.lease.is_some()
    }
}

/// What a run saw, so that a quiet one is no proof.
#[derive(Debug, Default)]
struct Seen {
    /// Times an address went from one holder to another.
    passed: u32,
    /// Steps in which each client held an address, together.
    held: u32,
    last: std::collections::BTreeMap<[u8; 4], [u8; 6]>,
}

impl Seen {
    fn look(&mut self, now: u32, clients: &[Box<dyn Client + '_>]) {
        let mut holders = std::collections::BTreeMap::new();
        for client in clients {
            let Some(address) = client.holds(now) else {
                continue;
            };
            self.held += 1;
            let before = holders.insert(address, client.hardware());
            assert_eq!(
                before,
                None,
                "at {now} ms {address:?} is held by {:?} too",
                client.hardware()
            );
        }
        for (address, holder) in holders {
            if self
                .last
                .insert(address, holder)
                .is_some_and(|last| last != holder)
            {
                self.passed += 1;
            }
        }
    }
}

/// The air between a server and its clients.
struct Net {
    now: u32,
    random: Random,
    up: Way,
    down: Way,
    /// Unknown clients' DISCOVERs a step, one in this many.
    flood: Option<u32>,
    seen: Seen,
    events: Vec<ServerEvent>,
}

impl Net {
    fn new(air: Air, seed: u64) -> Self {
        Self {
            now: 0,
            random: Random(seed),
            up: Way::new(air),
            down: Way::new(air),
            flood: None,
            seen: Seen::default(),
            events: vec![],
        }
    }

    /// Run `steps` of time, looking after each.
    fn run<B>(
        &mut self,
        access: &mut Access<'_, B>,
        clients: &mut [Box<dyn Client + '_>],
        steps: u32,
    ) {
        for _ in 0..steps {
            self.now += STEP;
            if let Some(times) = self.flood
                && self.random.one_in(times)
            {
                let name = self.random.next().to_be_bytes();
                let unknown =
                    Ask::discover([2, 9, 9, 9, 9, 9]).with(OptionCode::CLIENT_IDENTIFIER, &name);
                self.up.put(self.now, &mut self.random, &unknown.frame());
            }
            let down = self.down.due(self.now);
            for client in &mut *clients {
                let to = Eui48::new(client.hardware());
                let heard: Vec<_> = down
                    .iter()
                    .filter(|frame| {
                        let to_whom = EthernetHeader::parse(frame).unwrap().0.destination;
                        to_whom == to || to_whom == Eui48::BROADCAST
                    })
                    .cloned()
                    .collect();
                for frame in client.step(self.now, &mut self.random, &heard) {
                    self.up.put(self.now, &mut self.random, &frame);
                }
            }
            let mut events = Dropped::default();
            for frame in self.up.due(self.now) {
                access.input(at(self.now), &frame, &mut events);
            }
            self.events
                .extend(events.0.into_iter().filter_map(|event| match event {
                    NetEvent::Leasing(event) => Some(event),
                    _ => None,
                }));
            access.tick(at(self.now), &mut ());
            for frame in sent(access, at(self.now)) {
                self.down.put(self.now, &mut self.random, &frame);
            }
            self.seen.look(self.now, clients);
        }
    }
}

type Clients<'a> = Vec<Box<dyn Client + 'a>>;

/// `count` of this core's clients beside `clients`, each core in a scope of
/// its own, and `body` with them all.
fn among(
    count: u8,
    restless: Option<u32>,
    mut clients: Clients<'_>,
    body: &mut dyn FnMut(&mut Clients<'_>),
) {
    let Some(rest) = count.checked_sub(1) else {
        return body(&mut clients);
    };
    with_local_network(|right| {
        let clock = Clock {
            start: u32::from(count) * 7919,
            drift: i32::from(count % 3) * 10 - 10,
        };
        let mut clients: Clients<'_> = clients;
        clients.push(Box::new(Own::new(right, count, clock, restless)));
        among(rest, restless, clients, body);
    });
}

/// Six addresses for eleven clients that come and go, an hour and a half of
/// it, under every loss, repeat and delay, with a flood of strangers beside.
#[test]
fn no_address_ever_has_two_holders() {
    let wait = Probe::Wait(Duration::from_millis(500));
    for (link, probe) in [
        (Link::OthersMayServe, Probe::Never),
        (Link::OthersMayServe, wait),
        (Link::WeAloneServe, wait),
    ] {
        for seed in 0..3 {
            let wild: Vec<Box<dyn Client>> = (1..=6)
                .map(|number| {
                    Box::new(Wild::new(
                        number,
                        Clock {
                            start: u32::from(number) * 104_729,
                            drift: i32::from(number) * 4 - 14,
                        },
                    )) as Box<dyn Client>
                })
                .collect();
            let mut wild = Some(wild);
            among(5, Some(400), wild.take().unwrap(), &mut |clients| {
                let serving = Serving {
                    link,
                    probe,
                    ..terms()
                };
                serve::<6>(serving, |access| {
                    let mut net = Net::new(Air::Bad, seed);
                    net.flood = Some(40);
                    net.run(access, clients, 90 * 60 * 1000 / STEP);
                    // What makes a run worth its name, asked of each: its
                    // addresses did change hands, and were mostly held.
                    let (passed, held) = (net.seen.passed, net.seen.held);
                    assert!(passed > 10, "addresses hardly changed hands: {passed}");
                    assert!(held > 50_000, "clients hardly held any: {held}");
                });
            });
        }
    }
}

/// A flood takes offers alone: who has a lease keeps it, and who comes after
/// the flood is served.
#[test]
fn a_flood_takes_no_lease_and_ends_with_its_offers() {
    among(3, None, vec![], &mut |clients| {
        serve::<6>(terms(), |access| {
            let mut net = Net::new(Air::Clear, 1);
            net.run(access, clients, 40);
            let before: Vec<_> = clients.iter().map(|client| client.holds(net.now)).collect();
            assert!(before.iter().all(Option::is_some));
            net.flood = Some(1);
            net.run(access, clients, 3 * LEASE * 1000 / STEP);
            assert!(net.events.contains(&ServerEvent::Exhausted));
            let after: Vec<_> = clients.iter().map(|client| client.holds(net.now)).collect();
            assert_eq!(after, before, "each renewed through the flood");
            net.flood = None;
            net.run(access, clients, OFFER * 1000 / STEP + 1);
            let _address = joins(access, at(net.now), CLIENT);
        });
    });
}

/// The server reboots and its table is empty; every client asks to keep its
/// address, over a bad air. Alone on its link the server restores each
/// record, so clients that come after get other addresses.
#[test]
fn after_a_reboot_a_server_alone_gives_no_address_twice() {
    for seed in 0..12 {
        among(4, None, vec![], &mut |clients| {
            let mut net = Net::new(Air::Clear, seed);
            serve::<8>(alone(), |access| net.run(access, clients, 40));
            let before: Vec<_> = clients.iter().map(|client| client.holds(net.now)).collect();
            assert!(before.iter().all(Option::is_some));
            serve::<8>(alone(), |access| {
                net.up.air = Air::Bad;
                net.down.air = Air::Bad;
                for client in &mut *clients {
                    client.rejoins();
                }
                let mut passes = Passes::default();
                net.run(access, clients, 4);
                while !clients.iter().all(|client| client.confirmed()) {
                    passes.one();
                    net.run(access, clients, 4);
                }
                let after: Vec<_> = clients.iter().map(|client| client.holds(net.now)).collect();
                assert_eq!(after, before, "each kept its address");
                // Four more come: no address of the first four is theirs.
                for number in 0..4 {
                    let new = joins(access, at(net.now), [2, 0, 0, 0, 3, number]);
                    assert!(!before.contains(&Some(new)), "{new:?} is held");
                }
                net.run(access, clients, LEASE * 1000 / STEP);
            });
        });
    }
}

/// The default after the same reboot: silence to each REQUEST for an address
/// that the server has no record of. The clients go on with theirs, as RFC
/// 2131, 3.7 lets them, and ask anew: each is recorded with the one it has.
#[test]
fn after_a_reboot_a_server_among_others_records_who_asks_anew() {
    among(3, None, vec![], &mut |clients| {
        let mut net = Net::new(Air::Clear, 3);
        serve::<8>(terms(), |access| net.run(access, clients, 40));
        let holds = |clients: &Clients<'_>, now| -> Vec<_> {
            clients.iter().map(|client| client.holds(now)).collect()
        };
        let before = holds(clients, net.now);
        assert!(before.iter().all(Option::is_some));
        serve::<8>(terms(), |access| {
            for client in &mut *clients {
                client.rejoins();
            }
            net.events.clear();
            net.run(access, clients, 1);
            assert!(clients.iter().all(|client| !client.confirmed()));
            let mut passes = Passes::default();
            while !clients.iter().all(|client| client.confirmed()) {
                passes.one();
                net.run(access, clients, 1);
                assert_eq!(holds(clients, net.now), before, "in use all the while");
            }
            let silent = |event: &&ServerEvent| **event == ServerEvent::NoRecord;
            let unanswered = net.events.iter().filter(silent).count();
            assert_eq!(unanswered, 9, "each asked for its own three times");
        });
    });
}

/// The gap after a reboot, closed by the probe: the server knows nothing of
/// the clients, they use their addresses in silence, and whoever comes is
/// offered none of them, for they answer.
#[test]
fn after_a_reboot_a_probe_finds_the_addresses_in_use() {
    let serving = || Serving {
        probe: Probe::Wait(Duration::from_millis(1000)),
        ..terms()
    };
    among(3, None, vec![], &mut |clients| {
        let mut net = Net::new(Air::Clear, 5);
        serve::<8>(serving(), |access| net.run(access, clients, 40));
        assert!(clients.iter().all(|client| client.confirmed()));
        for client in &mut *clients {
            client.rejoins();
        }
        with_local_network(|right| {
            let clock = Clock { start: 0, drift: 0 };
            let mut all: Clients<'_> = core::mem::take(clients);
            all.push(Box::new(Own::new(right, 9, clock, None)));
            serve::<8>(serving(), |access| net.run(access, &mut all, 60));
            let held: Vec<_> = all.iter().map(|client| client.holds(net.now)).collect();
            assert!(held.iter().all(Option::is_some), "{held:?}");
            let found = net
                .events
                .iter()
                .filter(|event| matches!(event, ServerEvent::InUse(_)));
            assert_eq!(found.count(), 3, "one for each in use");
        });
    });
}
