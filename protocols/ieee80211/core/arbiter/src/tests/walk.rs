//! Long walks of an arbiter through what a station, an access point, a radio and a clock may do in any
//! order, by a source of numbers with a seed. The world keeps for itself what each of them is, and
//! checks at each step:
//!
//! - `A1`: one move is out at a time, and it is one that the radio can make: home only without a BSS, to a
//!   wider channel only of the primary that it stands on and behind an absence that was granted, a
//!   BSS's only as it announced it, an absence elsewhere, behind the station's word, and with its times
//!   in order;
//! - `A2`: each place comes back once for each lease, and a lease's start is told before its end;
//! - `A3`: behind the actions of an instant the deadline is ahead of it, so nobody wakes for nothing;
//! - `A4`: an absence is taken of every stay that was told to have started, also where the port went to
//!   another channel and back, and of no other;
//! - `A5`: whatever came, the ends of what is out and the leases given back bring both places home;
//! - `A6`: a BSS starts while its owner wants it, and not behind a stop of its own;
//! - `A7`: the radio sleeps for a stay that started, with its absence's place out and no BSS of ours there, its times in
//!   order; and each sleep that was granted ends once, as the radio did.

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
enum Has<P, L> {
    Place(P),
    Asked(L, Told),
    /// It was given back, and its end is waited for.
    Gives(Told),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    Nothing,
    Started,
}

