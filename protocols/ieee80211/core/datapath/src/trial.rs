//! TRIAL (tasks/701, the third trial, not for merge): the engine's side of
//! one queue's chains. The engine keeps its book by position, as on main:
//! what it needs of a frame at its end (the MSDU and the sequence number)
//! it finds at the frame's position in the chain the port names. The
//! port's device keeps nothing of the engine's.

use oer_portable_bounded::Length;
use oer_protocols_ieee80211_contracts_port::data::FrameSet;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, CHAIN, EmptyNext, EndedChain, FreeAir, NextNow, OnAirChain, OneQueuePort, Position,
    QueueNow, Settled,
};

/// What the engine needs of a frame when it ends: the MSDU it carried and
/// the sequence number it went with.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InFlight {
    /// The MSDU's number in the engine's intake.
    pub msdu: u16,
    /// The sequence number the frame went with.
    pub sequence: u16,
}

/// The engine's facts of one chain, by position.
#[derive(Clone, Copy, Debug)]
pub struct Flights {
    frames: [InFlight; CHAIN],
    length: Length<CHAIN>,
}

impl Flights {
    /// No frame.
    pub const EMPTY: Self = Self {
        frames: [InFlight {
            msdu: 0,
            sequence: 0,
        }; CHAIN],
        length: Length::constant::<0>(),
    };

    /// Each frame with its position, in the chain's order.
    pub fn entries(&self) -> impl Iterator<Item = (Position, InFlight)> {
        Position::every()
            .into_iter()
            .zip(self.frames)
            .take(self.length.get())
    }

    /// The chain's frames.
    pub const fn len(&self) -> usize {
        self.length.get()
    }

    /// Whether the chain holds no frame.
    pub const fn is_empty(&self) -> bool {
        self.length.get() == 0
    }

    /// `flight` after the last; `false` when the chain holds [`CHAIN`].
    fn push(&mut self, flight: InFlight) -> bool {
        let at = self.length.get();
        let (Some(slot), Ok(length)) = (self.frames.get_mut(at), Length::new(at.saturating_add(1)))
        else {
            return false;
        };
        *slot = flight;
        self.length = length;
        true
    }
}

/// The engine's book of the queue: the chain on the air or ended, and the
/// next chain, each by position.
#[derive(Clone, Copy, Debug)]
pub struct Book {
    /// The chain on the air or ended.
    pub air: Flights,
    /// The next chain.
    pub next: Flights,
}

impl Book {
    /// Nothing sent, nothing prepared.
    pub const EMPTY: Self = Self {
        air: Flights::EMPTY,
        next: Flights::EMPTY,
    };
}

/// The air takes the next chain's first frame as a single: the book's
/// air is that frame, its next the rest, from position zero.
fn sent_single(book: &mut Book) {
    let mut air = Flights::EMPTY;
    let mut rest = Flights::EMPTY;
    for (_, flight) in book.next.entries() {
        let into = if air.is_empty() { &mut air } else { &mut rest };
        into.push(flight);
    }
    book.air = air;
    book.next = rest;
}

/// What an offer did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offered {
    /// Prepared as the next chain and its first frame sent at once: the air
    /// was free.
    Sent,
    /// Prepared as the next chain; the air holds a chain.
    Prepared,
    /// A chain is prepared already: nothing taken.
    Waits,
}

/// Offer `frames` as the next chain: prepared if none is, and its first
/// frame sent as a single if the air is free. Frames past [`CHAIN`] stay
/// in the iterator, the caller's.
pub fn offer<P, I>(port: &mut P, book: &mut Book, frames: &mut I) -> Offered
where
    P: OneQueuePort,
    I: Iterator<Item = (P::Laid, InFlight)>,
{
    let QueueNow {
        mut tools,
        air,
        next,
    } = port.queue();
    let NextNow::Empty(empty) = next else {
        return Offered::Waits;
    };
    let Some((first, flight)) = frames.next() else {
        return Offered::Waits;
    };
    let mut prepared = Flights::EMPTY;
    prepared.push(flight);
    let rest = core::iter::from_fn(|| {
        if prepared.len() >= CHAIN {
            return None;
        }
        let (laid, flight) = frames.next()?;
        prepared.push(flight);
        Some(laid)
    });
    let ready = empty.prepare(&mut tools, first, rest);
    book.next = prepared;
    match air {
        AirNow::Free(free) => {
            let (_on_air, _rest) = free.send(ready, Position::FIRST, &mut tools);
            sent_single(book);
            Offered::Sent
        }
        AirNow::OnAir(_) | AirNow::Ended(_) => Offered::Prepared,
    }
}

