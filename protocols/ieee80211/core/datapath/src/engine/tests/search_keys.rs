//! Every order of a station's links and keys against the ring: a link made
//! and ended, its pairwise key installed, renewed and removed, its group key
//! installed and removed, frames
//! landing with or without a round after them, or running while the keys are
//! written, a chain on the air that a
//! key's removal waits for.
//!
//! The model port knows under which installation it decrypts a frame and
//! stamps it so ([`ModelPort::begin_protected`]); the engine is told of the stamp
//! only whether that installation is still there. The world reads it, and the
//! properties are of the stamps:
//!
//! - `K1`: nothing reaches the network whose stamp is not an installation of
//!   the current link;
//! - `K2`: nor one whose key was removed before the engine took the frame,
//!   however late its removal is told;
//! - `K3`: a frame of an installed key whose removal nobody asked is
//!   delivered: none of another installation used up its number;
//! - `K4`: a new link finds no key installed.
//!
//! The access point's frames under each installation have lower numbers than
//! those of the one before, so that a frame counted under a later key bars
//! that key's own.
//!
//! What the search must have reached is named too ([`Fact`]): properties that
//! hold of the worlds visited say nothing of those the world never offered.

use super::search_both::Reach;
use super::*;
use oer_protocols_ieee80211_testing_model::{Stamp, StationModel};
use std::string::String;

/// What the search may still do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Bounds {
    frames: u8,
    links: u8,
    pairwise: u8,
    groups: u8,
    /// Chains on the air that a removal may wait for.
    chains: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    Link,
    Unlink,
    Install,
    /// A new pairwise key in the place of the installed one.
    Renew,
    Remove,
    InstallGroup,
    /// A frame of the pairwise key begins on the air, and runs.
    Begins,
    BeginsGroup,
    /// The frame that runs lands in the ring; no round follows.
    Lands,
    /// One receive round.
    Round,
    /// An MSDU goes on the air and stays there.
    Sends,
    /// The chain on the air ends.
    Ends,
}

/// The key a frame that lands is sent under.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Under {
    Pairwise,
    Group,
}

/// What the search must have reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// A frame of a pairwise key installed in the place a removed one left was
    /// delivered.
    AfterARemoval,
    /// A frame of a pairwise key that took another's place was delivered.
    UnderARenewedKey,
    /// A frame of a group key installed after another of its ID was delivered.
    UnderANewGroupKey,
    /// A frame of a link made after another had ended was delivered.
    OnANewLink,
    /// A frame that ran as its key was asked away was taken and not delivered.
    RanPastItsKey,
    /// A key's write waited for the chain on the air, and was made at its end.
    WroteAtAChainsEnd,
}

/// Every fact: the search has one configuration.
const MUST: [Fact; 6] = [
    Fact::AfterARemoval,
    Fact::UnderARenewedKey,
    Fact::UnderANewGroupKey,
    Fact::OnANewLink,
    Fact::RanPastItsKey,
    Fact::WroteAtAChainsEnd,
];

/// How the pairwise key that is installed came there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Came {
    First,
    AfterARemoval,
    ByARenewal,
}

/// What the world knows of a frame that landed, its id the index and one.
#[derive(Clone, Copy, Debug)]
struct Landed {
    stamp: Option<Stamp>,
    /// Whether its key's removal is asked, or its link ended: the hardware
    /// decrypts under a key until its removal is written.
    revoked: bool,
    /// Whether it ran as that was asked.
    ran_past: bool,
    /// What its delivery reaches.
    reaches: Option<Fact>,
}

