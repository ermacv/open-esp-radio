//! Every order of an access point's beacons beside its data: target times that come while a chain is
//! on the air, a client that sleeps and wakes, frames to the group and to both clients, somebody who
//! looks for the network, and the interface's stop; with the beacon's queue its own, and with it
//! voice's.
//!
//! - `B1`: from a target time until its beacon ended, was given up or the next target time came, no
//!   chain of the access point's starts but the beacon's;
//! - `B2`: a beacon that is written waits behind no chain but the one that is on its queue;
//! - `B3`: each beacon counts to the next DTIM one by its target time, and goes within its interval;
//! - `B4`: the group's frames go past a client that sleeps behind a DTIM beacon alone that announced
//!   them;
//! - `B5`: one Probe Response is out at a time, and each goes once;
//! - `B7`: each beacon and Probe Response behind the order of a switch counts the target times until
//!   it, and from it on neither goes;
//! - `B6`: the stop leaves no TSF, no beacon and no buffer behind.

use super::beacons::{INTERVAL, asks, begins, orders, start};
use super::clients_commanded::tickets;
use super::search_both::{Reach, Visit, search};
use super::sleep::{Beside, Two, says};
use super::*;
use oer_protocols_ieee80211_testing_model::BeaconQueue;

const VOICE: TxContender = TxContender::Category(WmmAccessCategory::Voice);
const BEST_EFFORT: TxContender = TxContender::Category(WmmAccessCategory::BestEffort);
const ALL: [u8; 6] = [0xff; 6];
/// Every how many beacons one is a DTIM beacon.
const PERIOD: u64 = 2;

#[derive(Clone, Copy, Debug)]
struct Bounds {
    /// The target times that come.
    times: u8,
    /// The frames that the network offers to the group, and to client B.
    to_all: u8,
    to_one: u8,
    looks: u8,
    /// The orders of a switch, two target times ahead.
    switches: u8,
    /// The sleeps and the wakings of client A.
    says: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// The next target time comes.
    Time,
    /// The chain of this contender ends.
    Ends(TxContender),
    /// Data of best effort to the group, of voice to client B.
    ToAll,
    ToOne,
    Sleeps,
    Wakes,
    Looks,
    Switches,
    Stops,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// Data waited for a beacon's end.
    Rested,
    /// A beacon waited for the chain on its queue.
    BeaconWaited,
    /// One was given up with its interval.
    GivenUp,
    /// A target time came with the last beacon on the air.
    Overlapped,
    /// The group went behind a beacon, past a client that sleeps.
    GroupWent,
    Answered,
    /// A target time passed behind a switch.
    Silent,
}

