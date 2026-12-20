//! TRIAL (tasks/701, the third trial, not for merge): the engine's side of
//! one queue's chains. The engine keeps its book by position, as on main:
//! what it needs of a frame at its end (the MSDU and the sequence number)
//! it finds at the frame's position in the chain the port names. The
//! port's device keeps nothing of the engine's.

use oer_portable_bounded::Length;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, CHAIN, EmptyNext, EndedChain, FrameEnd, FreeAir, NextNow, OnAirChain, OneQueuePort,
    Position, QueueNow, Settled,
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

    /// The facts of the frame at `position`, if the chain holds it.
    pub fn at(&self, position: Position) -> Option<InFlight> {
        (position.get() < self.length.get()).then(|| position.read(&self.frames))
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

/// What an offer did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offered {
    /// Prepared as the next chain and sent at once: the air was free.
    Sent,
    /// Prepared as the next chain; the air holds a chain.
    Prepared,
    /// A chain is prepared already: nothing taken.
    Waits,
}

/// Offer `frames` as the next chain: prepared if none is, and sent if the
/// air is free. Frames past [`CHAIN`] stay in the iterator, the caller's.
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
            let (_on_air, _empty) = free.send(ready, &mut tools);
            book.air = book.next;
            book.next = Flights::EMPTY;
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
    /// A chain on the air.
    OnAir,
    /// The chain ended and was settled; the next, if any, sent.
    Settled,
    /// The hardware held the ended chain: nothing came back.
    Held,
}

