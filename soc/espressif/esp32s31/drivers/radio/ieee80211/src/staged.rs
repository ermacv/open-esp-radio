//! Where a received unit lies from the ring's queue to its return: the staging places of the
//! port's round.
//!
//! A unit comes down from the ring's service, is read once and takes a place, or goes back at
//! once, counted, where the port cannot vouch for it or no rule asks for it. As the engine takes
//! it, its buffer's owner goes with it, and the place keeps what the unit is and the evidence of
//! it; a joined unit's octets stay in its long place, which the table holds. A place whose unit is
//! on loan stays taken until a loan comes home: which one is of no weight, for a lent place holds
//! nothing and nobody names it.
//!
//! It serves no ring and pends nobody: whoever composes the round says when units are down and
//! learns from each step whether something went up.

use core::marker::PhantomData;
use core::task::Context;

use crate::walk::{Down, Place};
use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::receive::FLOOR;
use oer_ip_espressif_wifi_mac_receive_order::FrameBytes;
use oer_portable_memory_dma::arena::{Arena, Beyond, Brand, Handle, HandleSet, Home};
use oer_portable_values_bounded::{Index, Length};
use oer_portable_values_counter::Reading;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::{
    JoinedUnits, PLACES as PLACES_OF_ROUND, PlaceSet, Rest, RxCryptoStatus, RxEvidence, RxHead,
    RxHeader, Signal, Staged, StagedPlaces, Taken,
};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};

mod unit;

pub use unit::{HeldUnit, LentUnit, LongHeld, LongLoan};

use crate::{
    PortEnds,
    received::{self, HEADER, Mic, UnitMeta, Unvouched},
};

/// Whether some interface's receive rule asks for a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    /// One does.
    For,
    /// None does: the MAC passes more than the rules say.
    ByNone,
}

/// What the port knows of its installation and a unit's header does not say.
pub trait Reception {
    /// Whether the interfaces' rules ask for the frame `head`.
    fn asks(&self, head: &RxHead) -> Asked;
    /// What a checked MIC of the frame `header`, which began at `began`, says of the keys installed
    /// now.
    fn verified(&self, header: &RxHeader, began: Reading<MacTime>) -> RxCryptoStatus;
    /// The channel received on.
    fn channel(&self) -> Channel;
    /// The noise floor received over.
    fn noise(&self) -> Dbm;
}

/// The units that went back unread, by why: the port's diagnostic record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Returned {
    /// The MAC ended their reception with a state that is not success.
    pub state: u32,
    /// HE-SIG-B lay before the frame.
    pub he_sig_b: u32,
    /// Their lengths did not agree.
    pub length: u32,
    /// They were neither data, management nor control.
    pub unread: u32,
    /// No rule asked for them.
    pub unasked: u32,
}

impl Returned {
    fn count(&mut self, why: Why) {
        let count = match why {
            Why::Unvouched(Unvouched::State(_)) => &mut self.state,
            Why::Unvouched(Unvouched::HeSigB) => &mut self.he_sig_b,
            Why::Unvouched(Unvouched::Length) => &mut self.length,
            Why::Unread => &mut self.unread,
            Why::Unasked => &mut self.unasked,
        };
        *count = count.saturating_add(1);
    }
}

/// Whether something went up to the ring: whoever serves it is told then.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Up {
    /// A spare or a long place did.
    Something,
    /// Nothing did.
    Nothing,
}

/// Why a unit goes back unread.
enum Why {
    Unvouched(Unvouched),
    Unread,
    Unasked,
}

impl Why {
    const LENGTH: Self = Self::Unvouched(Unvouched::Length);
}

/// Where a unit lies that left the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lies {
    /// In a buffer.
    Buffer,
    /// In a long place, of which the network may have all but one.
    Long,
}

