//! One transmitter's numbers toward one receiver under one traffic identifier, over their wrap.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use oer_protocols_ieee80211_wire::{frame::Retry, sequence::SequenceNumber};

/// How long a transmitter goes on with one MSDU: the lifetime's default, 500 TU.
///
/// SOURCE: IEEE Std 802.11-2020, Annex C, `dot11EDCATableMSDULifetime`.
const LIFETIME: Duration = Duration::from_micros(500 * 1_024);

const MODULUS: u64 = SequenceNumber::MODULUS as u64;

/// A number of the flow with its wraps counted.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Place(u64);

/// Whether a frame was acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Acknowledged {
    Yes,
    NotYet,
}

#[derive(Clone, Copy, Debug)]
struct Heard {
    /// The last time it was heard.
    at: Duration,
    acknowledged: Acknowledged,
}

/// What a heard frame is to its flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Frame {
    /// The first time that it was heard; before that it was acknowledged unheard, or not.
    First(Acknowledged),
    /// It was heard before.
    Again,
}

/// What an acknowledgement is to its flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    /// The first of a frame that was heard.
    Heard,
    /// The first of a frame that was not.
    Unheard,
    /// Not the first.
    Again,
}

/// The flow.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    highest: Option<u64>,
    heard: BTreeMap<u64, Heard>,
    /// Acknowledged, and not heard so far.
    unheard: BTreeSet<u64>,
}

impl Flow {
    /// Where `number` lies: the place nearest to the highest one.
    fn nearest(&self, number: SequenceNumber) -> u64 {
        let Some(highest) = self.highest else {
            // A turn is left before the first, for what an answer names behind it.
            return MODULUS.saturating_add(number.get().into());
        };
        let of_highest = u16::try_from(highest % MODULUS)
            .ok()
            .and_then(SequenceNumber::new)
            .unwrap_or(SequenceNumber::ZERO);
        let ahead = of_highest.forward_distance(number);
        if ahead < SequenceNumber::MODULUS / 2 {
            highest.saturating_add(ahead.into())
        } else {
            highest.saturating_sub(number.forward_distance(of_highest).into())
        }
    }

    /// A frame of `number` heard `at`. A number that was heard comes again as a retry within
    /// its lifetime; else the transmitter began its numbers anew.
    pub(crate) fn frame(
        &mut self,
        number: SequenceNumber,
        retry: Retry,
        at: Duration,
    ) -> (Place, Frame) {
        let nearest = self.nearest(number);
        if let Some(heard) = self.heard.get_mut(&nearest) {
            if retry == Retry::Retransmission && at.saturating_sub(heard.at) <= LIFETIME {
                heard.at = at;
                return (Place(nearest), Frame::Again);
            }
            let turn = self.highest.unwrap_or(nearest) / MODULUS;
            let anew = turn
                .saturating_add(1)
                .saturating_mul(MODULUS)
                .saturating_add(number.get().into());
            return (Place(anew), self.first(anew, at));
        }
        (Place(nearest), self.first(nearest, at))
    }

    fn first(&mut self, place: u64, at: Duration) -> Frame {
        self.highest = Some(self.highest.map_or(place, |highest| highest.max(place)));
        let acknowledged = if self.unheard.remove(&place) {
            Acknowledged::Yes
        } else {
            Acknowledged::NotYet
        };
        self.heard.insert(place, Heard { at, acknowledged });
        Frame::First(acknowledged)
    }

    /// `number` is acknowledged by a BlockAck.
    pub(crate) fn answer(&mut self, number: SequenceNumber) -> Answer {
        let place = self.nearest(number);
        if self.heard.contains_key(&place) {
            return self.acknowledge(Place(place));
        }
        self.highest = Some(self.highest.map_or(place, |highest| highest.max(place)));
        if self.unheard.insert(place) {
            Answer::Unheard
        } else {
            Answer::Again
        }
    }

    /// The heard frame at `place` is acknowledged.
    pub(crate) fn acknowledge(&mut self, Place(place): Place) -> Answer {
        match self.heard.get_mut(&place) {
            Some(heard) if heard.acknowledged == Acknowledged::NotYet => {
                heard.acknowledged = Acknowledged::Yes;
                Answer::Heard
            }
            _ => Answer::Again,
        }
    }
}
