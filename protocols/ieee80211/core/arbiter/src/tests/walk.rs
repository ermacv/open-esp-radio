//! Long walks of an arbiter through what a station, an access point, a radio and a clock may do in any
//! order, by a source of numbers with a seed. The world keeps for itself what each of them is, and
//! checks at each step:
//!
//! - `A1`: one move is out at a time, and it is one that the radio can make: home only without a BSS, a
//!   BSS's only as it announced it, an absence elsewhere, behind the station's word, and with its times
//!   in order;
//! - `A2`: each place comes back once for each lease, and a lease's start is told before its end;
//! - `A3`: behind the actions of an instant the deadline is ahead of it, so nobody wakes for nothing;
//! - `A4`: whatever came, the ends of what is out and the leases given back bring both places home.

use super::*;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use std::string::String;
use std::{format, println};

struct Numbers(u64);

impl Numbers {
    /// One below `count`.
    fn below(&mut self, count: u64) -> u64 {
        // The step of a 64-bit xorshift.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % count
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bss {
    Off,
    Starts(u8),
    On(u8),
    Stops,
}

/// A lease of the station's, or its place.
enum Has<'id, P> {
    Place(P),
    Asked(Lease<'id, Caps>, Told),
    /// It was given back, and its end is waited for.
    Gives(Told),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    Nothing,
    Started,
}

/// The station's link, as it tells of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link {
    None,
    Up,
    Lost,
}

struct World<'id> {
    arbiter: &'id mut TestArbiter<'id>,
    now: u64,
    runs: bool,
    home: u8,
    bss: Bss,
    announced: Option<(u8, Instant)>,
    order: Option<MoveOrder<Caps>>,
    primary: Option<Has<'id, LeasePlace<'id>>>,
    absence: Option<Has<'id, AbsencePlace<'id>>>,
    ready: bool,
    link: Link,
    path: Vec<String>,
    reached: Vec<&'static str>,
}

impl<'id> World<'id> {
    fn now(&self) -> Instant {
        Instant::from_micros(self.now)
    }

    fn fails(&self, what: &str) -> ! {
        let last = self.path.len().saturating_sub(40);
        panic!("{what}:\n{}", self.path[last..].join("\n"));
    }

    fn drains(&mut self) {
        for _ in 0..12 {
            let Some(action) = self.arbiter.poll_action(self.now()) else {
                if let Some(due) = self.arbiter.poll_deadline()
                    && due <= self.now()
                {
                    self.fails("A3 a deadline that is over");
                }
                return;
            };
            self.path.push(format!("  {action:?}"));
            match action {
                ArbiterAction::Move(order) => self.ordered(order),
                ArbiterAction::AccessPoint(command) => self.commanded(command),
                ArbiterAction::Station(notice) => self.told(notice),
            }
        }
        self.fails("A3 it does not rest");
    }

    fn ordered(&mut self, order: MoveOrder<Caps>) {
        if self.order.is_some() || !self.runs {
            self.fails("A1 a move beside another, or without a run");
        }
        match &order {
            MoveOrder::Home { .. } => {
                self.reached.push("home");
                if self.bss != Bss::Off {
                    self.fails("A1 the port goes for good under a BSS");
                }
            }
            MoveOrder::Bss { to, at } => {
                self.reached.push("bss");
                if self.announced != Some((to.channel().number(), *at)) {
                    self.fails("A1 a BSS moves that did not say so");
                }
            }
            MoveOrder::Absence {
                to,
                from,
                latest,
                back,
            } => {
                self.reached.push("absence");
                if to.channel().number() == self.home {
                    self.fails("A1 an absence at home");
                }
                if from > latest || latest >= back || *back <= self.now() {
                    self.fails("A1 an absence whose times are not in order");
                }
                let of_the_station =
                    matches!(&self.absence, Some(Has::Asked(lease, _)) if lease.from() == *from);
                if of_the_station && !self.ready {
                    self.fails("A1 the station did not say that it leaves");
                }
            }
        }
        self.order = Some(order);
    }

    fn commanded(&mut self, command: AccessPointCommand<Caps>) {
        match command {
            AccessPointCommand::Start(on) => {
                if self.bss != Bss::Off && self.bss != Bss::Stops {
                    self.fails("A1 a BSS starts that is there");
                }
                if on.channel().number() != self.home || self.order.is_some() {
                    self.fails("A1 a BSS starts where the port does not stand");
                }
                self.bss = Bss::Starts(on.channel().number());
            }
            AccessPointCommand::Stop => self.bss = Bss::Stops,
            AccessPointCommand::Switch { target, at, .. } => {
                self.reached.push("announced");
                let Bss::On(_) = self.bss else {
                    return;
                };
                // The first target time that is not before it, behind one beacon.
                let first = self.now / 102_400 + 1;
                let tbtt = at.as_micros().div_ceil(102_400);
                if tbtt <= first {
                    self.reached.push("late");
                    self.arbiter.access_point(AccessPointFact::TooLate);
                    return;
                }
                let at = Instant::from_micros(tbtt * 102_400);
                self.announced = Some((target.channel().number(), at));
                self.arbiter
                    .access_point(AccessPointFact::Switches { target, at });
            }
        }
    }