/// What a staging place holds.
enum Holds<B: Brand, const L: usize> {
    Nothing,
    /// A unit that nobody took yet, in its buffer, whose handle's span is the frame.
    ///
    /// The bare handle, and no [`Held`]: that one goes to the set of the loans' home, and an opening frees
    /// a lent place for each it finds there, so one of a unit that nobody took would free another's.
    /// Each way out of this variant gives the handle on: [`Staging::take`], [`Staging::close`] and
    /// [`Staging::stop`].
    Buffer(Handle<B>),
    /// A unit that nobody took yet, joined into a long place.
    Joined(Place<'static, L>),
    /// Nothing of the unit that was taken from here and may be lent to the network: its octets are its
    /// owner's.
    Taken(Lies),
    /// The same of the unit in the last long place, which the network is not lent.
    TakenLast,
    /// The place of a unit on loan.
    Lent(Lies),
}

/// What stands for the unit of a place that never had one: nobody reads it.
const VACANT: Staged<UnitMeta> = Staged::vacant(UnitMeta::vacant(
    match Channel::ghz2_4(1, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("channel 1 is a channel"),
    },
));

struct Stage<B: Brand, const L: usize> {
    /// What the unit is, the last one's where the place holds none.
    unit: Staged<UnitMeta>,
    /// Its frame's octets, which its owner is told of a long place.
    octets: Length<{ u16::MAX as usize }>,
    holds: Holds<B, L>,
}

/// The proof that no staging place is taken, by a unit, its reader or its loan. It borrows the
/// places, so none is taken while it lives.
#[derive(Clone, Copy, Debug)]
pub struct PlacesHome<'s> {
    of: PhantomData<&'s ()>,
}

/// The staging places of a port, `STAGING` of them, over the buffers of the brand that `H` is the
/// home of. It stays where it is built.
pub struct Staging<H: Home, const L: usize, const STAGING: usize> {
    stages: [Stage<H::Brand, L>; STAGING],
    /// Those of them that hold something: each unit that comes asks for the first that does not.
    taken: PlaceSet,
    returned: Returned,
    joined: JoinedUnits,
}

impl<H: Home, const L: usize, const STAGING: usize> Default for Staging<H, L, STAGING> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H: Home, const L: usize, const STAGING: usize> Staging<H, L, STAGING> {
    /// The places, every one free.
    pub const fn new() -> Self {
        const {
            if STAGING == 0 || STAGING > PLACES_OF_ROUND {
                panic!("a round has a bit for each staging place");
            }
            if H::Brand::FLOOR != FLOOR {
                panic!("a buffer's floor is the MAC's");
            }
        }
        Self {
            stages: [const {
                Stage {
                    unit: VACANT,
                    octets: Length::ZERO,
                    holds: Holds::Nothing,
                }
            }; STAGING],
            taken: PlaceSet::EMPTY,
            returned: Returned {
                state: 0,
                he_sig_b: 0,
                length: 0,
                unread: 0,
                unasked: 0,
            },
            joined: JoinedUnits {
                two: 0,
                three: 0,
                lent: 0,
            },
        }
    }

