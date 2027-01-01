//! The line of one writer whose frames are no data of the network's: the engine itself, or the
//! interface's controller. One frame of it lies in the port at a time. How the frame goes and until
//! when lies here, and its record in the port names it.

use crate::engine::LiesFor;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, InterfaceRole, ManagementTxPlan, Single, Station, Stopped, TsfPlace, TxContender,
};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};

use super::{Came, Fate, OwnKind};
use crate::queues::OwnList;
use crate::record::{LinkSerial, Tries};

/// The frames that a controller has in the engine at a time at most, a line each: an access
/// point's, as many as its blocks, whose clients wait for no frame of one another's.
pub const GIVEN_FRAMES: usize = 4;

/// The lines beside the one of what the engine owes its peers: a controller's, and behind them an
/// access point's beacon's and its Probe Response's, which the engine writes too.
pub(crate) const LINES: usize = GIVEN_FRAMES + 2;
/// The line of the beacon.
pub(crate) const BEACON_LINE: Index<LINES> = Index::constant::<{ GIVEN_FRAMES }>();
/// The line of the Probe Response.
pub(crate) const PROBE_LINE: Index<LINES> = Index::constant::<{ GIVEN_FRAMES + 1 }>();

/// The lines of the frames that a role has.
pub trait GivenLines {
    /// So many.
    const COUNT: usize;
    /// Without a frame.
    const EMPTY: Self;

    fn lines(&self) -> &[Line];
    fn lines_mut(&mut self) -> &mut [Line];
    /// The line of the frame at `at`, below [`Self::COUNT`].
    fn at(&self, at: Index<{ GIVEN_FRAMES + 2 }>) -> &Line;
    fn at_mut(&mut self, at: Index<{ GIVEN_FRAMES + 2 }>) -> &mut Line;
}

impl<const N: usize> GivenLines for [Line; N] {
    const COUNT: usize = N;
    const EMPTY: Self = [Line::EMPTY; N];

    fn lines(&self) -> &[Line] {
        self
    }
    fn lines_mut(&mut self) -> &mut [Line] {
        self
    }
    fn at(&self, at: Index<LINES>) -> &Line {
        Index::<N>::residue(at.get()).entry(self)
    }
    fn at_mut(&mut self, at: Index<LINES>) -> &mut Line {
        Index::<N>::residue(at.get()).slot(self)
    }
}

/// A role as its controller commands the engine.
pub trait Commanding: InterfaceRole {
    /// The lines of its frames, its controller's first.
    type Given: GivenLines;
    /// So many are its controller's.
    const CONTROLLERS: usize;
    /// The place of its own TSF; none of a station's.
    type Clock<'id>: From<Self::Tsf<'id>>;
    /// The radio stopped, and the TSF with it.
    fn rests<'id>(clock: &mut Self::Clock<'id>, stopped: &Stopped<'id>);
}

/// One: its frames go in one row, a ticket after another.
impl Commanding for Station {
    type Given = [Line; 1];
    const CONTROLLERS: usize = 1;
    type Clock<'id> = ();
    fn rests<'id>(_clock: &mut Self::Clock<'id>, _stopped: &Stopped<'id>) {}
}

impl Commanding for AccessPoint {
    type Given = [Line; LINES];
    const CONTROLLERS: usize = GIVEN_FRAMES;
    type Clock<'id> = TsfPlace<'id>;
    fn rests<'id>(clock: &mut Self::Clock<'id>, stopped: &Stopped<'id>) {
        clock.rest(stopped);
    }
}

/// The names of the frames of an interface's lines, in the order they are laid.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Names(u8);

impl Names {
    pub(crate) const NONE: Self = Self(0);

    /// The name of the next frame, of `kind`.
    pub(crate) const fn next(self, kind: OwnKind) -> OwnId {
        OwnId {
            kind,
            serial: self.0.wrapping_add(1),
        }
    }

