//! One air and one clock for two radios of ours: each says when it wants its next turn and has it then, or as a frame comes,
//! and what one sends the other hears a moment later. A test may have one frame lost behind
//! its acknowledgement, heard twice, or late.

use std::cell::RefCell;
use std::rc::Rc;
use std::vec::Vec;

use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::Channel;
use oer_protocols_ieee80211_testing_model::{HeldGroup, HeldPairwise, InterfaceState};

/// From a frame's sending to its hearing.
const AIRTIME: Duration = Duration::from_micros(100);

/// What the air does with one frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// Its receiver's MAC acknowledged it, and nobody reads it.
    Lost,
    Twice,
    /// It is heard so much later, behind others.
    Late(Duration),
}

/// What the air does in a meeting.
#[derive(Clone, Copy, Debug, Default)]
pub struct Troubles {
    /// With one frame, by its number among those that are no beacons.
    pub frame: Option<(usize, Trouble)>,
    /// The beacons of these numbers are lost, from zero on.
    pub beacons: &'static [usize],
}

impl From<Option<(usize, Trouble)>> for Troubles {
    fn from(frame: Option<(usize, Trouble)>) -> Self {
        Self {
            frame,
            beacons: &[],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Side {
    Runs,
    /// It rests until this at the latest.
    Waits(Instant),
    /// It is so late now, and it does not know yet.
    Wakes(Instant),
    Gone,
}

/// A frame that went, but no beacon.
#[derive(Clone, Debug)]
pub struct Went {
    /// Which of the two radios sent it: the first is 0.
    pub from: usize,
    pub at: Instant,
    pub frame: Vec<u8>,
}

/// The keys that a radio's port holds. The model of a port marks a frame as sealed and seals nothing, so who has real
/// ciphers at the other end of the air does it with these.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Keys {
    pub pairwise: Vec<HeldPairwise>,
    pub groups: Vec<HeldGroup>,
}

impl Keys {
    /// Those of the interfaces of `states`.
    pub(crate) fn of(states: &[InterfaceState]) -> Self {
        let pairwise = states.iter().flat_map(|state| &state.pairwise);
        let groups = states.iter().flat_map(|state| &state.groups);
        Self {
            pairwise: pairwise.flatten().copied().collect(),
            groups: groups.flatten().copied().collect(),
        }
    }
}

/// A frame as it comes, with the keys that its sender's port held as it went.
#[derive(Clone, Debug)]
pub struct Comes {
    pub on: Channel,
    pub frame: Vec<u8>,
    pub keys: Keys,
}

struct Flies {
    at: Instant,
    to: usize,
    comes: Comes,
}

struct Ether {
    sides: [Side; 2],
    /// What each side's port holds.
    keys: [Keys; 2],
    flies: Vec<Flies>,
    /// The frames but for the beacons so far.
    went: Vec<Went>,
    troubles: Troubles,
    /// How many beacons went.
    beacons: usize,
}

/// One radio's end of it.
#[derive(Clone)]
pub struct End {
    ether: Rc<RefCell<Ether>>,
    side: usize,
}

impl End {
    /// `frame` goes at `now` on the channel `on`.
    pub fn sends(&self, now: Instant, on: Channel, frame: &[u8]) {
        let mut ether = self.ether.borrow_mut();
        let trouble = if frame[0] == 0x80 {
            let which = ether.beacons;
            ether.beacons += 1;
            (ether.troubles.beacons.contains(&which)).then_some(Trouble::Lost)
        } else {
            ether.went.push(Went {
                from: self.side,
                at: now,
                frame: frame.to_vec(),
            });
            ether
                .troubles
                .frame
                .filter(|(which, _)| which + 1 == ether.went.len())
                .map(|(_, trouble)| trouble)
        };
        let keys = ether.keys[self.side].clone();
        let mut flies = |behind: Duration| {
            ether.flies.push(Flies {
                at: now.saturating_add(AIRTIME).saturating_add(behind),
                to: 1 - self.side,
                comes: Comes {
                    on,
                    frame: frame.to_vec(),
                    keys: keys.clone(),
                },
            });
        };
        match trouble {
            None => flies(Duration::ZERO),
            Some(Trouble::Lost) => {}
            Some(Trouble::Twice) => {
                flies(Duration::ZERO);
                flies(AIRTIME);
            }
            Some(Trouble::Late(behind)) => flies(behind),
        }
    }

    /// What is heard at `now`.
    pub fn hears(&self, now: Instant) -> Vec<Comes> {
        let mut ether = self.ether.borrow_mut();
        let mine = |flies: &mut Flies| flies.to == self.side && flies.at <= now;
        ether
            .flies
            .extract_if(.., mine)
            .map(|flies| flies.comes)
            .collect()
    }

    /// This side's port holds `keys` from now on.
    pub fn holds(&self, keys: Keys) {
        self.ether.borrow_mut().keys[self.side] = keys;
    }

    /// What the other side's port holds.
    pub fn others_keys(&self) -> Keys {
        self.ether.borrow().keys[1 - self.side].clone()
    }

    /// Rest until something comes, or `wants` at the latest: what time it is then.
    pub async fn rests(&self, wants: Instant) -> Instant {
        self.ether.borrow_mut().sides[self.side] = Side::Waits(wants);
        poll_fn(|_| {
            let side = &mut self.ether.borrow_mut().sides[self.side];
            match *side {
                Side::Wakes(now) => {
                    *side = Side::Runs;
                    Poll::Ready(now)
                }
                Side::Runs | Side::Waits(_) | Side::Gone => Poll::Pending,
            }
        })
        .await
    }

    /// Which of the two it is, for what each draws.
    pub const fn side(&self) -> usize {
        self.side
    }
}

/// Have two radios live over one air, with `troubles`: what each showed, and the
/// frames that went but for the beacons.
pub fn meet<A, B>(
    troubles: impl Into<Troubles>,
    first: impl AsyncFnOnce(End) -> A,
    second: impl AsyncFnOnce(End) -> B,
) -> (A, B, Vec<Went>) {
    let ether = Rc::new(RefCell::new(Ether {
        sides: [Side::Runs; 2],
        keys: [Keys::default(), Keys::default()],
        flies: Vec::new(),
        went: Vec::new(),
        troubles: troubles.into(),
        beacons: 0,
    }));
    let end = |side| End {
        ether: Rc::clone(&ether),
        side,
    };
    let mut first = core::pin::pin!(first(end(0)));
    let mut second = core::pin::pin!(second(end(1)));
    let (mut one, mut two) = (None, None);
    let mut cx = Context::from_waker(Waker::noop());
    let mut lives = |at: &mut Option<A>, other: &mut Option<B>| {
        if at.is_none()
            && let Poll::Ready(shown) = Pin::as_mut(&mut first).poll(&mut cx)
        {
            *at = Some(shown);
            ether.borrow_mut().sides[0] = Side::Gone;
        }
        if other.is_none()
            && let Poll::Ready(shown) = Pin::as_mut(&mut second).poll(&mut cx)
        {
            *other = Some(shown);
            ether.borrow_mut().sides[1] = Side::Gone;
        }
    };
    loop {
        lives(&mut one, &mut two);
        if one.is_some() && two.is_some() {
            break;
        }
        let mut ether = ether.borrow_mut();
        let gone = ether.sides.map(|side| side == Side::Gone);
        ether.flies.retain(|flies| !gone[flies.to]);
        let wants = ether.sides.iter().filter_map(|side| match side {
            Side::Waits(at) => Some(*at),
            Side::Runs | Side::Wakes(_) | Side::Gone => None,
        });
        let now = wants.chain(ether.flies.iter().map(|flies| flies.at)).min();
        let now = now.expect("somebody lives, and wants something");
        // Who wants nothing yet, and for whom nothing comes, rests on.
        let comes: [bool; 2] = core::array::from_fn(|side| {
            let mut flies = ether.flies.iter();
            flies.any(|flies| flies.to == side && flies.at <= now)
        });
        for (side, comes) in ether.sides.iter_mut().zip(comes) {
            if let Side::Waits(wants) = *side
                && (comes || wants <= now)
            {
                *side = Side::Wakes(now);
            }
        }
    }
    let went = core::mem::take(&mut ether.borrow_mut().went);
    match (one, two) {
        (Some(one), Some(two)) => (one, two, went),
        _ => panic!("both came to their end"),
    }
}