struct World<'w, 'id> {
    engine: &'w mut StationEngine<'w, 'id, 8>,
    around: Around<'id, StationModel>,
    /// What it might do at the beginning, and still may.
    all: Bounds,
    left: Bounds,
    landed: Vec<Landed>,
    /// The frame that runs: it is the next to land.
    running: Option<Landed>,
    delivered: Vec<u8>,
    read: usize,
    /// The last installation before the current link.
    link: Option<Stamp>,
    /// The last pairwise key whose removal is asked.
    asked: Option<Stamp>,
    /// How the next pairwise key comes to its place.
    came: Came,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

const GROUP: u8 = 1;

impl<'w, 'id> World<'w, 'id> {
    fn new(
        run: Running<'id, StationModel>,
        slot: &'w mut MaybeUninit<RoomOf<StationEngine<'w, 'id, 8>>>,
        all: Bounds,
    ) -> Self {
        let (engine, mut around) = station(run, slot, 8, 8, HOUR);
        around.net.lend_limit = 8;
        // A unit a round: what landed may wait in the ring.
        around.port.set_frontier(1);
        linked_gone(engine, &mut around);
        Self {
            engine,
            around,
            all,
            left: all,
            landed: Vec::new(),
            running: None,
            delivered: Vec::new(),
            read: 0,
            link: None,
            asked: None,
            came: Came::First,
            reached: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        let on_air = self.around.port.state().on_air;
        let mut flowing = station_flowing(&mut *self.engine);
        match flowing.access_point() {
            PeerPlace::Free(_) => {
                if self.left.links > 0 {
                    moves.push(Move::Link);
                }
            }
            PeerPlace::Linked(mut linked) => {
                moves.push(Move::Unlink);
                match linked.key() {
                    KeyPlace::Empty(_) if self.left.pairwise > 0 => moves.push(Move::Install),
                    KeyPlace::Installed(_) => {
                        moves.push(Move::Remove);
                        if self.left.pairwise > 0 {
                            moves.push(Move::Renew);
                        }
                        if self.left.chains > 0 && !on_air {
                            moves.push(Move::Sends);
                        }
                    }
                    KeyPlace::Empty(_) | KeyPlace::Writing(_) => {}
                }
                if self.left.groups > 0 {
                    moves.push(Move::InstallGroup);
                }
            }
        }
        // One frame is on the air at a time.
        match self.running {
            Some(_) => moves.push(Move::Lands),
            None if self.left.frames > 0 => {
                moves.extend([Move::Begins, Move::BeginsGroup]);
            }
            None => {}
        }
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let now = Instant::from_micros(self.around.micros);
        let facts = oer_protocols_ieee80211_contracts_lower_mac::PortWake::poll_facts(
            &mut self.around.port,
            &mut cx,
            now,
        );
        if facts.rx.is_raised() {
            moves.push(Move::Round);
        }
        if on_air {
            moves.push(Move::Ends);
        }
        moves
    }

    /// Begin a frame of the pairwise key or of the group's, if the hardware
    /// has it; the number falls with each installation of its kind.
    fn begin(&mut self, under: Under) {
        self.left.frames -= 1;
        let id = u8::try_from(self.landed.len() + 1).unwrap();
        let plain = receive::data(u16::from(id), receive::IPV4, id);
        let frame = match under {
            Under::Pairwise => {
                let made = self.all.pairwise - self.left.pairwise;
                receive::ciphered(&plain, 200 - 40 * made + id)
            }
            Under::Group => {
                let made = self.all.groups - self.left.groups;
                receive::to_all(&plain, 200 - 40 * made + id, GROUP)
            }
        };
        let stamp = self.around.port.begin_protected(&frame, receive::meta());
        let reaches = match under {
            Under::Group if self.left.groups == 0 => Some(Fact::UnderANewGroupKey),
            Under::Group => None,
            Under::Pairwise => match self.came {
                Came::First => None,
                Came::AfterARemoval => Some(Fact::AfterARemoval),
                Came::ByARenewal => Some(Fact::UnderARenewedKey),
            },
        };
        self.running = Some(Landed {
            stamp,
            revoked: stamp.is_some() && stamp == self.asked,
            ran_past: false,
            reaches,
        });
    }

    /// The frame that runs lands.
    fn land(&mut self) {
        self.around.port.end_protected();
        self.landed.extend(self.running.take());
    }

    /// The frames that came under an installation `of` names are revoked, the one that
    /// runs among them.
    fn revoke(&mut self, of: impl Fn(Stamp) -> bool) {
        for landed in &mut self.landed {
            landed.revoked |= landed.stamp.is_some_and(&of);
        }
        if let Some(running) = &mut self.running
            && running.stamp.is_some_and(&of)
        {
            running.revoked = true;
            running.ran_past = true;
        }
    }

    /// Whether a write of the pairwise key waits.
    fn writing(&mut self) -> bool {
        match station_flowing(&mut *self.engine).access_point() {
            PeerPlace::Linked(mut linked) => matches!(linked.key(), KeyPlace::Writing(_)),
            PeerPlace::Free(_) => false,
        }
    }

    fn apply(&mut self, action: Move) {
        match action {
            Move::Link => {
                self.left.links -= 1;
                self.link = Some(self.around.port.last_installed());
                receive::link_protected(&mut *self.engine, &mut self.around);
                let mut flowing = station_flowing(&mut *self.engine);
                let PeerPlace::Linked(mut linked) = flowing.access_point() else {
                    panic!("the access point is linked");
                };
                let pairwise = matches!(linked.key(), KeyPlace::Installed(_));
                let mut groups = self.engine.parts.0.groups.iter();
                if pairwise || groups.any(|group| group.live().is_some()) {
                    self.problems.push("K4 a new link found a key installed");
                }
            }
            Move::Unlink => {
                self.revoke(|_| true);
                self.asked = self.around.port.pairwise_installed();
                linked_gone(&mut *self.engine, &mut self.around);
                self.link = None;
            }
            Move::Install => {
                self.left.pairwise -= 1;
                self.came = match self.asked {
                    None => Came::First,
                    Some(_) => Came::AfterARemoval,
                };
                let _ = install_key(&mut *self.engine, &mut self.around, 1);
            }
            Move::Renew => {
                self.left.pairwise -= 1;
                self.came = Came::ByARenewal;
                let pairwise = self.around.port.pairwise_installed();
                self.asked = pairwise;
                // What the ring held is read as the renewal is asked, by the old key's
                // numbers: what is not read by then, and what runs, is late.
                super::renewal::renew(&mut *self.engine, &mut self.around);
                let out = self.landed.len() - self.around.port.ring_len();
                let read: Vec<Landed> = self.landed[..out].to_vec();
                self.revoke(|stamp| Some(stamp) == pairwise);
                self.landed[..out].copy_from_slice(&read);
            }
            Move::Remove => {
                let pairwise = self.around.port.pairwise_installed();
                self.asked = pairwise;
                self.revoke(|stamp| Some(stamp) == pairwise);
                let _ = remove_key(&mut *self.engine, &mut self.around);
            }
            Move::InstallGroup => {
                self.left.groups -= 1;
                // One of its ID that is installed goes.
                let pairwise = self.around.port.pairwise_installed();
                self.revoke(|stamp| Some(stamp) != pairwise);
                receive::group_key(
                    &mut *self.engine,
                    &mut self.around,
                    GROUP,
                    receive::GroupAsk::Install(0),
                );
            }
            Move::Begins => self.begin(Under::Pairwise),
            Move::BeginsGroup => self.begin(Under::Group),
            Move::Lands => self.land(),
            Move::Round => {
                let _ = self.engine.received(&mut self.around.turn());
            }
            Move::Sends => {
                self.left.chains -= 1;
                self.around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends => {
                let waited = self.writing();
                self.around.port.set_air(BEST_EFFORT, Air::Ack);
                let _ = self.engine.transmitted(&mut self.around.turn());
                self.around.port.set_air(BEST_EFFORT, Air::Hold);
                if waited && !self.writing() {
                    self.reached.push(Fact::WroteAtAChainsEnd);
                }
            }
        }
        self.check();
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("a chain is not sealed by the key it names");
        }
        for got in &self.around.net.received[self.read..] {
            let id = match got {
                Got::Copied(frame) => frame.last().copied(),
                Got::Lent(place) => self
                    .around
                    .port
                    .place_bytes(*place)
                    .and_then(|bytes| bytes.last().copied()),
            };
            let id = id.expect("a delivery names its frame");
            self.delivered.push(id);
            let landed = self.landed[usize::from(id) - 1];
            match (landed.stamp, self.link) {
                (Some(stamp), Some(link)) if stamp > link => {}
                _ => self
                    .problems
                    .push("K1 a frame of another link's installation was delivered"),
            }
            if landed.revoked {
                self.problems
                    .push("K2 a frame of a removed key was delivered");
            }
            self.reached.extend(landed.reaches);
            if self.left.links == 0 {
                self.reached.push(Fact::OnANewLink);
            }
        }
        self.read = self.around.net.received.len();
        // The network has done with them: their places are free again.
        self.around.net.lent.clear();
        // The ring is in the order the frames landed: those out of it are the
        // first ones.
        let out = self.landed.len() - self.around.port.ring_len();
        for (index, landed) in self.landed[..out].iter().enumerate() {
            let id = u8::try_from(index + 1).unwrap();
            if landed.stamp.is_some() && !landed.revoked && !self.delivered.contains(&id) {
                self.problems
                    .push("K3 a frame of the installed key was not delivered");
            }
        }
        if self.landed[..out].iter().any(|landed| landed.ran_past) {
            self.reached.push(Fact::RanPastItsKey);
        }
    }

    /// The state for merging: of the frames those still in the ring, as the
    /// properties will read them.
    fn key(&self) -> String {
        let out = self.landed.len() - self.around.port.ring_len();
        let ring: Vec<(bool, bool, bool)> = self.landed[out..]
            .iter()
            .chain(&self.running)
            .map(|landed| {
                (
                    landed.stamp.is_some(),
                    landed.revoked,
                    landed.stamp > self.link,
                )
            })
            .collect();
        std::format!(
            "{:?}|{ring:?}|{}|{}|{}",
            self.left,
            self.link.is_some(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

/// End the station's link.
fn linked_gone<'id>(
    engine: &mut StationEngine<'_, 'id, 8>,
    around: &mut Around<'id, StationModel>,
) {
    let mut flowing = station_flowing(engine);
    let PeerPlace::Linked(linked) = flowing.access_point() else {
        panic!("the access point is linked");
    };
    let _ = linked.unlink(&mut around.turn());
}

const BOUNDS: Bounds = Bounds {
    frames: 2,
    links: 2,
    pairwise: 2,
    groups: 1,
    chains: 1,
};
/// The same with a second key of the group.
const WIDE: Bounds = Bounds {
    groups: 2,
    ..BOUNDS
};

/// A path's end: the problems of its last step, the moves it leaves, the state, and
/// what the path reached.
struct Visit {
    problems: Vec<&'static str>,
    moves: Vec<Move>,
    key: String,
    reached: Vec<Fact>,
}

fn replay(bounds: Bounds, path: &[Move]) -> Visit {
    crate::model::running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let mut world = World::new(run, &mut slot, bounds);
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        Visit {
            moves: world.moves(),
            key: world.key(),
            problems: core::mem::take(&mut world.problems),
            reached: core::mem::take(&mut world.reached),
        }
    })
}

/// About three times what the bounds take today (49 373): a ceiling against
/// an explosion, never a pinned figure.
const CEILING: usize = 150_000;

/// Whatever the order of links, keys and rounds, the network gets a frame of
/// the current link's installations alone, and every one the engine read
/// while its key was good.
fn delivers_its_own_installations_alone(bounds: Bounds, reach: Reach) {
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(&'static str, String)> = Vec::new();
    let mut ahead = std::collections::VecDeque::from([Vec::new()]);
    let mut nodes = 0_usize;
    let mut missing: Vec<Fact> = MUST.to_vec();
    while let Some(path) = ahead.pop_front() {
        let visit = replay(bounds, &path);
        missing.retain(|fact| !visit.reached.contains(fact));
        for problem in visit.problems {
            if !found.iter().any(|(seen, _)| *seen == problem) {
                found.push((problem, std::format!("{path:?}")));
            }
        }
        if !seen.insert(visit.key) {
            continue;
        }
        nodes += 1;
        assert!(nodes <= CEILING, "the search passed its ceiling");
        if !reach.goes_on(path.len()) {
            continue;
        }
        for action in visit.moves {
            let mut child = path.clone();
            child.push(action);
            ahead.push_back(child);
        }
    }
    std::println!("key search: {nodes} states");
    assert!(found.is_empty(), "{found:?}");
    assert!(missing.is_empty(), "the search did not reach {missing:?}");
}

/// The short run has every order of the first 9 moves.
#[test]
fn every_order_of_links_and_keys_delivers_its_own_installations_alone() {
    delivers_its_own_installations_alone(BOUNDS, Reach::Moves(9));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn every_order_of_links_and_keys_at_the_wide_bounds() {
    delivers_its_own_installations_alone(WIDE, Reach::Whole);
}
