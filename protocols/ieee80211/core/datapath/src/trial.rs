//! TRIAL (tasks/701, not for merge): the engine's side of one queue's
//! frame. The engine keeps nothing of the frame on the air: its facts ride
//! as the tag the port's device keeps with the frame, and the queue's
//! state is asked of the port at each step.

use oer_protocols_ieee80211_contracts_port::trial::{
    EndedQueue, FreeQueue, OnAirQueue, OneQueuePort, QueueNow, Settled,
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

/// Send `laid` if the queue is free: the facts the frame went on the air
/// with, as the port's device keeps them.
///
/// # Errors
///
/// `laid` back: the queue holds a frame; the engine's intake keeps it for
/// the next turn. The port's answer, not a refusal: the queue's state is
/// the hardware's.
pub fn offer<P: OneQueuePort<InFlight>>(
    port: &mut P,
    laid: P::Laid,
    flight: InFlight,
) -> Result<InFlight, P::Laid> {
    match port.queue() {
        QueueNow::Free(free) => Ok(free.send(laid, flight).tag()),
        QueueNow::OnAir(_) | QueueNow::Ended(_) => Err(laid),
    }
}

/// What a turn found.
pub enum Turned<B> {
    /// No frame.
    Idle,
    /// The frame is still on the air.
    OnAir(InFlight),
    /// The frame ended and settled: its body home, its facts.
    Sent(B, InFlight),
    /// The hardware did not let the frame go; the port's indication is
    /// raised.
    Held,
}

/// One turn of the queue: a frame on the air is asked for its end, an
/// ended one settled.
pub fn turn<P: OneQueuePort<InFlight>>(port: &mut P) -> Turned<P::Body> {
    match port.queue() {
        QueueNow::Free(_) => Turned::Idle,
        QueueNow::OnAir(on_air) => match on_air.ended() {
            Ok(ended) => settle::<P>(ended),
            Err(on_air) => Turned::OnAir(on_air.tag()),
        },
        QueueNow::Ended(ended) => settle::<P>(ended),
    }
}

fn settle<P: OneQueuePort<InFlight>>(ended: P::Ended<'_>) -> Turned<P::Body> {
    match ended.settle() {
        Settled::Home { free: _, body, tag } => Turned::Sent(body, tag),
        Settled::Held => Turned::Held,
    }
}

#[cfg(test)]
mod tests {
    use super::{InFlight, Turned, offer, turn};
    use oer_protocols_ieee80211_contracts_port::trial::{
        EndedQueue, FrameAt, FreeQueue, OnAirQueue, OneQueuePort, QueueNow, Settled,
    };

    /// A model port: the queue's state as plain data, as the device keeps
    /// it; the body a number.
    #[derive(Clone, Copy)]
    enum Queue {
        Free,
        OnAir(u8, InFlight),
        Ended(u8, InFlight),
    }

    struct Model {
        air: Queue,
        hardware: Hardware,
    }

    /// What the model's hardware does with the frame on the air.
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Hardware {
        /// It reports no end.
        Sends,
        /// It reports the end and lets the frame go.
        Ends,
        /// It reports the end and keeps the queue: the detach is stuck.
        Sticks,
    }

    struct Free<'p>(&'p mut Model);
    struct OnAir<'p>(&'p mut Model, u8, InFlight);
    struct Ended<'p>(&'p mut Model, u8, InFlight);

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
            let air = self.air;
            match air {
                Queue::Free => QueueNow::Free(Free(self)),
                Queue::OnAir(body, tag) => QueueNow::OnAir(OnAir(self, body, tag)),
                Queue::Ended(body, tag) => QueueNow::Ended(Ended(self, body, tag)),
            }
        }
    }

    impl<'p> FreeQueue<InFlight> for Free<'p> {
        type Laid = u8;
        type OnAir = OnAir<'p>;
        fn send(self, laid: u8, tag: InFlight) -> OnAir<'p> {
            self.0.air = Queue::OnAir(laid, tag);
            OnAir(self.0, laid, tag)
        }
    }

    impl<'p> OnAirQueue<InFlight> for OnAir<'p> {
        type Ended = Ended<'p>;
        fn tag(&self) -> InFlight {
            self.2
        }
        fn ended(self) -> Result<Ended<'p>, Self> {
            if self.0.hardware == Hardware::Sends {
                return Err(self);
            }
            self.0.air = Queue::Ended(self.1, self.2);
            Ok(Ended(self.0, self.1, self.2))
        }
    }

    impl<'p> EndedQueue<InFlight> for Ended<'p> {
        type Free = Free<'p>;
        type Body = u8;
        fn tag(&self) -> InFlight {
            self.2
        }
        fn settle(self) -> Settled<Free<'p>, u8, InFlight> {
            if self.0.hardware == Hardware::Sticks {
                return Settled::Held;
            }
            self.0.air = Queue::Free;
            Settled::Home {
                free: Free(self.0),
                body: self.1,
                tag: self.2,
            }
        }
    }

    const FLIGHT: InFlight = InFlight {
        msdu: 3,
        sequence: 40,
    };

    fn model() -> Model {
        Model {
            air: Queue::Free,
            hardware: Hardware::Sends,
        }
    }

    #[test]
    fn one_frame_goes_and_its_facts_come_back_with_its_body() {
        let mut port = model();
        assert!(matches!(turn(&mut port), Turned::Idle));
        assert!(matches!(offer(&mut port, 9, FLIGHT), Ok(FLIGHT)));
        assert!(
            matches!(offer(&mut port, 10, FLIGHT), Err(10)),
            "one frame at a time"
        );
        assert!(matches!(turn(&mut port), Turned::OnAir(FLIGHT)));
        port.hardware = Hardware::Ends;
        assert!(matches!(turn(&mut port), Turned::Sent(9, FLIGHT)));
        assert!(matches!(turn(&mut port), Turned::Idle));
        assert!(
            matches!(offer(&mut port, 10, FLIGHT), Ok(FLIGHT)),
            "the queue is free again"
        );
    }

    #[test]
    fn a_held_frame_gives_nothing_until_the_stop() {
        let mut port = model();
        assert!(matches!(offer(&mut port, 9, FLIGHT), Ok(FLIGHT)));
        port.hardware = Hardware::Sticks;
        assert!(matches!(turn(&mut port), Turned::Held));
        assert!(
            matches!(turn(&mut port), Turned::Held),
            "the ended frame stays"
        );
        assert!(matches!(offer(&mut port, 10, FLIGHT), Err(10)));
    }
}