    /// The frame `id` was laid.
    pub(crate) const fn laid(&mut self, id: OwnId) {
        self.0 = id.serial;
    }
}

/// A frame of a line, as its record names it: what it is, and which one. The numbers wrap, and
/// [`GIVEN_FRAMES`] and one lie at a time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnId {
    pub(crate) kind: OwnKind,
    serial: u8,
}

impl OwnId {
    /// Whether it was laid before `other`, which lies beside it.
    const fn before(self, other: Self) -> bool {
        let distance = other.serial.wrapping_sub(self.serial);
        distance != 0 && distance < 1 << 7
    }
}

/// Where a frame of a line lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lane {
    /// In this list of its interface's own.
    Own(OwnList),
    /// Behind the data of this TID of the interface's peer at this place, whose numbers it takes.
    Tid(PeerAt, WmmUserPriority),
}

/// The place of a peer among those of its interface, whose lanes are of one type however many it
/// has.
pub(crate) type PeerAt = Index<{ 1 << 8 }>;

/// How a frame goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Manner {
    /// What answers it, with its rate and how often it goes.
    pub(crate) plan: Single<ManagementTxPlan, ManagementTxPlan>,
    /// From this moment on it does not go; none for a frame that goes as long as it is needed.
    pub(crate) until: Option<Instant>,
    /// On which channel.
    pub(crate) goes: LiesFor,
}

impl Manner {
    /// Whether a frame after `attempts` is not to go at `now`.
    pub(crate) fn over(&self, attempts: u8, now: Instant) -> bool {
        attempts >= self.plan.held().attempts() || self.late(now)
    }

    /// Whether its time is over at `now`.
    fn late(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| until <= now)
    }
}

/// A frame of the line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Lying {
    pub(crate) id: OwnId,
    pub(crate) lane: Lane,
    /// The link that it goes by; the one before any for a frame of none.
    pub(crate) link: LinkSerial,
    pub(crate) manner: Manner,
    is: Is,
    /// Its attempts so far.
    tries: Tries,
}

impl Lying {
    /// Whether it goes yet at `now`: it waits for the air or is on it, and its time is not over.
    fn goes(&self, now: Instant) -> bool {
        self.is != Is::Over && !self.manner.late(now)
    }

    /// Whether it waits for the air.
    pub(crate) const fn waits(&self) -> bool {
        matches!(self.is, Is::Waiting | Is::Missed)
    }

    /// Whether it was laid before `other`.
    pub(crate) fn before(&self, other: &Self) -> bool {
        self.id.before(other.id)
    }

    /// The one of the two that was laid first.
    pub(crate) fn first<'l>(one: &'l Self, other: &'l Self) -> &'l Self {
        if other.id.before(one.id) { other } else { one }
    }

    /// Whether a frame of one of `lines` waits before it for the same place, in whichever own list:
    /// the frames for one place go in the order they were laid.
    pub(crate) fn follows<'l>(&self, mut lines: impl Iterator<Item = &'l Line>) -> bool {
        lines.any(|line| {
            line.lies().is_some_and(|other| {
                matches!(other.lane, Lane::Own(_))
                    && other.manner.goes == self.manner.goes
                    && other.waits()
                    && other.id.before(self.id)
            })
        })
    }

    /// Whether the frame of one of `lines` waits before it in one list; it is none before itself.
    fn behind<'l>(&self, mut lines: impl Iterator<Item = &'l Line>) -> bool {
        lines.any(|line| {
            line.lies().is_some_and(|other| {
                other.lane == self.lane && other.is != Is::Out && other.id.before(self.id)
            })
        })
    }
}

/// What the frame does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    /// It waits for the air, and its turn is before the data's of its category.
    Waiting,
    /// It missed, and waits for the air behind one chain of that data, if there is any: a peer that
    /// answers nothing keeps the others waiting for one attempt and not for a whole plan.
    Missed,
    /// It is not to go any more, and leaves the port as it comes to the head of its list.
    Over,
    /// It is on the air: its chain's end says what becomes of it.
    Out,
}