/// One turn of the queue: an end asked for, an ended chain settled (each
/// frame `delivered` names back to `each` with its facts, the others kept
/// first of the next chain), and a prepared chain sent on the free air.
pub fn turn<P: OneQueuePort>(
    port: &mut P,
    book: &mut Book,
    delivered: impl Fn(InFlight) -> bool,
    mut each: impl FnMut(P::Body, InFlight),
) -> Turned {
    let QueueNow {
        mut tools,
        air,
        next,
    } = port.queue();
    let ended = match air {
        AirNow::Free(free) => {
            return match next {
                NextNow::Ready(ready) => {
                    let (_on_air, _empty) = free.send(ready, &mut tools);
                    book.air = book.next;
                    book.next = Flights::EMPTY;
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
    let air = book.air;
    let mut kept = Flights::EMPTY;
    let settled = ended.settle(
        next,
        &mut tools,
        |position| match air.at(position) {
            Some(flight) if !delivered(flight) => {
                kept.push(flight);
                FrameEnd::Kept
            }
            Some(_) | None => FrameEnd::Released,
        },
        |body, position| each(body, air.at(position).unwrap_or_default()),
    );
    match settled {
        Settled::Free(free, next) => {
            for position in 0..book.next.len() {
                if let Some(flight) = Position::new(position)
                    .ok()
                    .and_then(|position| book.next.at(position))
                {
                    kept.push(flight);
                }
            }
            book.next = kept;
            book.air = Flights::EMPTY;
            if let NextNow::Ready(ready) = next {
                let (_on_air, _empty) = free.send(ready, &mut tools);
                book.air = book.next;
                book.next = Flights::EMPTY;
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

    use super::{Book, InFlight, Offered, Turned, offer, turn};
    use oer_protocols_ieee80211_contracts_port::trial::{
        AirNow, EmptyNext, EndedChain, FrameAt, FrameEnd, FreeAir, NextNow, OnAirChain,
        OneQueuePort, Position, QueueNow, QueueOf, Settled,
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

    /// The model's port: the queue as plain data.
    struct Model {
        air: Air,
        next: Option<Vec<u8>>,
        hardware: Hardware,
        sends: usize,
        indications: usize,
    }

    /// The model lent to the transitions; the views are markers.
    struct Tools<'p>(&'p mut Model);
    struct Free;
    struct OnAir;
    struct Ended;
    struct Empty;
    struct Ready;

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
            let next = match self.next {
                None => NextNow::Empty(Empty),
                Some(_) => NextNow::Ready(Ready),
            };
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
            tools.0.next = Some(core::iter::once(first).chain(rest).collect());
            Ready
        }
    }

    impl FreeAir<Tools<'_>> for Free {
        type Ready = Ready;
        type OnAir = OnAir;
        type Empty = Empty;
        fn send(self, _: Ready, tools: &mut Tools<'_>) -> (OnAir, Empty) {
            tools.0.air = Air::Sending(tools.0.next.take().unwrap_or_default());
            tools.0.sends += 1;
            (OnAir, Empty)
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
            mut decide: impl FnMut(Position) -> FrameEnd,
            mut each: impl FnMut(u8, Position),
        ) -> Settled<Free, Self, NextNow<Empty, Ready>> {
            let model = &mut *tools.0;
            if model.hardware == Hardware::Sticks {
                model.indications += 1;
                return Settled::Held(self, next);
            }
            let Air::Ended(chain) = core::mem::replace(&mut model.air, Air::Free) else {
                return Settled::Held(self, next);
            };
            let mut kept = Vec::new();
            for (position, body) in chain.into_iter().enumerate() {
                let position = Position::new(position).unwrap();
                match decide(position) {
                    FrameEnd::Released => each(body, position),
                    FrameEnd::Kept => kept.push(body),
                }
            }
            if !kept.is_empty() {
                kept.extend(model.next.take().unwrap_or_default());
                model.next = Some(kept);
            }
            let next = match model.next {
                Some(_) => NextNow::Ready(Ready),
                None => NextNow::Empty(Empty),
            };
            Settled::Free(Free, next)
        }
    }

    fn model() -> Model {
        Model {
            air: Air::Free,
            next: None,
            hardware: Hardware::Sends,
            sends: 0,
            indications: 0,
        }
    }

    const fn flight(msdu: u16) -> InFlight {
        InFlight {
            msdu,
            sequence: msdu + 40,
        }
    }

    #[test]
    fn a_chain_goes_and_each_frame_s_facts_come_back_by_its_position() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut back = Vec::new();
        assert_eq!(
            turn(&mut port, &mut book, |_| true, |_, _| {}),
            Turned::Idle
        );
        let mut frames = [(9, flight(1)), (10, flight(2)), (11, flight(3))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut frames), Offered::Sent);
        assert_eq!(
            turn(&mut port, &mut book, |_| true, |_, _| {}),
            Turned::OnAir
        );
        port.hardware = Hardware::Ends;
        assert_eq!(
            turn(
                &mut port,
                &mut book,
                |_| true,
                |body, f| back.push((body, f))
            ),
            Turned::Settled
        );
        assert_eq!(back, [(9, flight(1)), (10, flight(2)), (11, flight(3))]);
        assert_eq!(
            turn(&mut port, &mut book, |_| true, |_, _| {}),
            Turned::Idle
        );
    }

    #[test]
    fn frames_not_delivered_are_kept_first_of_the_next_chain_with_their_facts() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut back = Vec::new();
        let mut frames = [(9, flight(1)), (10, flight(2)), (11, flight(3))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut frames), Offered::Sent);
        // Prepared while the first is on the air.
        let mut later = [(12, flight(4))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut later), Offered::Prepared);
        let mut third = [(13, flight(5))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut third), Offered::Waits);
        assert_eq!(third.next(), Some((13, flight(5))), "the caller's still");
        port.hardware = Hardware::Ends;
        assert_eq!(
            turn(
                &mut port,
                &mut book,
                |f| f.msdu != 2,
                |body, f| back.push((body, f))
            ),
            Turned::Settled
        );
        assert_eq!(back, [(9, flight(1)), (11, flight(3))]);
        assert_eq!(port.sends, 2, "the next chain went at once");
        back.clear();
        assert_eq!(
            turn(
                &mut port,
                &mut book,
                |_| true,
                |body, f| back.push((body, f))
            ),
            Turned::Settled
        );
        assert_eq!(back, [(10, flight(2)), (12, flight(4))]);
    }

    #[test]
    fn a_held_chain_gives_nothing_and_indicates_until_the_stop() {
        let mut port = model();
        let mut book = Book::EMPTY;
        let mut one = [(9, flight(1))].into_iter();
        assert_eq!(offer(&mut port, &mut book, &mut one), Offered::Sent);
        port.hardware = Hardware::Sticks;
        let mut back = Vec::new();
        assert_eq!(
            turn(
                &mut port,
                &mut book,
                |_| true,
                |body, f| back.push((body, f))
            ),
            Turned::Held
        );
        assert!(back.is_empty(), "nothing given");
        assert_eq!(port.indications, 1);
        assert!(matches!(port.air, Air::Ended(_)));
    }
}