struct World<'w, 'id> {
    engine: &'w mut Two<'w, 'id>,
    around: Beside<'id>,
    queue: BeaconQueue,
    bounds: Bounds,
    /// The number of the last target time that came.
    time: u64,
    next: u32,
    asleep: bool,
    /// The group's window is open: behind the beacon that announced it.
    announced: bool,
    /// The target time of the switch that was ordered.
    switch: Option<u64>,
    stopped: bool,
    read: usize,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl World<'_, '_> {
    fn out(&self, contender: TxContender) -> bool {
        self.around.port.air(contender) != HardwareIs::Free
    }

    /// Whether the beacon of the last target time goes yet.
    fn beacon_goes(&self) -> bool {
        let now = Instant::from_micros(self.around.micros);
        self.engine.parts.0.beacon_goes(now)
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        let mut contenders = std::vec![VOICE, BEST_EFFORT];
        if self.queue == BeaconQueue::Apart {
            contenders.push(TxContender::Beacon);
        }
        for contender in contenders {
            if self.out(contender) {
                moves.push(Move::Ends(contender));
            }
        }
        if self.stopped {
            return moves;
        }
        if self.bounds.times > 0 {
            moves.push(Move::Time);
        }
        if self.bounds.to_all > 0 {
            moves.push(Move::ToAll);
        }
        if self.bounds.to_one > 0 {
            moves.push(Move::ToOne);
        }
        if self.bounds.looks > 0 {
            moves.push(Move::Looks);
        }
        if self.bounds.switches > 0 {
            moves.push(Move::Switches);
        }
        if self.bounds.says > 0 {
            moves.push(if self.asleep {
                Move::Wakes
            } else {
                Move::Sleeps
            });
        }
        moves.push(Move::Stops);
        moves
    }

    fn offers(&mut self, to: [u8; 6], priority: WmmUserPriority) {
        self.next += 1;
        self.around.net.offer(self.next, priority, to);
        let _ = self.engine.offered(&mut self.around.turn());
    }

    fn apply(&mut self, action: Move) {
        let goes = self.beacon_goes();
        let beacon_out = goes && self.out(TxContender::Beacon) && self.is_out(0x80);
        match action {
            Move::Time => {
                self.bounds.times -= 1;
                self.time += 1;
                if goes && !beacon_out {
                    self.reached.push(Fact::GivenUp);
                }
                if beacon_out {
                    self.reached.push(Fact::Overlapped);
                }
                self.around.micros = self.time * INTERVAL + 10;
                let _ = self.engine.due(&mut self.around.turn());
                if self.beacon_goes() && !self.is_out(0x80) {
                    self.reached.push(Fact::BeaconWaited);
                }
            }
            Move::Ends(contender) => {
                self.around.port.set_air_of(contender, Air::Ack);
                let _ = self.engine.transmitted(&mut self.around.turn());
                self.around.port.set_air_of(contender, Air::Hold);
            }
            Move::ToAll => {
                self.bounds.to_all -= 1;
                self.offers(ALL, WmmUserPriority::UP0);
            }
            Move::ToOne => {
                self.bounds.to_one -= 1;
                self.offers(CLIENT_B, WmmUserPriority::UP6);
            }
            Move::Sleeps | Move::Wakes => {
                self.bounds.says -= 1;
                self.asleep = action == Move::Sleeps;
                let power = match action {
                    Move::Sleeps => StaPowerManagement::PowerSave,
                    _ => StaPowerManagement::Active,
                };
                let _ = says(&mut *self.engine, &mut self.around, CLIENT_A, power);
            }
            Move::Looks => {
                self.bounds.looks -= 1;
                asks(&mut *self.engine, &mut self.around, 0x70, b"ap");
            }
            Move::Switches => {
                self.bounds.switches -= 1;
                let at = self.time + 2;
                let switches = orders(&mut *self.engine, &mut self.around, at * INTERVAL);
                if begins(switches) != Some(at * INTERVAL) {
                    self.problems.push("B7 a switch is at another time");
                }
                self.switch = Some(at);
            }
            Move::Stops => {
                self.stopped = true;
                let stop = BssCommand::Stop(tickets().stop);
                let _ = self.engine.bss(stop, &mut self.around.turn());
            }
        }
        for _ in 0..8 {
            let follows = self.engine.clients_follow(&mut self.around.turn());
            if self.engine.round(&mut self.around.turn()).and(follows) == Rest::Event {
                break;
            }
        }
        self.went(goes && action != Move::Time, action);
        self.check();
    }

    /// Whether the last frame that went, whose first octet is `octet`, may be on the air: a beacon
    /// is told from voice on one queue by its chain's being the last there.
    fn is_out(&self, octet: u8) -> bool {
        let mut last = self.around.port.published().iter().rev();
        let ours = last.find(|went| match self.queue {
            BeaconQueue::Apart => went.frames[0][0] == 0x80,
            BeaconQueue::WithVoice => {
                let first = went.frames[0][0];
                first == 0x80 || first == 0x50 || is_voice(&went.frames[0])
            }
        });
        self.out(TxContender::Beacon) && ours.is_some_and(|went| went.frames[0][0] == octet)
    }

    /// Read what went in this step, a beacon going since before it when `rests`.
    fn went(&mut self, rests: bool, action: Move) {
        // Of a beacon that ended in the step the others may go behind the end.
        let mut rests = rests && !matches!(action, Move::Ends(_));
        let published = self.around.port.published()[self.read..].to_vec();
        self.read += published.len();
        for went in published {
            let frame = &went.frames[0];
            if matches!(frame[0], 0x80 | 0x50) {
                self.said(frame, frame[0]);
            }
            match frame[0] {
                0x80 => {
                    let mut rest = &frame[36..];
                    while rest[0] != 5 {
                        rest = &rest[2 + usize::from(rest[1])..];
                    }
                    let count = (PERIOD - self.time % PERIOD) % PERIOD;
                    if u64::from(rest[2]) != count {
                        self.problems.push("B3 a beacon counts another time");
                    }
                    self.announced = count == 0 && rest[4] & 1 != 0;
                    rests = true;
                }
                first => {
                    if rests {
                        self.problems
                            .push("B1 a chain started before the beacon's end");
                    }
                    let to_all = frame[4] & 1 != 0;
                    if first == 0x50 {
                        self.reached.push(Fact::Answered);
                    }
                    if first != 0x50 && to_all && self.asleep && !self.stopped {
                        if self.announced {
                            self.reached.push(Fact::GroupWent);
                        } else {
                            self.problems.push("B4 the group went past a sleeper");
                        }
                    }
                }
            }
        }
    }

    /// What `frame`, a beacon or a Probe Response, says of the switch.
    fn said(&mut self, frame: &[u8], kind: u8) {
        let mut rest = &frame[36..];
        while rest.len() > 2 && rest[0] != 37 {
            rest = &rest[2 + usize::from(rest[1])..];
        }
        let count = (rest.len() > 2).then(|| u64::from(rest[4]));
        match self.switch {
            Some(at) if at <= self.time => {
                self.problems.push("B7 it says something behind the switch")
            }
            // One that was written before the order says nothing of it.
            Some(at) if count.is_some_and(|count| count != at - self.time) => {
                self.problems.push("B7 the count is of another time");
            }
            Some(at) if kind == 0x80 && count.is_none() && at - self.time == 1 => {
                self.problems.push("B7 the last beacon does not say it");
            }
            Some(_) => {}
            None if count.is_some() => self.problems.push("B7 nobody ordered a switch"),
            None => {}
        }
    }

    fn check(&mut self) {
        if !self.stopped && self.switch.is_some_and(|at| at <= self.time) {
            self.reached.push(Fact::Silent);
        }
        if self.beacon_goes() {
            self.reached.push(Fact::Rested);
            if !self.out(TxContender::Beacon) {
                self.problems.push("B2 a beacon waits beside a free queue");
            }
        }
        while let Some(end) = self.engine.bss_ended(&mut self.around.port) {
            let BssEndWord::Stopped(Some(_)) = end.part().1 else {
                self.problems.push("B6 something else ended");
                continue;
            };
            let port = &self.around.port;
            let home = port.buffers_free().get() == MODEL_TX_BUFFERS;
            if !home || port.state().access_point.tsf.is_some() || self.engine.deadline().is_some()
            {
                self.problems.push("B6 the stop left something");
            }
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?} {:?} {} {} {} {} {}|{}|{}|{}",
            self.bounds,
            self.switch,
            self.time,
            self.asleep,
            self.announced,
            self.stopped,
            self.is_out(0x80),
            self.engine.key(),
            self.engine.parts.2.key(),
            self.around.port.state_key()
        )
    }
}

