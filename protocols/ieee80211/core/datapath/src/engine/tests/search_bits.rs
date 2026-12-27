//! Every order of the ends of a station's chains with a recipient that says more than it received: its
//! scoreboard has bits of numbers that did not go yet, and somebody moves its window with a
//! BlockAckReq in our name.
//!
//! - `H1`: an MSDU that the recipient never took is told as lost, or goes again; but one whose old bit
//!   no BlockAck showed before it went, which nobody can tell from a true one;
//! - `H2`: every MSDU ends;
//! - `H3`: once a report said where the recipient's window begins, no frame has a number before it.

use super::search_both::{Reach, Visit, search};
use super::*;
use crate::events::Overstated;
use oer_protocols_ieee80211_contracts_lower_mac::BlockAckReport;
use std::collections::BTreeSet;

const MSDUS: u32 = 5;
/// Chains that the recipient did not take whole.
const LOSSES: u8 = 2;
const LOSSES_WIDE: u8 = 3;
const WINDOW: u16 = 4;
/// How far past the next number the stranger moves the window.
const JUMP: u16 = 9;
/// The one instant of the world.
const NOW: u64 = 1_000;

/// The numbers whose bits the recipient has of long ago, behind the first.
const OLD: [&[u16]; 4] = [&[], &[2], &[3], &[2, 4]];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    Offer,
    /// The chain on the air ends: the recipient received the frames of these positions.
    Ends(u8),
    /// Somebody moves the recipient's window past all that went.
    Jump,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// A frame whose bit was old was lost and went again.
    AnOldBitWasLost,
    /// A doubted frame went alone with others behind it.
    WentAlone,
    /// Behind the doubted ones an aggregate went.
    AggregatesAgain,
    /// The numbers went on behind a jump.
    Jumped,
}

struct World<'w, 'id> {
    engine: &'w mut StationEngine<'w, 'id, 8>,
    around: Around<'id, StationModel>,
    first: u16,
    old: &'static [u16],
    /// Where the recipient's window begins, and what it took.
    window: u16,
    took: BTreeSet<u32>,
    received: BTreeSet<u16>,
    /// The old bits that a BlockAck showed before their frames went.
    shown: BTreeSet<u16>,
    offered: u32,
    losses: u8,
    jumped: bool,
    /// The start that a report told.
    told: Option<u16>,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

fn number(mpdu: &[u8]) -> u16 {
    u16::from_le_bytes([mpdu[22], mpdu[23]]) >> 4
}

const fn ahead(from: u16, to: u16) -> u16 {
    to.wrapping_sub(from) & 0xfff
}

impl World<'_, '_> {
    /// The start of the BlockAckReq that is on the air.
    fn asked(&self) -> Option<u16> {
        if self.around.port.air(TxContender::Category(BEST_EFFORT)) == HardwareIs::Free {
            return None;
        }
        let went = &self.around.port.published().last().unwrap().frames[0];
        (went[0] == 0x84).then(|| u16::from_le_bytes([went[18], went[19]]) >> 4)
    }

    /// The numbers and the MSDUs of the chain on the air; none of a BlockAckReq.
    fn on_air(&self) -> Option<Vec<(u16, u32)>> {
        if self.around.port.air(TxContender::Category(BEST_EFFORT)) == HardwareIs::Free {
            return None;
        }
        if self.asked().is_some() {
            return Some(Vec::new());
        }
        let went = self.around.port.published().last().unwrap();
        let frames = went.frames.iter();
        Some(
            frames
                .map(|mpdu| (number(mpdu), named(mpdu).unwrap()))
                .collect(),
        )
    }

    /// The newest number that went.
    fn newest(&self) -> u16 {
        let went = self.around.port.published().iter();
        let frames = went
            .flat_map(|went| &went.frames)
            .filter(|frame| frame[0] != 0x84);
        frames
            .map(|frame| number(frame))
            .max_by_key(|number| ahead(self.first, *number))
            .unwrap()
    }

    fn waits(&self) -> BTreeSet<u32> {
        let mut waits: BTreeSet<_> = laid(&self.around).into_iter().collect();
        waits.extend(self.around.net.offered());
        waits
    }

    fn lost(&self) -> usize {
        let lost = |event: &&Event| matches!(event, Event::Lost(_));
        self.around.seen.0.iter().filter(lost).count()
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        if self.offered < MSDUS {
            moves.push(Move::Offer);
        }
        if let Some(chain) = self.on_air() {
            let whole = (1_u8 << chain.len().max(1)) - 1;
            let least = if self.losses > 0 { 0 } else { whole };
            moves.extend((least..=whole).map(Move::Ends));
            if !self.jumped && self.old.is_empty() && !chain.is_empty() {
                moves.push(Move::Jump);
            }
        }
        moves
    }

