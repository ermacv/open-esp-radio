//! Every order of a sealed link's key beside chains of two access categories: MSDUs offered,
//! chains that end or miss, and the key removed, installed again and renewed.
//!
//! The search of a station's sections ([`super::search`]) runs on an open link, where no key
//! seals a chain; here each chain is sealed, and two hardware queues can carry one at once, so
//! that a key's write which waits for one of them alone is made under the other.
//!
//! - `S1`: a chain goes under the key whose number its frames have, no key is written under a
//!   chain that it sealed, and no number of a key goes with two frames
//!   ([`sealed_well`](oer_protocols_ieee80211_testing_model::Counts::sealed_well));
//! - `S2`: nothing goes on the air between a key's removal and the next one's installation, nor
//!   while a write waits;
//! - `S3`: nothing waits beside a free queue under a key that stays.

use super::renewal::renew;
use super::search_both::{Reach, Visit, search};
use super::*;

const OFFERS: u8 = 3;
const LOSSES: u8 = 1;
const WRITES: u8 = 3;
/// The one instant of the world: no MSDU ends by its age, and when it was laid is history.
const NOW: u64 = 1_000;

/// The two hardware queues, each with the priority of its data.
const QUEUES: [(WmmAccessCategory, WmmUserPriority); 2] = [
    (WmmAccessCategory::BestEffort, WmmUserPriority::UP0),
    (WmmAccessCategory::Voice, WmmUserPriority::UP6),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// The network offers an MSDU of this queue.
    Offers(usize),
    /// The chain on this queue's air ends, delivered or missed.
    Ends(usize, bool),
    Installs,
    Removes,
    Renews,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// Two chains were on the air as a key's removal or renewal was asked, and as the first of
    /// them ended the key was not written yet.
    OneEndedAndTheWriteWaits,
    /// It was as the second ended.
    WrittenAtTheLastEnd,
    /// A frame that was laid under a key went under the next.
    WentUnderTheNext,
    /// A chain went under a key installed in the place of a removed one.
    WentAfterARemoval,
}

const MUST: [Fact; 4] = [
    Fact::OneEndedAndTheWriteWaits,
    Fact::WrittenAtTheLastEnd,
    Fact::WentUnderTheNext,
    Fact::WentAfterARemoval,
];

/// The writes of a key that the world asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wrote {
    /// The first key's installation alone, before the search.
    Nothing,
    /// The key was removed, and the next one is not installed.
    Removed,
    /// Another was installed after a removal.
    InstalledAgain,
}