enum Primary<'id> {
    Visit(Visit<'id, Ours>),
    Stay(Stay<'id>),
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
    /// Its owner wants the BSS, which did not stop by itself since.
    wanted: bool,
    order: Option<MoveOrder<Ours>>,
    primary: Option<Has<LeasePlace<'id>, Primary<'id>>>,
    /// `None`: the place is with a sleep.
    absence: Option<Has<AbsencePlace<'id>, Absence<'id>>>,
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

    fn ordered(&mut self, order: MoveOrder<Ours>) {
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
            MoveOrder::Widens { to, .. } => {
                self.reached.push(match self.bss {
                    Bss::On(_) => "wider beside a BSS",
                    Bss::Off | Bss::Starts(_) | Bss::Stops => "wider",
                });
                if to.channel().number() != self.home {
                    self.fails("A1 a wider channel elsewhere");
                }
                if matches!(self.absence, Some(Has::Asked(_, Told::Nothing))) {
                    self.fails("A1 an absence was granted, and waits");
                }
            }
            MoveOrder::Bss { to, at } => {
                self.reached.push("bss");
                if self.announced != Some((to.channel().number(), *at)) {
                    self.fails("A1 a BSS moves that did not say so");
                }
            }
            // Looked at below.
            MoveOrder::Sleep { .. } => {}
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
        if let MoveOrder::Sleep { from, latest, back } = &order {
            self.reached.push("sleep");
            if self.bss != Bss::Off || self.absence.is_some() {
                self.fails("A7 a sleep beside a BSS, or that nobody asked for");
            }
            if from > latest || latest >= back || *back <= self.now() {
                self.fails("A7 a sleep whose times are not in order");
            }
        }
        self.order = Some(order);
    }

    fn commanded(&mut self, command: AccessPointCommand<Ours>) {
        match command {
            AccessPointCommand::Start(on) => {
                self.reached.push("starts");
                if !self.wanted {
                    self.fails("A6 a BSS starts that nobody wants");
                }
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

    fn told(&mut self, notice: StationNotice<'id, Ours>) {
        match notice {
            StationNotice::LeaseStarted => {
                self.reached.push("lease");
                match &mut self.primary {
                    Some(
                        Has::Asked(_, told @ Told::Nothing) | Has::Gives(told @ Told::Nothing),
                    ) => {
                        *told = Told::Started;
                    }
                    _ => self.fails("A2 a start of no lease"),
                }
            }
            StationNotice::AbsenceStarted => match &mut self.absence {
                Some(Has::Asked(_, told @ Told::Nothing) | Has::Gives(told @ Told::Nothing)) => {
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
            StationNotice::SleepEnded(end, place) => {
                self.reached.push(match end {
                    SleepEnd::Slept { .. } => "slept",
                    SleepEnd::NotBegun => "did not sleep",
                });
                if self.absence.is_some() {
                    self.fails("A7 the end of no sleep");
                }
                if matches!(self.order, Some(MoveOrder::Sleep { .. })) {
                    self.fails("A7 it ends while the radio sleeps");
                }
                self.absence = Some(Has::Place(place));
            }
            StationNotice::Moved(to) => {
                self.reached.push("moved");
                if to.channel().number() != self.home {
                    self.fails("A2 it moved elsewhere");
                }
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
            MoveOrder::Home { to, from: at }
            | MoveOrder::Widens { to, from: at }
            | MoveOrder::Bss { to, at } => (Some(to), at),
            MoveOrder::Absence { from, .. } if done == MoveDone::NotBegun => (None, from),
            MoveOrder::Absence { back, .. } => (None, back),
            MoveOrder::Sleep { from, back, .. } => {
                // By its time, or before it.
                let open = match self.now % 2 {
                    0 => back,
                    _ => from,
                };
                self.now = self.now.max(open.as_micros());
                match done {
                    MoveDone::Moved => self.arbiter.woke(self.now()),
                    MoveDone::NotBegun => self.arbiter.moved(done),
                }
                return;
            }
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
            // The channel is the arbiter's to say: a BSS that runs is where the port stands.
            let stands = self.arbiter.channel().map(|on| on.channel().number());
            assert_eq!(stands, Some(on));
            self.arbiter.access_point(AccessPointFact::Running {
                next_tbtt: Instant::from_micros((self.now / 102_400 + 1) * 102_400),
            });
        }
    }

    fn begins(&mut self) {
        self.arbiter.begins(channel(1));
        (self.runs, self.home, self.bss) = (true, 1, Bss::Off);
        (self.announced, self.wanted) = (None, false);
    }

    fn gives_primary(&mut self) {
        self.primary = self.primary.take().map(|has| match has {
            Has::Asked(lease, told) => {
                match lease {
                    Primary::Visit(visit) => self.arbiter.visited(visit),
                    Primary::Stay(stay) => self.arbiter.leave(stay),
                }
                Has::Gives(told)
            }
            has => has,
        });
    }

    /// The station asks for an absence of the stay it has, whether that started or not.
    fn goes_away(&mut self, other: u8) {
        let Some(Has::Asked(Primary::Stay(home), told)) = &self.primary else {
            return;
        };
        if other == self.home {
            return;
        }
        let now = self.now();
        self.absence = match self.absence.take() {
            Some(Has::Place(place)) => {
                let asked = self
                    .arbiter
                    .absence(now, channel(other), ms(10), home, place);
                if asked.is_ok() != (*told == Told::Started) {
                    self.fails("A4 an absence of a stay that runs, and of no other");
                }
                Some(match asked {
                    Ok(lease) => {
                        self.ready = false;
                        Has::Asked(lease, Told::Nothing)
                    }
                    Err((NotThere, place)) => Has::Place(place),
                })
            }
            has => has,
        };
    }

    /// The station has the radio sleep, by the stay that it has, whether that started or not.
    fn sleeps(&mut self, for_ms: u32) {
        let Some(Has::Asked(Primary::Stay(home), told)) = &self.primary else {
            return;
        };
        let Some(Has::Place(_)) = &self.absence else {
            return;
        };
        let Some(Has::Place(place)) = self.absence.take() else {
            unreachable!("the place is here");
        };
        let now = self.now();
        let blocked = self.arbiter.in_the_way(home);
        let asked = self
            .arbiter
            .sleep(now, now.saturating_add(ms(for_ms)), home, place);
        if matches!(asked, Err((InTheWay::NotThere, _))) != (*told == Told::Nothing) {
            self.fails("A7 a sleep of a stay that runs, and of no other");
        }
        let refused = match &asked {
            Ok(()) | Err((InTheWay::TooShort, _)) => None,
            Err((why, _)) => Some(*why),
        };
        if refused != blocked {
            self.fails("A7 what is in the way is said ahead of it");
        }
        if let Err((why, place)) = asked {
            self.reached.push(match why {
                InTheWay::NotThere => "no sleep: not there",
                InTheWay::AccessPoint => "no sleep: a BSS",
                InTheWay::Move => "no sleep: a move",
                InTheWay::TooShort => "no sleep: too short",
            });
            self.absence = Some(Has::Place(place));
        }
    }

    /// The upstream goes to `other` and back, and the port with it.
    fn there_and_back(&mut self, other: u8) {
        let home = self.home;
        for (to, reached) in [(other, "there"), (home, "back")] {
            let at = self.now().saturating_add(ms(1));
            self.arbiter.upstream(
                self.now(),
                UpstreamFact::SwitchAnnounced {
                    target: channel(to),
                    mode: ChannelSwitchMode::Continue,
                    at,
                },
            );
            for _ in 0..6 {
                self.drains();
                if self.order.is_some() {
                    self.answers(MoveDone::Moved);
                    continue;
                }
                if let Some(due) = self.arbiter.poll_deadline() {
                    self.now = self.now.max(due.as_micros());
                }
            }
            if self.home != to {
                return;
            }
            self.reached.push(reached);
        }
        self.drains();
        self.goes_away(other);
    }

    fn act(&mut self, numbers: &mut Numbers) {
        let other = [1, 6, 11][numbers.below(3) as usize];
        let act = numbers.below(25);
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
                    (self.bss, self.announced, self.wanted) = (Bss::Off, None, false);
                    self.arbiter.access_point(AccessPointFact::Stopped);
                }
                Bss::Stops => {
                    (self.bss, self.announced) = (Bss::Off, None);
                    self.arbiter.access_point(AccessPointFact::Stopped);
                }
                Bss::Off | Bss::On(_) => {}
            },
            8 | 9 => {
                let joins = numbers.below(3) == 0;
                let on = channel(other);
                self.primary = self.primary.take().map(|has| match has {
                    Has::Place(place) => {
                        let asked = match joins {
                            true => self
                                .arbiter
                                .join(now, on, place)
                                .map(Primary::Stay)
                                .map_err(|(_, place)| place),
                            false => self
                                .arbiter
                                .visit(now, on, ms(10), place)
                                .map(Primary::Visit)
                                .map_err(|(_, place)| place),
                        };
                        match asked {
                            Ok(lease) => Has::Asked(lease, Told::Nothing),
                            Err(place) => Has::Place(place),
                        }
                    }
                    has => has,
                });
            }
            10 | 11 => self.goes_away(other),
            23 | 24 => self.sleeps([1, 90, 290][numbers.below(3) as usize]),
            12 => {
                if let Some(Has::Asked(lease, _)) = &self.absence {
                    self.ready = true;
                    self.arbiter.ready(lease);
                }
            }
            13 => {
                self.absence = self.absence.take().map(|has| match has {
                    Has::Asked(lease, told) => {
                        self.arbiter.stays(lease);
                        Has::Gives(told)
                    }
                    has => has,
                });
            }
            14 => {
                self.link = Link::None;
                self.gives_primary();
            }
            15 => {
                let there = matches!(
                    &self.primary,
                    Some(Has::Asked(Primary::Stay(_), Told::Started))
                );
                if there && self.order.is_none() {
                    self.link = Link::Up;
                    let on = self.arbiter.channel().expect("it runs");
                    self.arbiter.upstream(now, UpstreamFact::Connected(on));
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
            22 if self.link == Link::Up => {
                let side = match numbers.below(2) {
                    0 => ChannelWidth::Mhz40Above,
                    _ => ChannelWidth::Mhz40Below,
                };
                // Channel 1 has none below, and 11 none above.
                let side = match self.home {
                    1 => ChannelWidth::Mhz40Above,
                    11 => ChannelWidth::Mhz40Below,
                    _ => side,
                };
                self.arbiter
                    .upstream(now, UpstreamFact::Widened(wide(self.home, side)));
            }
            17 => {
                let fact = match self.link {
                    Link::None => return,
                    Link::Up => {
                        self.link = Link::Lost;
                        UpstreamFact::Lost
                    }
                    Link::Lost => UpstreamFact::NoLink,
                };
                self.arbiter.upstream(now, fact);
            }
            18 => {
                self.wanted = self.runs;
                self.arbiter.want_access_point(now, channel(other));
            }
            20 => {
                self.wanted = false;
                self.arbiter.unwant_access_point();
            }
            19 if self.link == Link::Up && other != self.home => self.there_and_back(other),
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
        self.gives_primary();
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
        self.fails("A5 a place does not come home");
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
                wanted: false,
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
        "wider",
        "wider beside a BSS",
        "absence",
        "announced",
        "lease",
        "absence over",
        "moved",
        "leave",
        "there",
        "back",
        "starts",
        "slept",
        "did not sleep",
        "no sleep: not there",
        "no sleep: a BSS",
        "no sleep: a move",
        "no sleep: too short",
    ] {
        assert!(reached.contains_key(must), "nothing reached: {must}");
    }
}