    fn apply(&mut self, action: Move) {
        self.around.micros = NOW;
        match action {
            Move::Offer => {
                self.offered += 1;
                let up0 = WmmUserPriority::UP0;
                self.around.net.offer(self.offered, up0, DESTINATION);
                let _ = self.engine.offered(&mut self.around.turn());
            }
            Move::Ends(received) => self.ends(received),
            Move::Jump => {
                self.jumped = true;
                let last = self.on_air().unwrap().last().unwrap().0;
                self.window = last.wrapping_add(1 + JUMP) & 0xfff;
            }
        }
        while self.engine.round(&mut self.around.turn()) == Rest::Round {}
        self.check();
    }

    fn ends(&mut self, received: u8) {
        let frames = self.on_air().unwrap().len().max(1);
        if u32::try_from(frames).unwrap() != received.count_ones() {
            self.losses = self.losses.saturating_sub(1);
        }
        if let Some(start) = self.asked() {
            if received != 0 && ahead(self.window, start) < 2_048 {
                self.window = start;
            }
            let air = if received == 0 { Air::NoAck } else { Air::Ack };
            self.around.port.set_air(BEST_EFFORT, air);
            let _ = self.engine.transmitted(&mut self.around.turn());
            self.around.port.set_air(BEST_EFFORT, Air::Hold);
            return;
        }
        let chain = self.on_air().unwrap();
        let (waited, lost) = (self.waits(), self.lost());
        for (position, (number, id)) in chain.iter().enumerate() {
            // What lies before its window it drops.
            if received & 1 << position != 0 && ahead(self.window, *number) < 2_048 {
                self.took.insert(*id);
                self.received.insert(*number);
            }
        }
        let first = chain[0].0;
        let start = if ahead(self.window, first) < 2_048 {
            first
        } else {
            self.window
        };
        let old = self
            .old
            .iter()
            .map(|at| self.first.wrapping_add(*at) & 0xfff);
        let bits = self.received.iter().copied().chain(old);
        let bitmap = bits
            .map(|number| ahead(start, number))
            .filter(|at| *at < 64)
            .fold(0, |bitmap, at| bitmap | 1_u64 << at);
        let air = if received == 0 { Air::NoAck } else { Air::Ack };
        self.around.port.set_air(BEST_EFFORT, air);
        if chain.len() > 1 {
            let start = SequenceNumber::new(start).unwrap();
            self.around.port.report(BlockAckReport::new(start, bitmap));
            let last = self.newest();
            let early = self
                .old
                .iter()
                .map(|at| self.first.wrapping_add(*at) & 0xfff);
            let shown = early.filter(|number| (1..2_048).contains(&ahead(last, *number)));
            if received != 0 {
                self.shown.extend(shown);
            }
            if received != 0 && ahead(self.window, first) >= 2_048 {
                self.told = Some(self.window);
            }
        }
        let _ = self.engine.transmitted(&mut self.around.turn());
        self.around.port.set_air(BEST_EFFORT, Air::Hold);
        let ended: Vec<_> = waited.difference(&self.waits()).copied().collect();
        let untaken = ended.iter().filter(|id| !self.took.contains(id)).count();
        // A single that the recipient acknowledged behind its window is gone for it: its Ack says
        // that it was received, and nothing more.
        let acknowledged = chain.len() == 1 && received != 0;
        let unknown = |(position, (number, _)): (usize, &(u16, u32))| {
            let old = self.old.contains(&ahead(self.first, *number));
            chain.len() > 1 && old && !self.shown.contains(number) && received & 1 << position == 0
        };
        let unknown = chain.iter().enumerate().filter(|frame| unknown(*frame));
        if untaken > self.lost() - lost + usize::from(acknowledged) + unknown.count() {
            self.problems
                .push("H1 an MSDU that nobody took is told as delivered");
        }
        for (position, (number, id)) in chain.iter().enumerate() {
            let old = self.old.contains(&ahead(self.first, *number));
            if old && received & 1 << position == 0 && self.waits().contains(id) {
                self.reached.push(Fact::AnOldBitWasLost);
            }
        }
    }