/// What a line holds.
///
/// Its tag is a word of its own, and nothing is its zero: the lines of a role without a frame are laid in their
/// place by zeros. With the tag in a gap of another variant's fields they are a constant that is copied there, 336
/// octets of an access point's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum Holds {
    Nothing,
    Lies(Lying),
    /// The frame came to this, and its writer has not read it.
    Ended(OwnId, LinkSerial, Fate),
}

/// A writer's line.
#[derive(Clone, Copy, Debug)]
pub struct Line(Holds);

impl Line {
    pub(crate) const EMPTY: Self = Self(Holds::Nothing);

    /// Whether the line has room for a frame.
    #[optimize(speed)] pub(crate) const fn is_empty(&self) -> bool {
        matches!(self.0, Holds::Nothing)
    }

    /// The frame `id` was laid in `lane`, of the link `link`.
    pub(crate) const fn laid(&mut self, id: OwnId, lane: Lane, link: LinkSerial, manner: Manner) {
        self.0 = Holds::Lies(Lying {
            id,
            lane,
            link,
            manner,
            is: Is::Waiting,
            tries: Tries::NONE,
        });
    }

    /// The frame that lies in the port.
    #[optimize(speed)] pub(crate) const fn lies(&self) -> Option<&Lying> {
        match &self.0 {
            Holds::Lies(lying) => Some(lying),
            Holds::Nothing | Holds::Ended(..) => None,
        }
    }

    /// Whether the frame goes yet at `now`.
    pub(crate) fn goes(&self, now: Instant) -> bool {
        self.lies().is_some_and(|lying| lying.goes(now))
    }

    /// Where the frame waits; none that is over or on the air.
    #[optimize(speed)] pub(crate) fn waits(&self) -> Option<Lane> {
        self.lies()
            .filter(|lying| lying.waits())
            .map(|lying| lying.lane)
    }

    /// The frame that `id` names, while it lies there.
    pub(crate) fn of(&self, id: OwnId) -> Option<&Lying> {
        self.lies().filter(|lying| lying.id == id)
    }

    /// `came` of a frame of the line.
    #[optimize(speed)] pub(crate) fn came(&mut self, came: Came) {
        let Holds::Lies(lying) = &mut self.0 else {
            return;
        };
        match came {
            Came::Went(id) if id == lying.id => lying.is = Is::Out,
            Came::Stays(id, tries) if id == lying.id => {
                lying.is = Is::Missed;
                lying.tries = tries;
            }
            Came::Left(id, fate) if id == lying.id => {
                self.0 = Holds::Ended(id, lying.link, fate);
            }
            Came::Nothing | Came::Went(_) | Came::Stays(..) | Came::Left(..) => {}
        }
    }

    /// What the last frame came to, with the link that it went by, while nobody has read it.
    #[optimize(speed)] pub(crate) const fn ended(&self) -> Option<(OwnId, LinkSerial, Fate)> {
        match self.0 {
            Holds::Ended(id, link, fate) => Some((id, link, fate)),
            Holds::Nothing | Holds::Lies(_) => None,
        }
    }

    /// Its writer read what its frame came to.
    pub(crate) fn read(&mut self) {
        if self.ended().is_some() {
            self.0 = Holds::Nothing;
        }
    }

    /// Whether the frame at the head of the own list `list` is the line's, and missed;
    /// `lines` are the interface's.
    pub(crate) fn missed<'l>(&self, list: OwnList, lines: impl Iterator<Item = &'l Self>) -> bool {
        self.lies().is_some_and(|lying| {
            lying.is == Is::Missed && lying.lane == Lane::Own(list) && !lying.behind(lines)
        })
    }

    /// A chain of `category`'s data went: the frame that missed there has its turn.
    #[optimize(speed)] pub(crate) fn passed(&mut self, category: WmmAccessCategory) {
        if let Holds::Lies(lying) = &mut self.0
            && lying.is == Is::Missed
            && let Lane::Own(list) = lying.lane
            && list.contender() == TxContender::Category(category)
        {
            lying.is = Is::Waiting;
        }
    }

    /// When the frame that waits is over.
    #[optimize(speed)] pub(crate) fn until(&self) -> Option<Instant> {
        self.lies()
            .filter(|lying| lying.waits())
            .and_then(|lying| lying.manner.until)
    }

    /// Whether the frame that waits is over at `now`, by its time or by what `stands` says of its
    /// link and of the channel that it is for. One on the air is not: its chain's end says.
    pub(crate) fn look(&mut self, now: Instant, stands: impl FnOnce(&Lying) -> bool) {
        if let Holds::Lies(lying) = &mut self.0
            && lying.waits()
            && (lying.manner.late(now) || !stands(lying))
        {
            lying.is = Is::Over;
        }
    }

    /// The interface's own list that the frame of the line, which is over, leaves now: none of
    /// `lines`, the interface's, is before it there.
    pub(crate) fn leaves<'l>(&self, lines: impl Iterator<Item = &'l Self>) -> Option<OwnList> {
        let over = self.lies().filter(|lying| lying.is == Is::Over)?;
        let Lane::Own(list) = over.lane else {
            return None;
        };
        (!over.behind(lines)).then_some(list)
    }

    /// The peer and the TID among whose data the frame of the line lies, which is over.
    pub(crate) fn over_behind(&self) -> Option<(PeerAt, WmmUserPriority)> {
        let over = self.lies().filter(|lying| lying.is == Is::Over)?;
        match over.lane {
            Lane::Tid(peer, tid) => Some((peer, tid)),
            Lane::Own(_) => None,
        }
    }

    /// The frame of the line, which is over in an own list, is given up while others wait before
    /// it: a list is withdrawn from its head, so its record has no line any more and leaves unsent
    /// as it comes there. Its writer waits for none of them.
    pub(crate) fn given_up(&mut self) {
        if self
            .lies()
            .is_some_and(|lying| lying.is == Is::Over && matches!(lying.lane, Lane::Own(_)))
        {
            self.rest();
        }
    }

    /// The frame that waits is over when the one of `beside`, another line, is and lies behind
    /// it: it is taken out for that one to leave.
    pub(crate) fn gives_way(&mut self, beside: &Self) {
        let held = beside
            .lies()
            .is_some_and(|other| other.is == Is::Over && other.behind(core::iter::once(&*self)));
        if held && let Holds::Lies(lying) = &mut self.0 {
            lying.is = Is::Over;
        }
    }

    /// What waited in `lane` was withdrawn, the frame that waits there with it.
    pub(crate) fn withdrawn(&mut self, lane: Lane) {
        if let Holds::Lies(lying) = self.0
            && lying.lane == lane
            && lying.is != Is::Out
        {
            self.rest();
        }
    }

    /// The frame that lies in the port is given up, or was withdrawn: nothing more is known of it.
    /// One that was on the air as the radio stopped may have been received.
    pub(crate) fn rest(&mut self) {
        if let Holds::Lies(lying) = self.0 {
            let fate = match lying.is {
                Is::Out => Fate::Unanswered,
                Is::Waiting | Is::Missed | Is::Over => Fate::withdrawn(lying.tries),
            };
            self.0 = Holds::Ended(lying.id, lying.link, fate);
        }
    }

    /// The line, for the search that merges equal states: a frame's name tells it from those
    /// before it, and no state has two.
    #[cfg(test)]
    pub(crate) fn key(&self) -> std::string::String {
        match self.0 {
            Holds::Nothing => "-".into(),
            Holds::Lies(lying) => std::format!(
                "{:?} {:?} {:?} {:?} {:?}",
                lying.id.kind,
                lying.lane,
                lying.link,
                lying.is,
                lying.tries
            ),
            Holds::Ended(id, _, fate) => std::format!("{:?} {fate:?}", id.kind),
        }
    }
}