    /// The proof that no place is taken: every unit is home.
    ///
    /// # Errors
    ///
    /// How many are.
    pub fn home(&self) -> Result<PlacesHome<'_>, usize> {
        let free = |stage: &&Stage<H::Brand, L>| matches!(stage.holds, Holds::Nothing);
        match STAGING.saturating_sub(self.stages.iter().filter(free).count()) {
            0 => Ok(PlacesHome { of: PhantomData }),
            taken => Err(taken),
        }
    }

    /// Whether a buffer or a long place came home that no round took.
    pub fn came_home<const DOWN: usize, const PLACES: usize>(
        &self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
    ) -> Signal {
        match (H::SET.resting(), ends.long.is_empty()) {
            (0, true) => Signal::Quiet,
            _ => Signal::Raised,
        }
    }

    /// A task waits for a buffer from now on: the next that comes home wakes it. It looks behind this.
    pub fn waits(&self, cx: &Context<'_>) {
        H::SET.wait(cx.waker());
    }

    /// [`Self::came_home`], of a task that waits for one: where none came, the next that does wakes it.
    pub fn waits_for_one<const DOWN: usize, const PLACES: usize>(
        &self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
        cx: &Context<'_>,
    ) -> Signal {
        if self.came_home(ends).is_raised() {
            return Signal::Raised;
        }
        self.waits(cx);
        // One that came before it was written there told nobody.
        self.came_home(ends)
    }

    /// The same, for a long place alone.
    pub fn waits_for_long<const DOWN: usize, const PLACES: usize>(
        &self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
        cx: &Context<'_>,
    ) -> Signal {
        if ends.long.is_empty() {
            self.waits(cx);
        }
        match ends.long.is_empty() {
            true => Signal::Quiet,
            false => Signal::Raised,
        }
    }

    /// Whether a place is free for the next unit.
    #[optimize(speed)] pub fn has_room(&self) -> Signal {
        match self.free() {
            Some(_) => Signal::Raised,
            None => Signal::Quiet,
        }
    }

    /// What went back unread since the port's start.
    pub const fn returned(&self) -> Returned {
        self.returned
    }

    /// The units that the port joined.
    pub const fn joined_units(&self) -> JoinedUnits {
        self.joined
    }

    /// A round opens: every buffer that came home rests among the ring's spares, and a lent place
    /// is free for each that has one; how many were freed. A buffer without one is of a unit whose
    /// owner was dropped: its place stays taken until [`Self::stop`].
    /// So does every long place, which goes to the ring's server: that is told of it.
    #[optimize(speed)] pub fn open<const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
    ) -> (usize, Up) {
        let mut freed = 0_usize;
        let mut lent = Index::<STAGING>::every()
            .zip(&mut self.stages)
            .filter(|(_, stage)| matches!(stage.holds, Holds::Lent(Lies::Buffer)));
        while let Some(buffer) = H::SET.pick() {
            ends.spares.put(buffer);
            if let Some((at, stage)) = lent.next() {
                stage.holds = Holds::Nothing;
                self.taken = self.taken.without(at.widen());
                freed = freed.saturating_add(1);
            }
        }
        if ends.long.is_empty() {
            return (freed, Up::Nothing);
        }
        (freed.saturating_add(self.open_long(ends)), Up::Something)
    }

    /// The same of the long places alone.
    #[cold]
    fn open_long<const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
    ) -> usize {
        let mut freed = 0_usize;
        let mut lent = Index::<STAGING>::every()
            .zip(&mut self.stages)
            .filter(|(_, stage)| matches!(stage.holds, Holds::Lent(Lies::Long)));
        while let Some(place) = ends.long.take() {
            place.give_back();
            if let Some((at, stage)) = lent.next() {
                stage.holds = Holds::Nothing;
                self.taken = self.taken.without(at.widen());
                freed = freed.saturating_add(1);
            }
        }
        freed
    }

    /// The units that are down taken into the free places, in the ring's order, which `staged` says; what the port cannot
    /// give goes back at once, counted.
    #[optimize(speed)] pub fn stage<const BYTES: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
        reception: &impl Reception,
        staged: &mut StagedPlaces,
    ) -> Up {
        self.stage_by(arena, ends, (reception, staged), |buffer| {
            arena.floor(buffer).copy::<HEADER>()
        })
    }

    /// [`Self::stage`], the header of a unit in its buffer read by `header`: it lies below the
    /// floor, where the hardware alone writes.
    #[oer_portable_memory_hot::uncached]
    pub(crate) fn stage_by<const BYTES: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
        (reception, staged): (&impl Reception, &mut StagedPlaces),
        header: impl Fn(&Handle<H::Brand>) -> [u8; HEADER],
    ) -> Up {
        let mut up = Up::Nothing;
        while let Some(at) = self.free() {
            let Ok(down) = ends.down.try_receive() else {
                break;
            };
            // The unit is said where it will lie; refused, it leaves the place vacant.
            let Stage {
                unit,
                octets: length,
                holds,
            } = at.slot(&mut self.stages);
            let taken = match down {
                Down::Rebound { mut buffer, len } => {
                    let read = read(&header(&buffer), len, arena.bytes(&buffer), reception, unit)
                        .and_then(|octets| buffer.keep(octets.get()).map_err(|Beyond| Why::LENGTH));
                    match read {
                        Ok(()) => Ok(Holds::Buffer(buffer)),
                        Err(why) => {
                            ends.spares.put(buffer);
                            Err(why)
                        }
                    }
                }
                Down::Joined { place, len } => {
                    let frame = FrameBytes::new(len.get().saturating_sub(HEADER));
                    let read = place
                        .split_first_chunk::<HEADER>()
                        .ok_or(Why::LENGTH)
                        .and_then(|(header, bytes)| read(header, frame, bytes, reception, unit));
                    match read {
                        Ok(octets) => {
                            // A buffer holds as many octets as it has.
                            let count = match len.get() > H::Brand::SIZE.saturating_mul(2) {
                                false => &mut self.joined.two,
                                true => &mut self.joined.three,
                            };
                            *count = count.saturating_add(1);
                            *length = octets;
                            Ok(Holds::Joined(place))
                        }
                        Err(why) => {
                            place.give_back();
                            Err(why)
                        }
                    }
                }
            };
            match taken {
                Ok(taken) => {
                    *holds = taken;
                    self.taken = self.taken.with(at.widen());
                    staged.push(at.widen());
                }
                Err(why) => {
                    self.returned.count(why);
                    up = Up::Something;
                }
            }
        }
        up
    }

    /// Take the unit staged at `place`; `None`: none is staged there. Of the `PLACES` long places all but
    /// one may be with the network.
    #[optimize(speed)] pub fn take<const BYTES: usize, const PLACES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES_OF_ROUND>,
    ) -> Option<Taken<HeldUnit<H, L>>> {
        let stage = Self::own(place).slot(&mut self.stages);
        match core::mem::replace(&mut stage.holds, Holds::Taken(Lies::Buffer)) {
            Holds::Buffer(buffer) => Some(Taken::Lendable(HeldUnit::Buffer(arena.hold(buffer)))),
            Holds::Joined(long) => Some(self.take_long::<PLACES>(place, long)),
            other => {
                stage.holds = other;
                None
            }
        }
    }

    /// The same of a joined unit in the long place `long`.
    #[cold]
    fn take_long<const PLACES: usize>(
        &mut self,
        place: Index<PLACES_OF_ROUND>,
        long: Place<'static, L>,
    ) -> Taken<HeldUnit<H, L>> {
        const {
            if PLACES == 0 {
                panic!("a joined unit lies in a long place");
            }
        }
        let held = HeldUnit::Long(LongHeld::of(long));
        // Its own stage says yet that it lies in a buffer.
        let lent = |stage: &&Stage<H::Brand, L>| {
            matches!(
                stage.holds,
                Holds::Taken(Lies::Long) | Holds::Lent(Lies::Long)
            )
        };
        let lent = self.stages.iter().filter(lent).count();
        let stage = Self::own(place).slot(&mut self.stages);
        if lent.saturating_add(1) < PLACES {
            stage.holds = Holds::Taken(Lies::Long);
            Taken::Lendable(held)
        } else {
            stage.holds = Holds::TakenLast;
            Taken::Last(held)
        }
    }

    /// What the unit at `place` is, and the evidence of it.
    #[optimize(speed)] pub fn unit(&self, place: Index<PLACES_OF_ROUND>) -> &Staged<UnitMeta> {
        &Self::own(place).entry(&self.stages).unit
    }

    /// The frame of the unit of `held`, which was taken from `place`.
    #[optimize(speed)] pub fn held<'s, const BYTES: usize>(
        &self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES_OF_ROUND>,
        held: &'s HeldUnit<H, L>,
    ) -> &'s [u8] {
        match held {
            HeldUnit::Buffer(held) => arena.held_bytes(held),
            HeldUnit::Long(held) => held.frame(Self::own(place).entry(&self.stages).octets),
        }
    }

    /// The unit of `held`, taken from `place`, on loan: a place is taken until one comes home.
    #[optimize(speed)] pub fn lend<const BYTES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES_OF_ROUND>,
        held: HeldUnit<H, L>,
    ) -> LentUnit<H, BYTES, L> {
        let Stage { octets, holds, .. } = Self::own(place).slot(&mut self.stages);
        match held {
            HeldUnit::Buffer(held) => {
                *holds = Holds::Lent(Lies::Buffer);
                LentUnit::Buffer(arena.loan(held))
            }
            HeldUnit::Long(held) => {
                *holds = Holds::Lent(Lies::Long);
                self.joined.lent = self.joined.lent.saturating_add(1);
                LentUnit::Long(LongLoan::new(held, *octets))
            }
        }
    }

    /// The round closes: the places of `back` are free, and what lies in one goes back to the ring.
    #[optimize(speed)] pub fn close<const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
        back: PlaceSet,
    ) -> (Rest, Up) {
        let mut up = Up::Nothing;
        for (at, stage) in Index::<STAGING>::every().zip(&mut self.stages) {
            if !back.has(at.widen()) {
                continue;
            }
            self.taken = self.taken.without(at.widen());
            match core::mem::replace(&mut stage.holds, Holds::Nothing) {
                Holds::Buffer(buffer) => ends.spares.put(buffer),
                Holds::Joined(place) => place.give_back(),
                // Its owner let the buffer go: one that is home goes up for it. Which one is of no
                // weight; what else is home is the next opening's.
                Holds::Taken(Lies::Buffer) => match H::SET.pick() {
                    Some(buffer) => ends.spares.put(buffer),
                    None => continue,
                },
                Holds::Taken(Lies::Long) | Holds::TakenLast => match ends.long.take() {
                    Some(place) => place.give_back(),
                    None => continue,
                },
                // No round names a place that it staged nothing into, nor one it lent.
                Holds::Nothing | Holds::Lent(_) => continue,
            }
            up = Up::Something;
        }
        let rest = if self.free().is_some() && !ends.down.is_empty() {
            Rest::Round
        } else {
            Rest::Signal
        };
        (rest, up)
    }

    /// The radio stopped, and no engine holds a unit: what was staged and not read goes back, and
    /// the place of a unit whose owner was dropped is free. A lent one waits for its loan.
    pub fn stop<const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, PLACES>,
    ) {
        for (at, stage) in Index::<STAGING>::every().zip(&mut self.stages) {
            match core::mem::replace(&mut stage.holds, Holds::Nothing) {
                Holds::Buffer(buffer) => ends.spares.put(buffer),
                Holds::Joined(place) => place.give_back(),
                Holds::Lent(lies) => {
                    stage.holds = Holds::Lent(lies);
                    continue;
                }
                Holds::Nothing | Holds::Taken(_) | Holds::TakenLast => {}
            }
            self.taken = self.taken.without(at.widen());
        }
    }

    /// The port's own place of the round's.
    #[optimize(speed)] fn own(place: Index<PLACES_OF_ROUND>) -> Index<STAGING> {
        // The round names the places that `stage` gave it, widened: no residue changes one.
        Index::residue(place.get())
    }

    /// The first free place.
    #[optimize(speed)] fn free(&self) -> Option<Index<STAGING>> {
        let free = self
            .taken
            .first_out()
            .and_then(|at| Index::new(at.get()).ok());
        #[cfg(test)]
        {
            let mut places = Index::<STAGING>::every().zip(&self.stages);
            let first = places.find(|(_, stage)| matches!(stage.holds, Holds::Nothing));
            assert_eq!(free, first.map(|(at, _)| at));
        }
        free
    }
}

