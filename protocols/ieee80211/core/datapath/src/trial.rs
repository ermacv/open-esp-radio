//! TRIAL (tasks/701, not for merge): the engine's side of one queue's
//! chain. The engine keeps nothing of a chain on the air: each frame's
//! facts ride as the tag the port's device keeps with it, and the queue's
//! state is asked of the port at each step.

use oer_protocols_ieee80211_contracts_port::trial::{
    EndedQueue, FreeQueue, OnAirQueue, OneQueuePort, QueueNow,
};

/// What the engine needs of a frame when it ends: the MSDU it carried and
/// the sequence number it went with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InFlight {
    /// The MSDU's number in the engine's intake.
    pub msdu: u16,
    /// The sequence number the frame went with.
    pub sequence: u16,
}

/// The frames of a chain the queue did not take: the engine's intake
/// keeps them for the next turn.
pub struct Waiting<L, I> {
    /// The chain's first frame.
    pub first: (L, InFlight),
    /// The frames after it.
    pub rest: I,
}

/// Send `first` and the frames of `rest` as one chain if the queue is
/// free: what `rest` still holds.
///
/// # Errors
///
/// The frames back: the queue holds a chain. The port's answer, not a
/// refusal: the queue's state is the hardware's.
pub fn offer<P, I>(
    port: &mut P,
    first: (P::Laid, InFlight),
    rest: I,
) -> Result<I, Waiting<P::Laid, I>>
where
    P: OneQueuePort<InFlight>,
    I: Iterator<Item = (P::Laid, InFlight)>,
{
    match port.queue() {
        QueueNow::Free(free) => {
            let (_on_air, rest) = free.send(first, rest);
            Ok(rest)
        }
        QueueNow::OnAir(_) | QueueNow::Ended(_) => Err(Waiting { first, rest }),
    }
}

/// What a turn found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turned {
    /// No chain.
    Idle,
    /// The chain is still on the air.
    OnAir,
    /// The chain ended and was settled: what the port gave back went to
    /// the turn's `each`.
    Ended,
}