struct World<'w, 'id> {
    engine: &'w mut StationEngine<'w, 'id, 8>,
    around: Around<'id, StationModel>,
    offered: u8,
    losses: u8,
    writes: u8,
    wrote: Wrote,
    /// The keys' ends told so far.
    told: usize,
    /// The chains read so far.
    read: usize,
    /// The MSDUs that lay as the key was last written.
    laid_before: Vec<u32>,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl World<'_, '_> {
    fn on_air(&self, queue: usize) -> bool {
        self.around.port.air(TxContender::Category(QUEUES[queue].0)) != HardwareIs::Free
    }

    fn installed(&mut self) -> bool {
        let mut installed = false;
        linked(&mut *self.engine, |peer| {
            installed = matches!(peer.key(), KeyPlace::Installed(_));
        });
        installed
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        for queue in 0..QUEUES.len() {
            if self.offered < OFFERS {
                moves.push(Move::Offers(queue));
            }
            if self.on_air(queue) {
                moves.push(Move::Ends(queue, true));
                if self.losses > 0 {
                    moves.push(Move::Ends(queue, false));
                }
            }
        }
        if self.writes > 0 && !key_waits(&mut *self.engine) {
            if self.installed() {
                moves.extend([Move::Removes, Move::Renews]);
            } else {
                moves.push(Move::Installs);
            }
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        let waited = key_waits(&mut *self.engine);
        let chains = (0..QUEUES.len())
            .filter(|queue| self.on_air(*queue))
            .count();
        match action {
            Move::Offers(queue) => {
                self.offered += 1;
                let id = u32::from(self.offered);
                self.around.net.offer(id, QUEUES[queue].1, DESTINATION);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends(queue, delivered) => {
                self.losses -= u8::from(!delivered);
                let air = if delivered { Air::Ack } else { Air::NoAck };
                self.around.port.set_air(QUEUES[queue].0, air);
                let _ = self.engine.transmitted(&mut self.around.turn());
                self.around.port.set_air(QUEUES[queue].0, Air::Hold);
            }
            Move::Installs => {
                self.writes -= 1;
                let _ = install_key(&mut *self.engine, &mut self.around, self.writes);
            }
            Move::Removes => {
                self.writes -= 1;
                let _ = remove_key(&mut *self.engine, &mut self.around);
            }
            Move::Renews => {
                self.writes -= 1;
                renew(&mut *self.engine, &mut self.around);
            }
        }
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        let waits = key_waits(&mut *self.engine);
        if waited && matches!(action, Move::Ends(..)) {
            self.reached.push(match (chains, waits) {
                (1, false) => Fact::WrittenAtTheLastEnd,
                _ => Fact::OneEndedAndTheWriteWaits,
            });
        }
        self.check(waits);
    }

    fn check(&mut self, waits: bool) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("S1 a chain is not sealed by the key and the numbers it names");
        }
        let written = key_ends(&self.around).len() != self.told;
        for end in &key_ends(&self.around)[self.told..] {
            self.wrote = match (end, self.wrote) {
                (KeyWritten::Removed, _) => Wrote::Removed,
                (KeyWritten::Installed, Wrote::Removed) => Wrote::InstalledAgain,
                (KeyWritten::Installed, wrote) => wrote,
            };
        }
        self.told = key_ends(&self.around).len();
        let went = &self.around.port.published()[self.read..];
        if !went.is_empty() {
            if self.wrote == Wrote::Removed || waits {
                self.problems
                    .push("S2 a chain went without a key, or while a write waited");
            }
            if self.wrote == Wrote::InstalledAgain {
                self.reached.push(Fact::WentAfterARemoval);
            }
            let ids: Vec<u32> = went
                .iter()
                .flat_map(|went| went.frames.iter().filter_map(|frame| named(frame)))
                .collect();
            if ids.iter().any(|id| self.laid_before.contains(id)) {
                self.reached.push(Fact::WentUnderTheNext);
            }
        }
        self.read = self.around.port.published().len();
        // What lies and is not on the air goes on under the key of the write that waits.
        let laid = laid(&self.around);
        if waits {
            self.laid_before = laid.clone();
        } else if written || self.wrote == Wrote::Removed {
            self.laid_before.retain(|id| laid.contains(id));
        } else {
            self.laid_before.clear();
        }
        if waits || self.wrote == Wrote::Removed {
            return;
        }
        for (category, _) in QUEUES {
            let lies = !self.around.port.mpdus(category).is_empty();
            if lies && self.around.port.air(TxContender::Category(category)) == HardwareIs::Free {
                self.problems.push("S3 work waits beside a free queue");
            }
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{}|{}|{}",
            (self.offered, self.losses, self.writes, self.wrote),
            self.laid_before,
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay(path: &[Move]) -> Visit<Move, Fact> {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around) = station(run, &mut slot, 2, 8, HOUR);
        super::receive::protect(engine, &mut around);
        super::lists::transmissions(engine, 8);
        for (category, _) in QUEUES {
            around.port.set_air(category, Air::Hold);
        }
        let told = key_ends(&around).len();
        let mut world = World {
            engine,
            around,
            offered: 0,
            losses: LOSSES,
            writes: WRITES,
            wrote: Wrote::Nothing,
            told,
            read: 0,
            laid_before: Vec::new(),
            reached: Vec::new(),
            problems: Vec::new(),
        };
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

/// Whichever of two queues ends first, a key is written behind the last chain that it seals, and
/// what waited goes under the next one's numbers.
fn a_key_beside_two_queues_as_far_as(reach: Reach) {
    search("a key beside two queues", 60_000, &MUST, reach, replay);
}

/// The short run has every order of the first 7 moves.
#[test]
fn search_every_order_of_a_key_beside_two_queues() {
    a_key_beside_two_queues_as_far_as(Reach::Moves(7));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_a_key_beside_two_queues_whole() {
    a_key_beside_two_queues_as_far_as(Reach::Whole);
}