    fn check(&mut self) {
        let old = |number: u16| self.old.contains(&ahead(self.first, number));
        if let Some(chain) = self.on_air().filter(|chain| !chain.is_empty()) {
            let behind = laid(&self.around).len() > chain.len();
            if chain.len() == 1 && old(chain[0].0) && behind {
                self.reached.push(Fact::WentAlone);
            }
            let last = self
                .old
                .last()
                .is_some_and(|last| ahead(self.first, chain[0].0) > *last);
            if chain.len() > 1 && last {
                self.reached.push(Fact::AggregatesAgain);
            }
            if let Some(start) = self.told {
                if chain
                    .iter()
                    .any(|(number, _)| ahead(start, *number) >= 2_048)
                {
                    self.problems
                        .push("H3 a frame has a number that its recipient passed");
                }
                self.reached.push(Fact::Jumped);
            }
        }
        if self.on_air().is_none() && !self.waits().is_empty() {
            self.problems.push("H2 an MSDU waits beside a free queue");
        }
    }

    fn key(&self) -> std::string::String {
        std::format!(
            "{}|{:?}|{:?}|{:?}|{}|{}|{}|{}",
            self.losses,
            (self.window, &self.took, &self.received, &self.shown),
            (self.offered, self.jumped),
            self.told,
            self.lost(),
            self.around.net.key(),
            self.engine.key(),
            self.around.port.state_key()
        )
    }
}

fn replay((old, losses): (&'static [u16], u8), path: &[Move]) -> Visit<Move, Fact> {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::uninit();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        let mut first = 0;
        linked(&mut *engine, |peer| {
            agree(peer, WmmUserPriority::UP0, WINDOW, &mut around);
        });
        if let Some(window) =
            engine
                .parts
                .0
                .plane
                .window(crate::names::QueueOf::alone(QueueId::new(
                    ACCESS_POINT,
                    WmmUserPriority::UP0,
                )))
        {
            first = window.head.get();
        }
        let mut world = World {
            engine,
            around,
            first,
            old,
            window: first,
            took: BTreeSet::new(),
            received: BTreeSet::new(),
            shown: BTreeSet::new(),
            offered: 0,
            losses,
            jumped: false,
            told: None,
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

fn over(losses: u8, ceiling: usize, reach: Reach) {
    let lost = [Fact::AnOldBitWasLost, Fact::WentAlone];
    let all = [
        Fact::AnOldBitWasLost,
        Fact::WentAlone,
        Fact::AggregatesAgain,
    ];
    for (old, must) in OLD
        .into_iter()
        .zip([&[Fact::Jumped][..], &all, &lost, &lost])
    {
        search("early bits", ceiling, must, reach, |path| {
            replay((old, losses), path)
        });
    }
}

/// The short run has every order of the first 9 moves.
#[test]
fn search_every_order_of_a_recipient_that_says_more_than_it_received() {
    over(LOSSES, 12_000, Reach::Moves(9));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_every_order_of_a_recipient_that_says_more_at_the_wide_bounds() {
    over(LOSSES_WIDE, 60_000, Reach::Whole);
}

/// What a BlockAck says beyond what went is told with its size.
#[test]
fn a_blockack_that_says_too_much_is_told() {
    let told = |old: &'static [u16], path: &[Move]| {
        running::<StationModel, _>(|run| {
            let mut slot = MaybeUninit::uninit();
            let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
            linked(&mut *engine, |peer| {
                agree(peer, WmmUserPriority::UP0, WINDOW, &mut around);
            });
            let mut world = World {
                engine,
                around,
                first: 0,
                old,
                window: 0,
                took: BTreeSet::new(),
                received: BTreeSet::new(),
                shown: BTreeSet::new(),
                offered: 0,
                losses: LOSSES,
                jumped: false,
                told: None,
                reached: Vec::new(),
                problems: Vec::new(),
            };
            for action in path {
                world.apply(*action);
            }
            let events = world.around.seen.0.iter();
            events
                .filter_map(|event| match event {
                    Event::Overstated(what) => Some(*what),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    use Move::{Ends, Jump, Offer};
    // The first goes alone, 1 and 2 together: a BlockAck of theirs has the bits of 5 and 7.
    let path = [Offer, Offer, Offer, Ends(1), Ends(3)];
    assert_eq!(told(&[5, 7], &path), [Overstated::Bits(2)]);
    assert!(told(&[], &path).is_empty());
    let path = [Offer, Offer, Offer, Ends(1), Jump, Ends(3)];
    assert_eq!(told(&[], &path), [Overstated::Window(1 + JUMP)]);
}