    fn told(&mut self, notice: StationNotice<'id, Caps>) {
        match notice {
            StationNotice::LeaseStarted(id) => {
                self.reached.push("lease");
                match &mut self.primary {
                    Some(Has::Asked(lease, told @ Told::Nothing)) if lease.id() == id => {
                        *told = Told::Started;
                    }
                    Some(Has::Gives(told @ Told::Nothing)) => *told = Told::Started,
                    _ => self.fails("A2 a start of no lease"),
                }
            }
            StationNotice::AbsenceStarted(id) => match &mut self.absence {
                Some(Has::Asked(lease, told @ Told::Nothing)) if lease.id() == id => {
                    *told = Told::Started;
                }
                _ => self.fails("A2 a start of no absence"),
            },
            StationNotice::LeaseEnded(place) => {
                if !matches!(
                    self.primary,
                    Some(Has::Asked(_, Told::Started) | Has::Gives(Told::Started))
                ) {
                    self.fails("A2 the end of a lease that did not start");
                }
                self.primary = Some(Has::Place(place));
            }
            StationNotice::LeaseCancelled(_, place) => {
                if matches!(self.primary, Some(Has::Place(_))) {
                    self.fails("A2 a place comes back twice");
                }
                self.primary = Some(Has::Place(place));
            }
            StationNotice::AbsenceEnded(place) | StationNotice::AbsenceCancelled(_, place) => {
                self.reached.push("absence over");
                if matches!(self.absence, Some(Has::Place(_))) {
                    self.fails("A2 a place comes back twice");
                }
                self.absence = Some(Has::Place(place));
            }
            StationNotice::Moved(to) => {
                self.reached.push("moved");
                if to.channel().number() != self.home {
                    self.fails("A2 it moved elsewhere");
                }
                self.primary = match self.primary.take() {
                    Some(Has::Asked(lease, told)) => {
                        let Ok(lease) = self.arbiter.exchange(lease) else {
                            self.fails("A2 a moved lease is not exchanged");
                        };
                        Some(Has::Asked(lease, told))
                    }
                    // It was given back meanwhile.
                    has => has,
                };
            }
            StationNotice::Leave(_) => {
                self.reached.push("leave");
                self.link = Link::None;
            }
        }
    }

    /// What is out ends so.
    fn answers(&mut self, done: MoveDone) {
        let Some(order) = self.order.take() else {
            return;
        };
        // A later word of the access point's stands.
        if let MoveOrder::Bss { to, at } = &order
            && self.announced == Some((to.channel().number(), *at))
        {
            self.announced = None;
        }
        let (to, ends) = match order {
            MoveOrder::Home { to, from: at } | MoveOrder::Bss { to, at } => (Some(to), at),
            MoveOrder::Absence { from, .. } if done == MoveDone::NotBegun => (None, from),
            MoveOrder::Absence { back, .. } => (None, back),
        };
        self.now = self.now.max(ends.as_micros());
        if done == MoveDone::Moved
            && let Some(to) = to
        {
            self.home = to.channel().number();
            if let Bss::On(_) = self.bss {
                self.bss = Bss::On(self.home);
            }
        }
        self.arbiter.moved(done);
        self.beacons();
    }

    fn beacons(&mut self) {
        if let Bss::On(on) = self.bss {
            self.arbiter.access_point(AccessPointFact::Running {
                channel: channel(on),
                next_tbtt: Instant::from_micros((self.now / 102_400 + 1) * 102_400),
                beacon_interval: BEACONS,
            });
        }
    }

    fn begins(&mut self) {
        self.arbiter.begins(channel(1));
        (self.runs, self.home, self.bss) = (true, 1, Bss::Off);
        self.announced = None;
    }

