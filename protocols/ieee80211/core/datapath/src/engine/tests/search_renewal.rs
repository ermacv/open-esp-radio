//! Every order of a key's renewal beside a network that answers a grant later: MSDUs offered,
//! grants answered, chains that end or miss, and new keys, under an agreement.
//!
//! - `N1`: under one key a packet number is one frame's: it goes again with a retry of it alone
//!   (IEEE Std 802.11-2020, 12.5.3.3);
//! - `N2`: the frames of a chain have rising numbers, as they have rising Sequence Numbers;
//! - `N3`: a renewal loses no frame and turns none back;
//! - `N4`: nothing waits beside a free queue, no write of a key and no answer outstanding.

use super::renewal::{ends, renew, sent};
use super::search_both::{Reach, Visit, search};
use super::*;
use std::collections::BTreeMap;

const OFFERS: u32 = 4;
const LOSSES: u8 = 1;
const RENEWALS: u8 = 2;
/// The one instant of the world: no MSDU ends by its age, and when it was laid is history.
const NOW: u64 = 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    Offers,
    /// The network answers its oldest grant.
    Answers,
    /// The chain on the air ends, delivered or missed.
    Ends(bool),
    Renews,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// A buffer was with the network as the key's renewal was asked.
    AskedOverAGrant,
    /// The network answered it while the write waited for the air.
    AnsweredAsItWaited,
    /// And after the new key was installed.
    AnsweredUnderTheNext,
    /// A frame that went under one key went again under the next.
    WentAgainUnderTheNext,
}

const MUST: [Fact; 4] = [
    Fact::AskedOverAGrant,
    Fact::AnsweredAsItWaited,
    Fact::AnsweredUnderTheNext,
    Fact::WentAgainUnderTheNext,
];

struct World<'w, 'id> {
    engine: &'w mut StationEngine<'w, 'id, 8>,
    around: Around<'id, StationModel>,
    offered: u32,
    losses: u8,
    renewals: u8,
    /// Whether a grant that was out as a renewal was asked is out yet.
    over: bool,
    read: usize,
    /// The keys written as the last chain was read.
    keys: usize,
    /// Under the installed key, the Sequence Number each packet number went with.
    numbers: BTreeMap<u8, u16>,
    /// The Sequence Numbers sent under an earlier key and not since.
    earlier: Vec<u16>,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl World<'_, '_> {
    fn on_air(&self) -> bool {
        self.around.port.state().on_air
    }

    fn moves(&mut self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.offered < OFFERS {
            moves.push(Move::Offers);
        }
        if !self.around.net.held.is_empty() {
            moves.push(Move::Answers);
        }
        if self.on_air() {
            moves.push(Move::Ends(true));
            if self.losses > 0 {
                moves.push(Move::Ends(false));
            }
        }
        if self.renewals > 0 && !key_waits(&mut *self.engine) {
            moves.push(Move::Renews);
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        match action {
            Move::Offers => {
                self.offered += 1;
                let id = self.offered;
                self.around.net.offer(id, WmmUserPriority::UP0, DESTINATION);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Answers => {
                if core::mem::take(&mut self.over) {
                    self.reached.push(if key_waits(&mut *self.engine) {
                        Fact::AnsweredAsItWaited
                    } else {
                        Fact::AnsweredUnderTheNext
                    });
                }
                self.around.net.answer_oldest();
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends(delivered) => {
                self.losses -= u8::from(!delivered);
                let air = if delivered { Air::Ack } else { Air::NoAck };
                ends(&mut *self.engine, &mut self.around, air);
            }
            Move::Renews => {
                self.renewals -= 1;
                if !self.around.net.held.is_empty() {
                    self.over = true;
                    self.reached.push(Fact::AskedOverAGrant);
                }
                renew(&mut *self.engine, &mut self.around);
            }
        }
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        self.check();
    }

    fn check(&mut self) {
        if !self.around.port.counts().sealed_well() {
            self.problems
                .push("a chain is not sealed by the key it names");
        }
        // A key is written while no chain is out, so what goes in the step goes behind it.
        let keys = key_ends(&self.around).len();
        if keys != self.keys {
            self.keys = keys;
            self.earlier.extend(self.numbers.values());
            self.numbers.clear();
        }
        for went in &self.around.port.published()[self.read..] {
            let mut last = None;
            for frame in &went.frames {
                let (sequence, number, ..) = sent(frame);
                if last.is_some_and(|last| last >= number) {
                    self.problems.push("N2 a chain's numbers do not rise");
                }
                last = Some(number);
                if *self.numbers.entry(number).or_insert(sequence) != sequence {
                    self.problems
                        .push("N1 two frames went with one number of a key");
                }
                if self.earlier.contains(&sequence) {
                    self.reached.push(Fact::WentAgainUnderTheNext);
                    self.earlier.retain(|earlier| *earlier != sequence);
                }
            }
        }
        self.read = self.around.port.published().len();
        if !self
            .around
            .seen
            .0
            .iter()
            .all(|event| matches!(event, Event::Settled(_)))
        {
            self.problems.push("N3 a frame was lost");
        }
        let waits = !laid(&self.around).is_empty() || !self.around.net.offered().is_empty();
        if waits
            && !self.on_air()
            && self.around.net.held.is_empty()
            && !key_waits(&mut *self.engine)
        {
            self.problems.push("N4 work waits beside a free queue");
        }
    }

    fn key(&self) -> std::string::String {
        // Of the numbers the last stands for all: the next is above it.
        let last = self.numbers.last_key_value();
        std::format!(
            "{:?}|{last:?}|{:?}|{}|{}|{}",
            (self.offered, self.losses, self.renewals, self.over),
            self.earlier,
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
        linked(engine, |peer| {
            agree(peer, WmmUserPriority::UP0, 8, &mut around)
        });
        super::lists::transmissions(engine, 8);
        around.net.pace = Pace::Later;
        let keys = key_ends(&around).len();
        let mut world = World {
            engine,
            around,
            offered: 0,
            losses: LOSSES,
            renewals: RENEWALS,
            over: false,
            read: 0,
            keys,
            numbers: BTreeMap::new(),
            earlier: Vec::new(),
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

/// Whenever a key is renewed, and whenever the network answers, each number is one frame's
/// under its key and no frame is lost for it.
fn a_renewal_beside_a_late_network_as_far_as(reach: Reach) {
    search(
        "a renewal beside a late network",
        60_000,
        &MUST,
        reach,
        replay,
    );
}

/// The short run has every order of the first 9 moves.
#[test]
fn search_every_order_of_a_renewal_beside_a_late_network() {
    a_renewal_beside_a_late_network_as_far_as(Reach::Moves(9));
}

#[test]
#[ignore = "the full run"]
fn search_every_order_of_a_renewal_beside_a_late_network_whole() {
    a_renewal_beside_a_late_network_as_far_as(Reach::Whole);
}