/// Say in `unit` what the unit behind `header` is, of which the ring wrote `written` octets at the
/// head of `bytes`, and the evidence of it: its frame's octets, or why it goes back, with which
/// `unit` says nothing.
#[oer_portable_memory_hot::uncached]
fn read(
    header: &[u8; HEADER],
    written: FrameBytes,
    bytes: &[u8],
    reception: &impl Reception,
    unit: &mut Staged<UnitMeta>,
) -> Result<Length<{ u16::MAX as usize }>, Why> {
    let vouched = match received::frame(header, written) {
        Ok(vouched) => Some(vouched),
        Err(Unvouched::State(received::KEYLESS)) => None,
        Err(why) => return Err(Why::Unvouched(why)),
    };
    let octets = match &vouched {
        Some(vouched) => vouched.octets,
        None => received::KEYLESS_OCTETS,
    };
    let frame = bytes.get(..octets.get()).ok_or(Why::LENGTH)?;
    let Staged { head, meta } = unit;
    head.read(frame).ok_or(Why::Unread)?;
    let Some(vouched) = vouched else {
        return keyless(written, reception, unit);
    };
    if reception.asks(head) == Asked::ByNone {
        return Err(Why::Unasked);
    }
    let crypto = match (&*head, vouched.mic) {
        (RxHead::Frame(header), Mic::Checked) if header.control.protected() => {
            RxEvidence::HardwareObserved(reception.verified(header, vouched.began()))
        }
        // A MIC cut from a frame that says it had none.
        (_, Mic::Checked) => return Err(Why::LENGTH),
        // Sealed as it was sent: the MAC had no key for it, or leaves it to its reader.
        (RxHead::Frame(header), Mic::AsSent) if header.control.protected() => {
            RxEvidence::Unavailable
        }
        (_, Mic::AsSent) => RxEvidence::HardwareObserved(RxCryptoStatus::Unprotected),
    };
    *meta = vouched.meta(reception.channel(), reception.noise(), crypto);
    Ok(octets)
}

/// The rest of [`read`] of a frame whose key the MAC lacks: its header is what the unit says, and it has no octets. One that is
/// shorter than what the MAC writes of these, or that no rule asks for, goes back as any other state.
#[cold]
#[inline(never)]
fn keyless(
    written: FrameBytes,
    reception: &impl Reception,
    Staged { head, meta }: &mut Staged<UnitMeta>,
) -> Result<Length<{ u16::MAX as usize }>, Why> {
    if written.get() < received::KEYLESS_OCTETS.get()
        || head.without_key().is_none()
        || reception.asks(head) == Asked::ByNone
    {
        return Err(Why::Unvouched(Unvouched::State(received::KEYLESS)));
    }
    *meta = UnitMeta::vacant(reception.channel());
    Ok(Length::ZERO)
}

#[cfg(test)]
mod tests;