/// One turn of the queue: a chain on the air is asked for its end, an
/// ended one settled, its bodies and facts to `each`.
pub fn turn<P: OneQueuePort<InFlight>>(
    port: &mut P,
    each: impl FnMut(P::Body, InFlight),
) -> Turned {
    match port.queue() {
        QueueNow::Free(_) => Turned::Idle,
        QueueNow::OnAir(on_air) => match on_air.ended() {
            Ok(ended) => {
                ended.settle(each);
                Turned::Ended
            }
            Err(_on_air) => Turned::OnAir,
        },
        QueueNow::Ended(ended) => {
            ended.settle(each);
            Turned::Ended
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec::Vec;

    use super::{InFlight, Turned, offer, turn};
    use oer_protocols_ieee80211_contracts_port::trial::{
        EndedQueue, FrameAt, FreeQueue, OnAirQueue, OneQueuePort, QueueNow,
    };

    /// A lane of the model's chain of two.
    #[derive(Clone, Copy)]
    enum Lane {
        Unused,
        Lent(u8, InFlight),
    }

    /// The model's queue as plain data, as the device keeps it; a body is a
    /// number.
    #[derive(Clone, Copy)]
    enum Queue {
        Free,
        Sending([Lane; 2]),
        Done([Lane; 2]),
    }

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

    struct Model {
        air: Queue,
        hardware: Hardware,
        /// Indications raised to the core that owns the port's life.
        indications: usize,
    }

    struct Free<'p>(&'p mut Model);
    struct OnAir<'p>(&'p mut Model, [Lane; 2]);
    struct Ended<'p>(&'p mut Model, [Lane; 2]);

    impl OneQueuePort<InFlight> for Model {
        type Body = u8;
        type Laid = u8;
        type Refused = ();
        type Free<'p> = Free<'p>;
        type OnAir<'p> = OnAir<'p>;
        type Ended<'p> = Ended<'p>;
        fn lay(&mut self, body: u8, _frame: FrameAt) -> Result<u8, ((), u8)> {
            Ok(body)
        }
        fn queue(&mut self) -> QueueNow<Free<'_>, OnAir<'_>, Ended<'_>> {
            match self.air {
                Queue::Free => QueueNow::Free(Free(self)),
                Queue::Sending(lanes) => QueueNow::OnAir(OnAir(self, lanes)),
                Queue::Done(lanes) => QueueNow::Ended(Ended(self, lanes)),
            }
        }
    }

    impl<'p> FreeQueue<InFlight> for Free<'p> {
        type Laid = u8;
        type OnAir = OnAir<'p>;
        fn send<I: Iterator<Item = (u8, InFlight)>>(
            self,
            (body, tag): (u8, InFlight),
            mut rest: I,
        ) -> (OnAir<'p>, I) {
            let second = match rest.next() {
                Some((body, tag)) => Lane::Lent(body, tag),
                None => Lane::Unused,
            };
            let lanes = [Lane::Lent(body, tag), second];
            self.0.air = Queue::Sending(lanes);
            (OnAir(self.0, lanes), rest)
        }
    }

    impl<'p> OnAirQueue for OnAir<'p> {
        type Ended = Ended<'p>;
        fn ended(self) -> Result<Ended<'p>, Self> {
            if self.0.hardware == Hardware::Sends {
                return Err(self);
            }
            self.0.air = Queue::Done(self.1);
            Ok(Ended(self.0, self.1))
        }
    }

    impl EndedQueue<InFlight> for Ended<'_> {
        type Body = u8;
        fn settle(self, mut each: impl FnMut(u8, InFlight)) {
            if self.0.hardware == Hardware::Sticks {
                self.0.indications += 1;
                return;
            }
            for lane in self.1 {
                if let Lane::Lent(body, tag) = lane {
                    each(body, tag);
                }
            }
            self.0.air = Queue::Free;
        }
    }

    const FLIGHT: InFlight = InFlight {
        msdu: 3,
        sequence: 40,
    };
    const NEXT: InFlight = InFlight {
        msdu: 4,
        sequence: 41,
    };

    fn model() -> Model {
        Model {
            air: Queue::Free,
            hardware: Hardware::Sends,
            indications: 0,
        }
    }

    #[test]
    fn a_chain_goes_and_its_facts_come_back_with_its_bodies() {
        let mut port = model();
        let mut back = Vec::new();
        assert_eq!(turn(&mut port, |_, _| {}), Turned::Idle);
        let Ok(mut left) = offer(&mut port, (9, FLIGHT), [(10, NEXT), (11, NEXT)].into_iter())
        else {
            panic!("a free queue takes the chain");
        };
        assert_eq!(left.next(), Some((11, NEXT)), "the chain holds two");
        assert!(offer(&mut port, (12, FLIGHT), core::iter::empty()).is_err());
        assert_eq!(turn(&mut port, |_, _| {}), Turned::OnAir);
        port.hardware = Hardware::Ends;
        assert_eq!(
            turn(&mut port, |body, tag| back.push((body, tag))),
            Turned::Ended
        );
        assert_eq!(back, [(9, FLIGHT), (10, NEXT)]);
        assert_eq!(turn(&mut port, |_, _| {}), Turned::Idle);
        assert_eq!(port.indications, 0);
    }

    #[test]
    fn a_held_chain_gives_nothing_and_indicates_until_the_stop() {
        let mut port = model();
        assert!(offer(&mut port, (9, FLIGHT), core::iter::empty()).is_ok());
        port.hardware = Hardware::Sticks;
        let mut back = Vec::new();
        assert_eq!(
            turn(&mut port, |body, tag| back.push((body, tag))),
            Turned::Ended
        );
        assert!(back.is_empty(), "nothing given");
        assert_eq!(port.indications, 1);
        assert!(matches!(port.air, Queue::Done(_)), "the chain stays ended");
        assert!(offer(&mut port, (10, FLIGHT), core::iter::empty()).is_err());
    }
}