    fn act(&mut self, numbers: &mut Numbers) {
        let other = [1, 6, 11][numbers.below(3) as usize];
        let act = numbers.below(20);
        self.path
            .push(format!("{act} on {other} at {}, {:?}", self.now, self.bss));
        let now = self.now();
        match act {
            0..=2 => {
                if let Some(due) = self.arbiter.poll_deadline() {
                    self.now = self.now.max(due.as_micros());
                }
                self.beacons();
            }
            3 => self.now += numbers.below(150_000),
            4 | 5 => self.answers(MoveDone::Moved),
            6 => self.answers(MoveDone::NotBegun),
            7 => match self.bss {
                Bss::Starts(on) => {
                    self.bss = Bss::On(on);
                    self.beacons();
                }
                Bss::On(_) if numbers.below(4) == 0 => {
                    (self.bss, self.announced) = (Bss::Off, None);
                    self.arbiter.access_point(AccessPointFact::Stopped);
                }
                Bss::Stops => {
                    (self.bss, self.announced) = (Bss::Off, None);
                    self.arbiter.access_point(AccessPointFact::Stopped);
                }
                Bss::Off | Bss::On(_) => {}
            },
            8 | 9 => {
                let purpose = match numbers.below(3) {
                    0 => Purpose::Connect,
                    1 => Purpose::Scan { dwell: ms(10) },
                    _ => Purpose::Search { dwell: ms(10) },
                };
                self.primary = self.primary.take().map(|has| match has {
                    Has::Place(place) => {
                        match self.arbiter.request(now, request(other, purpose), place) {
                            Answer::Lease(lease) => Has::Asked(lease, Told::Nothing),
                            Answer::Refused(_, place) => Has::Place(place),
                        }
                    }
                    has => has,
                });
            }
            10 | 11 => {
                if let (Some(Has::Asked(home, Told::Started)), Some(Has::Place(_))) =
                    (&self.primary, &self.absence)
                    && other != self.home
                    && let Some(Has::Place(place)) = self.absence.take()
                {
                    let answer = self
                        .arbiter
                        .request_absence(now, scan(other, 10), home, place);
                    self.ready = false;
                    self.absence = Some(match answer {
                        AbsenceAnswer::Lease(lease) => Has::Asked(lease, Told::Nothing),
                        AbsenceAnswer::Refused(_, place) => Has::Place(place),
                    });
                }
            }
            12 | 13 => {
                if let Some(Has::Asked(lease, _)) = &self.absence {
                    self.ready = true;
                    self.arbiter.ready(lease.id());
                }
            }
            14 => {
                self.link = Link::None;
                self.primary = self.primary.take().map(|has| match has {
                    Has::Asked(lease, told) => {
                        self.arbiter.release(lease);
                        Has::Gives(told)
                    }
                    has => has,
                });
            }
            15 => {
                let there = matches!(&self.primary, Some(Has::Asked(lease, Told::Started))
                    if lease.channel().channel().number() == self.home
                        && lease.until().is_none());
                if there && self.order.is_none() {
                    self.link = Link::Up;
                    self.arbiter
                        .upstream(now, UpstreamFact::Connected(channel(self.home)));
                }
            }
            16 if self.link == Link::Up => self.arbiter.upstream(
                now,
                UpstreamFact::SwitchAnnounced {
                    target: channel(other),
                    mode: ChannelSwitchMode::Continue,
                    at: now.saturating_add(ms(numbers.below(400) as u32)),
                },
            ),
            17 => {
                let fact = match (self.link, numbers.below(3)) {
                    (Link::None, _) => return,
                    (Link::Up, _) => {
                        self.link = Link::Lost;
                        UpstreamFact::Lost
                    }
                    (Link::Lost, 0) => UpstreamFact::Found(channel(other)),
                    (Link::Lost, 1) => UpstreamFact::JoinFailed,
                    (Link::Lost, _) => UpstreamFact::NotFound,
                };
                self.arbiter.upstream(now, fact);
            }
            18 => self.arbiter.want_access_point(),
            _ if numbers.below(6) == 0 => {
                if self.runs {
                    self.arbiter.ends(ArbiterEnd::PortFailed);
                    (self.runs, self.bss, self.order) = (false, Bss::Off, None);
                } else {
                    self.begins();
                }
            }
            _ => {}
        }
        self.drains();
    }

    /// The leases go back and the radio does what it was asked: both places are home.
    fn comes_to_rest(&mut self) {
        self.primary = self.primary.take().map(|has| match has {
            Has::Asked(lease, told) => {
                self.arbiter.release(lease);
                Has::Gives(told)
            }
            has => has,
        });
        for _ in 0..12 {
            self.drains();
            if let (Some(Has::Place(_)), Some(Has::Place(_)), None) =
                (&self.primary, &self.absence, &self.order)
            {
                return;
            }
            if self.order.is_some() {
                self.answers(MoveDone::Moved);
                continue;
            }
            if let Some(due) = self.arbiter.poll_deadline() {
                self.now = self.now.max(due.as_micros());
            }
        }
        self.fails("A4 a place does not come home");
    }
}

#[test]
fn what_the_arbiter_holds_in_every_order() {
    let mut reached = std::collections::BTreeMap::<&str, u32>::new();
    for seed in 1..=20_000_u64 {
        installed(|mint| {
            let (arbiter, place, absence) = alone(mint);
            let mut world = World {
                arbiter,
                now: 1,
                runs: true,
                home: 1,
                bss: Bss::Off,
                announced: None,
                order: None,
                primary: Some(Has::Place(place)),
                absence: Some(Has::Place(absence)),
                ready: false,
                link: Link::None,
                path: Vec::new(),
                reached: Vec::new(),
            };
            world.path.push(format!("seed {seed}"));
            let mut numbers = Numbers(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            for _ in 0..120 {
                world.act(&mut numbers);
            }
            world.comes_to_rest();
            for what in world.reached {
                *reached.entry(what).or_default() += 1;
            }
        });
    }
    println!("{reached:?}");
    for must in [
        "home",
        "bss",
        "absence",
        "announced",
        "lease",
        "absence over",
        "moved",
        "leave",
    ] {
        assert!(reached.contains_key(must), "nothing reached: {must}");
    }
}
