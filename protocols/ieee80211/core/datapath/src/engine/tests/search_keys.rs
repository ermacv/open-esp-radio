//! Every order of a station's links and keys against the ring: a link made
//! and ended, its pairwise and its group key installed and removed, frames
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

use super::*;
use oer_protocols_ieee80211_testing_model::{Stamp, StationModel};
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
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
    Remove,
    InstallGroup,
    RemoveGroup,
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

/// What the world knows of a frame that landed, its id the index and one.
#[derive(Clone, Copy, Debug)]
struct Landed {
    stamp: Option<Stamp>,
    /// Whether its key's removal is asked, or its link ended: the hardware
    /// decrypts under a key until its removal is written.
    revoked: bool,
}

struct World<'w, 'id> {
    engine: &'w mut StationEngine<'id, 8>,
    around: Around<'id, StationModel>,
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
    problems: Vec<&'static str>,
}

const GROUP: u8 = 1;

impl<'w, 'id> World<'w, 'id> {
    fn new(
        run: Running<'id, StationModel>,
        slot: &'w mut MaybeUninit<StationEngine<'id, 8>>,
        left: Bounds,
    ) -> Self {
        let (engine, mut around) = station(run, slot, 8, 8, HOUR);
        around.net.lend_limit = 8;
        // A unit a round: what landed may wait in the ring.
        around.port.set_frontier(1);
        linked_gone(engine, &mut around);
        Self {
            engine,
            around,
            left,
            landed: Vec::new(),
            running: None,
            delivered: Vec::new(),
            read: 0,
            link: None,
            asked: None,
            problems: Vec::new(),
        }
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        let on_air = self.around.port.state().on_air;
        let mut flowing = station_flowing(&mut *self.engine);
        match flowing.peer(ACCESS_POINT) {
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
                        if self.left.chains > 0 && !on_air {
                            moves.push(Move::Sends);
                        }
                    }
                    KeyPlace::Empty(_) | KeyPlace::Writing(_) => {}
                }
                match linked.group_key(GroupKeyId::new(GROUP).unwrap()) {
                    GroupKeyPlace::Empty(_) if self.left.groups > 0 => {
                        moves.push(Move::InstallGroup);
                    }
                    GroupKeyPlace::Installed(_) => moves.push(Move::RemoveGroup),
                    GroupKeyPlace::Empty(_) | GroupKeyPlace::Full => {}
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
        if self.around.port.ring_len() > 0 {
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
                let made = BOUNDS.pairwise - self.left.pairwise;
                receive::ciphered(&plain, 200 - 40 * made + id)
            }
            Under::Group => {
                let made = BOUNDS.groups - self.left.groups;
                receive::to_all(&plain, 200 - 40 * made + id, GROUP)
            }
        };
        let stamp = self.around.port.begin_protected(&frame, receive::meta());
        self.running = Some(Landed {
            stamp,
            revoked: stamp.is_some() && stamp == self.asked,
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
        for landed in self.landed.iter_mut().chain(&mut self.running) {
            landed.revoked |= landed.stamp.is_some_and(&of);
        }
    }

    fn apply(&mut self, action: Move) {
        match action {
            Move::Link => {
                self.left.links -= 1;
                self.link = Some(self.around.port.last_installed());
                receive::link_protected(&mut *self.engine, &mut self.around);
                let mut flowing = station_flowing(&mut *self.engine);
                let PeerPlace::Linked(mut linked) = flowing.peer(ACCESS_POINT) else {
                    panic!("the access point is linked");
                };
                let pairwise = matches!(linked.key(), KeyPlace::Installed(_));
                let group = matches!(
                    linked.group_key(GroupKeyId::new(GROUP).unwrap()),
                    GroupKeyPlace::Installed(_)
                );
                if pairwise || group {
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
                let _ = install_key(&mut *self.engine, &mut self.around, 1);
            }
            Move::Remove => {
                let pairwise = self.around.port.pairwise_installed();
                self.asked = pairwise;
                self.revoke(|stamp| Some(stamp) == pairwise);
                let _ = remove_key(&mut *self.engine, &mut self.around);
            }
            Move::InstallGroup => {
                self.left.groups -= 1;
                receive::group_key(
                    &mut *self.engine,
                    &mut self.around,
                    GROUP,
                    receive::GroupAsk::Install(0),
                );
            }
            Move::RemoveGroup => {
                let pairwise = self.around.port.pairwise_installed();
                self.revoke(|stamp| Some(stamp) != pairwise);
                receive::group_key(
                    &mut *self.engine,
                    &mut self.around,
                    GROUP,
                    receive::GroupAsk::Remove,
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
                self.around.port.set_air(BEST_EFFORT, Air::Ack);
                let _ =
                    self.engine
                        .transmitted(TxFacts::DUE, Signal::Quiet, &mut self.around.turn());
                self.around.port.set_air(BEST_EFFORT, Air::Hold);
            }
        }
        self.check();
    }

    fn check(&mut self) {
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
fn linked_gone<'id>(engine: &mut StationEngine<'id, 8>, around: &mut Around<'id, StationModel>) {
    let mut flowing = station_flowing(engine);
    let PeerPlace::Linked(linked) = flowing.peer(ACCESS_POINT) else {
        panic!("the access point is linked");
    };
    let _ = linked.unlink(&mut around.turn());
}

const BOUNDS: Bounds = Bounds {
    frames: 2,
    links: 2,
    pairwise: 2,
    groups: 2,
    chains: 1,
};

fn replay(path: &[Move]) -> (Vec<&'static str>, Vec<Move>, String) {
    crate::model::running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let mut world = World::new(run, &mut slot, BOUNDS);
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        let moves = world.moves();
        (core::mem::take(&mut world.problems), moves, world.key())
    })
}

/// About three times what the bounds take today (41 475): a ceiling against
/// an explosion, never a pinned figure.
const CEILING: usize = 125_000;

/// Whatever the order of links, keys and rounds, the network gets a frame of
/// the current link's installations alone, and every one the engine read
/// while its key was good.
#[test]
fn every_order_of_links_and_keys_delivers_its_own_installations_alone() {
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(&'static str, String)> = Vec::new();
    let mut stack: Vec<Vec<Move>> = std::vec![Vec::new()];
    let mut nodes = 0_usize;
    while let Some(path) = stack.pop() {
        let (problems, moves, key) = replay(&path);
        for problem in problems {
            if !found.iter().any(|(seen, _)| *seen == problem) {
                found.push((problem, std::format!("{path:?}")));
            }
        }
        if !seen.insert(key) {
            continue;
        }
        nodes += 1;
        assert!(nodes <= CEILING, "the search passed its ceiling");
        for action in moves {
            let mut child = path.clone();
            child.push(action);
            stack.push(child);
        }
    }
    std::println!("key search: {nodes} states");
    assert!(found.is_empty(), "{found:?}");
}