/// Whether `frame` is Data of a priority of voice.
fn is_voice(frame: &[u8]) -> bool {
    frame[0] == 0x88 && frame[24] & 7 >= 6
}

fn replay(queue: BeaconQueue, bounds: Bounds, path: &[Move]) -> Visit<Move, Fact> {
    let mut visit = None;
    super::beacons::on(queue, |engine, mut around| {
        for category in WmmAccessCategory::ALL {
            around.port.set_air(category, Air::Hold);
        }
        around.port.set_air_of(TxContender::Beacon, Air::Hold);
        super::group::link(engine, &mut around, InterfaceProtection::Open);
        start(engine, &mut around, PERIOD as u8);
        let mut world = World {
            engine,
            around,
            queue,
            bounds,
            time: 0,
            next: 0,
            asleep: false,
            announced: false,
            switch: None,
            stopped: false,
            read: 0,
            reached: Vec::new(),
            problems: Vec::new(),
        };
        world.went(false, Move::Time);
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        visit = Some(Visit {
            moves: world.moves(),
            key: world.key(),
            problems: core::mem::take(&mut world.problems),
            reached: core::mem::take(&mut world.reached),
        });
    });
    visit.expect("the world ran")
}

/// Two target times beside a sleeper, a frame to the group and one to a client.
const DATA: Bounds = Bounds {
    times: 2,
    to_all: 1,
    to_one: 1,
    looks: 0,
    switches: 0,
    says: 1,
};
/// One beside somebody who looks for the network, twice.
const LOOKS: Bounds = Bounds {
    times: 1,
    to_all: 0,
    to_one: 1,
    looks: 2,
    switches: 0,
    says: 0,
};
/// Answers beside the order of a switch.
const SWITCH: Bounds = Bounds {
    times: 3,
    to_all: 0,
    to_one: 0,
    looks: 1,
    switches: 1,
    says: 0,
};
/// The same with a client's frame: some 15 000 states over both queues.
const SWITCH_WIDE: Bounds = Bounds {
    to_one: 1,
    ..SWITCH
};