/// What a turn found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turned {
    /// No chain on the air and none prepared.
    Idle,
    /// A frame on the air.
    OnAir,
    /// The chain ended and was settled; the next frame, if any, sent.
    Settled,
    /// The hardware held the ended chain: nothing came back.
    Held,
}

/// What a turn gives its caller.
pub struct Ends<D, R, B> {
    /// Whether a frame of the book was delivered.
    pub delivered: D,
    /// A kept frame's body, to mark for its retry.
    pub retry: R,
    /// A released body, which goes up without a position.
    pub body: B,
}

/// One turn of the queue: an end asked for, an ended chain settled (the
/// frames `delivered` names released, their facts to `done` once the
/// settlement gave the bodies, the others
/// kept first of the next chain, each lent to `retry`), and the prepared
/// chain's first frame sent as a single on the free air.
pub fn turn<P, D, R, B>(
    port: &mut P,
    book: &mut Book,
    ends: Ends<D, R, B>,
    mut done: impl FnMut(InFlight),
) -> Turned
where
    P: OneQueuePort,
    D: Fn(InFlight) -> bool,
    R: FnMut(&mut P::Body),
    B: FnMut(P::Body),
{
    let Ends {
        delivered,
        mut retry,
        body,
    } = ends;
    let QueueNow {
        mut tools,
        air,
        next,
    } = port.queue();
    let ended = match air {
        AirNow::Free(free) => {
            return match next {
                NextNow::Ready(ready) => {
                    let (_on_air, _rest) = free.send(ready, Position::FIRST, &mut tools);
                    sent_single(book);
                    Turned::OnAir
                }
                NextNow::Empty(_) => Turned::Idle,
            };
        }
        AirNow::OnAir(on_air) => match on_air.ended(&mut tools) {
            Ok(ended) => ended,
            Err(_) => return Turned::OnAir,
        },
        AirNow::Ended(ended) => ended,
    };
    // The book's answer for every position of the air: kept unless
    // delivered.
    let mut kept_bits = 0_u64;
    let mut kept = Flights::EMPTY;
    let mut released = Flights::EMPTY;
    for (position, flight) in book.air.entries() {
        if delivered(flight) {
            released.push(flight);
        } else {
            kept_bits |= 1_u64.wrapping_shl(u32::from(position.to_u8()));
            kept.push(flight);
        }
    }
    match ended.settle(
        next,
        &mut tools,
        FrameSet::from_bits(kept_bits),
        |body, _| retry(body),
        body,
    ) {
        Settled::Free(free, next) => {
            for (_, flight) in released.entries() {
                done(flight);
            }
            for (_, flight) in book.next.entries() {
                kept.push(flight);
            }
            book.next = kept;
            book.air = Flights::EMPTY;
            if let NextNow::Ready(ready) = next {
                let (_on_air, _rest) = free.send(ready, Position::FIRST, &mut tools);
                sent_single(book);
            }
            Turned::Settled
        }
        Settled::Held(..) => Turned::Held,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use super::{Book, Ends, InFlight, Offered, Turned, offer, turn};
    use oer_protocols_ieee80211_contracts_port::data::FrameSet;
    use oer_protocols_ieee80211_contracts_port::trial::{
        AirNow, EmptyNext, EndedChain, FrameAt, FreeAir, NextNow, OnAirChain, OneQueuePort,
        Position, QueueNow, QueueOf, Settled,
    };

    /// What the model's hardware does with the chain on the air.
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Hardware {
        /// It reports no end.
        Sends,
        /// It reports the end and lets the chain go.
        Ends,
        /// It reports the end and keeps the queue: the detach is stuck.
        Sticks,
    }

    /// The model's air; a body is a number, a chain the bodies in order.
    enum Air {
        Free,
        Sending(Vec<u8>),
        Ended(Vec<u8>),
    }

    /// The model's port: the queue as plain data, the next chain empty
    /// when it holds no body.
    struct Model {
        air: Air,
        next: Vec<u8>,
        hardware: Hardware,
        sends: Vec<Vec<u8>>,
        indications: usize,
    }

    /// The model lent to the transitions; the views are markers.
    struct Tools<'p>(&'p mut Model);
    struct Free;
    struct OnAir;
    struct Ended;
    struct Empty;
    struct Ready;

    fn next_now(model: &Model) -> NextNow<Empty, Ready> {
        if model.next.is_empty() {
            NextNow::Empty(Empty)
        } else {
            NextNow::Ready(Ready)
        }
    }

    impl OneQueuePort for Model {
        type Body = u8;
        type Laid = u8;
        type Refused = ();
        type Tools<'p> = Tools<'p>;
        type Free<'p> = Free;
        type OnAir<'p> = OnAir;
        type Ended<'p> = Ended;
        type Empty<'p> = Empty;
        type Ready<'p> = Ready;
        fn lay(&mut self, body: u8, _frame: FrameAt) -> Result<u8, ((), u8)> {
            Ok(body)
        }
        fn queue(&mut self) -> QueueOf<'_, Self> {
            let air = match self.air {
                Air::Free => AirNow::Free(Free),
                Air::Sending(_) => AirNow::OnAir(OnAir),
                Air::Ended(_) => AirNow::Ended(Ended),
            };
            let next = next_now(self);
            QueueNow {
                tools: Tools(self),
                air,
                next,
            }
        }
    }

    impl EmptyNext<Tools<'_>> for Empty {
        type Laid = u8;
        type Ready = Ready;
        fn prepare(
            self,
            tools: &mut Tools<'_>,
            first: u8,
            rest: impl Iterator<Item = u8>,
        ) -> Ready {
            tools.0.next = core::iter::once(first).chain(rest).collect();
            Ready
        }
    }

    impl FreeAir<Tools<'_>> for Free {
        type Ready = Ready;
        type OnAir = OnAir;
        type Empty = Empty;
        fn send(
            self,
            _: Ready,
            through: Position,
            tools: &mut Tools<'_>,
        ) -> (OnAir, NextNow<Empty, Ready>) {
            let model = &mut *tools.0;
            let cut = through.get().saturating_add(1).min(model.next.len());
            let prefix: Vec<u8> = model.next.drain(..cut).collect();
            model.sends.push(prefix.clone());
            model.air = Air::Sending(prefix);
            (OnAir, next_now(model))
        }
    }

    impl OnAirChain<Tools<'_>> for OnAir {
        type Ended = Ended;
        fn ended(self, tools: &mut Tools<'_>) -> Result<Ended, Self> {
            if tools.0.hardware == Hardware::Sends {
                return Err(self);
            }
            let Air::Sending(chain) = core::mem::replace(&mut tools.0.air, Air::Free) else {
                return Err(self);
            };
            tools.0.air = Air::Ended(chain);
            Ok(Ended)
        }
    }

    impl EndedChain<Tools<'_>> for Ended {
        type Body = u8;
        type Free = Free;
        type Empty = Empty;
        type Ready = Ready;
        fn settle(
            self,
            next: NextNow<Empty, Ready>,
            tools: &mut Tools<'_>,
            kept: FrameSet,
            mut rewrite: impl FnMut(&mut u8, Position),
            mut each: impl FnMut(u8),
        ) -> Settled<Free, Self, NextNow<Empty, Ready>> {
            let model = &mut *tools.0;
            if model.hardware == Hardware::Sticks {
                model.indications += 1;
                return Settled::Held(self, next);
            }
            let Air::Ended(chain) = core::mem::replace(&mut model.air, Air::Free) else {
                return Settled::Held(self, next);
            };
            let mut stays = Vec::new();
            for (position, mut body) in Position::every().into_iter().zip(chain) {
                if kept.contains(position.to_u8()) {
                    rewrite(&mut body, position);
                    stays.push(body);
                } else {
                    each(body);
                }
            }
            stays.append(&mut model.next);
            model.next = stays;
            Settled::Free(Free, next_now(model))
        }
    }

    fn model() -> Model {
        Model {
            air: Air::Free,
            next: Vec::new(),
            hardware: Hardware::Sends,
            sends: Vec::new(),
            indications: 0,
        }
    }

    const fn flight(msdu: u16) -> InFlight {
        InFlight {
            msdu,
            sequence: msdu + 40,
        }
    }

    /// What a turn gave back: the bodies, the facts, the bodies marked.
    #[derive(Default)]
    struct Back {
        bodies: Vec<u8>,
        facts: Vec<InFlight>,
    }

    fn turn_all(port: &mut Model, book: &mut Book, back: &mut Back) -> Turned {
        let Back { bodies, facts } = back;
        turn(
            port,
            book,
            Ends {
                delivered: |_| true,
                retry: |_: &mut u8| {},
                body: |body| bodies.push(body),
            },
            |f| facts.push(f),
        )
    }

    #[test]
    fn a_prepared_chain_goes_a_single_a_send_and_each_fact_comes_back() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut back = Back::default();
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Idle);
        let mut frames = [(9, flight(1)), (10, flight(2)), (11, flight(3))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut frames), Offered::Sent);
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::OnAir);
        port.hardware = Hardware::Ends;
        for _ in 0..3 {
            assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Settled);
        }
        assert_eq!(port.sends, [[9], [10], [11]], "one frame a publication");
        assert_eq!(back.bodies, [9, 10, 11]);
        assert_eq!(back.facts, [flight(1), flight(2), flight(3)]);
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Idle);
    }

    #[test]
    fn a_frame_not_delivered_is_marked_and_kept_first_of_the_next_chain() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut frames = [(9, flight(1)), (10, flight(2))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut frames), Offered::Sent);
        let mut third = [(13, flight(5))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut third), Offered::Waits);
        assert_eq!(third.next(), Some((13, flight(5))), "the caller's still");
        port.hardware = Hardware::Ends;
        let mut bodies = Vec::new();
        let mut facts = Vec::new();
        assert_eq!(
            turn(
                &mut port,
                &mut book,
                Ends {
                    delivered: |f: InFlight| f.msdu != 1,
                    retry: |body: &mut u8| *body |= 0x80,
                    body: |body| bodies.push(body),
                },
                |f| facts.push(f),
            ),
            Turned::Settled
        );
        assert!(bodies.is_empty() && facts.is_empty(), "nothing delivered");
        assert_eq!(
            port.sends,
            [Vec::from([9]), Vec::from([9 | 0x80])],
            "sent again, marked"
        );
        let mut back = Back::default();
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Settled);
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Settled);
        assert_eq!(back.bodies, [9 | 0x80, 10]);
        assert_eq!(back.facts, [flight(1), flight(2)]);
    }

    #[test]
    fn a_held_chain_gives_nothing_and_indicates_until_the_stop() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut one = [(9, flight(1))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut one), Offered::Sent);
        port.hardware = Hardware::Sticks;
        let mut back = Back::default();
        assert_eq!(turn_all(&mut port, &mut book, &mut back), Turned::Held);
        assert!(
            back.bodies.is_empty() && back.facts.is_empty(),
            "nothing given"
        );
        assert_eq!(port.indications, 1);
        assert!(matches!(port.air, Air::Ended(_)));
    }
}