/// Every order of the data beside beacons on a queue of their own.
fn beacons_on_a_queue_of_their_own_as_far_as(reach: Reach) {
    let must = [Fact::Rested, Fact::Overlapped, Fact::GroupWent];
    let replay = |path: &[Move]| replay(BeaconQueue::Apart, DATA, path);
    search(
        "beacons on a queue of their own",
        60_000,
        &must,
        reach,
        replay,
    );
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_beacons_on_a_queue_of_their_own() {
    beacons_on_a_queue_of_their_own_as_far_as(Reach::Moves(7));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_beacons_on_a_queue_of_their_own_whole() {
    beacons_on_a_queue_of_their_own_as_far_as(Reach::Whole);
}

/// The same where voice has the beacon's queue.
fn beacons_on_the_queue_of_voice_as_far_as(reach: Reach) {
    let must = [
        Fact::Rested,
        Fact::BeaconWaited,
        Fact::GivenUp,
        Fact::Overlapped,
        Fact::GroupWent,
    ];
    let replay = |path: &[Move]| replay(BeaconQueue::WithVoice, DATA, path);
    search(
        "beacons on the queue of voice",
        60_000,
        &must,
        reach,
        replay,
    );
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_beacons_on_the_queue_of_voice() {
    beacons_on_the_queue_of_voice_as_far_as(Reach::Moves(7));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_beacons_on_the_queue_of_voice_whole() {
    beacons_on_the_queue_of_voice_as_far_as(Reach::Whole);
}

/// Every order of beacons and of the answers to those who look for the network.
/// The short run has it whole.
#[test]
fn search_every_order_of_beacons_beside_who_looks() {
    let must = [Fact::Rested, Fact::Answered];
    for queue in [BeaconQueue::Apart, BeaconQueue::WithVoice] {
        let replay = |path: &[Move]| replay(queue, LOOKS, path);
        search(
            "beacons beside who looks",
            60_000,
            &must,
            Reach::Whole,
            replay,
        );
    }
}

/// Every order of beacons and answers, and in the wide bounds of a frame, beside the order of a
/// switch.
fn beside_a_switch(bounds: Bounds) {
    let must = [Fact::Rested, Fact::Answered, Fact::Silent];
    for queue in [BeaconQueue::Apart, BeaconQueue::WithVoice] {
        let replay = |path: &[Move]| replay(queue, bounds, path);
        search(
            "beacons beside a switch",
            60_000,
            &must,
            Reach::Whole,
            replay,
        );
    }
}

/// The short run has it whole at its own bounds.
#[test]
fn search_every_order_of_beacons_beside_a_switch() {
    beside_a_switch(SWITCH);
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_beacons_beside_a_switch_at_the_wide_bounds() {
    beside_a_switch(SWITCH_WIDE);
}
