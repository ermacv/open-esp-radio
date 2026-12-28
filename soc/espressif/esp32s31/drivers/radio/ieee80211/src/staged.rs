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

use oer_ip_espressif_modem_pwr_block::MacTime;
use oer_ip_espressif_wifi_mac_block::receive::FLOOR;
use oer_ip_espressif_wifi_mac_receive_order::FrameBytes;
use oer_portable_memory_dma::arena::{Arena, Beyond, Brand, Handle, HandleSet, Held, Home, Loan};
use oer_portable_values_bounded::{Index, Length};
use oer_portable_values_counter::Reading;
use oer_protocols_ieee80211_contracts_lower_mac::{
    PLACES, PlaceSet, Rest, RxCryptoStatus, RxEvidence, RxHead, RxHeader, Signal, Staged,
    StagedPlaces, Taken,
};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::power::Dbm;
use oer_soc_espressif_esp32s31_hal::layouts::WifiRxControlPrefix;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, Place};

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
    /// Optional octets lay before the frame.
    pub optional: u32,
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
            Why::Unvouched(Unvouched::Optional) => &mut self.optional,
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

/// A long place with the joined unit in it.
struct Joined<const L: usize> {
    place: Place<'static, L>,
    /// Its frame's octets, behind the header.
    octets: Length<{ u16::MAX as usize }>,
}

impl<const L: usize> Joined<L> {
    fn bytes(&self) -> &[u8] {
        let frame = self.place.get(HEADER..).unwrap_or(&[]);
        frame.get(..self.octets.get()).unwrap_or(frame)
    }
}

/// What a staging place holds.
enum Holds<B: Brand, const L: usize> {
    Nothing,
    /// A unit that nobody took yet, in its buffer, whose handle's span is the frame.
    Buffer(Handle<B>),
    /// A unit joined into a long place, taken or not.
    Joined(Joined<L>),
    /// Nothing of the unit that was taken from here: its buffer is its owner's.
    Taken,
    /// The place of a unit on loan.
    Lent,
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
    holds: Holds<B, L>,
    /// The cycle in which it landed.
    landed: u32,
    /// The MAC's time of its PPDU's begin.
    began: u32,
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
    returned: Returned,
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
            if STAGING == 0 || STAGING > PLACES {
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
                    holds: Holds::Nothing,
                    landed: 0,
                    began: 0,
                }
            }; STAGING],
            returned: Returned {
                state: 0,
                optional: 0,
                length: 0,
                unread: 0,
                unasked: 0,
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

    /// Whether a buffer came home that no round took.
    pub fn came_home(&self) -> Signal {
        match H::SET.resting() {
            0 => Signal::Quiet,
            _ => Signal::Raised,
        }
    }

    /// Whether a place is free for the next unit.
    pub fn has_room(&self) -> Signal {
        match self.free() {
            Some(_) => Signal::Raised,
            None => Signal::Quiet,
        }
    }

    /// What went back unread since the port's start.
    pub const fn returned(&self) -> Returned {
        self.returned
    }

    /// A round opens: every buffer that came home rests among the ring's `spares`, and a lent place
    /// is free for each that has one; how many were freed. A buffer without one is of a unit whose
    /// owner was dropped: its place stays [`Holds::Taken`] until [`Self::stop`].
    pub fn open(&mut self, spares: &HandleSet<H::Brand>) -> usize {
        let mut freed = 0_usize;
        let mut lent = self
            .stages
            .iter_mut()
            .filter(|stage| matches!(stage.holds, Holds::Lent));
        while let Some(buffer) = H::SET.pick() {
            spares.put(buffer);
            if let Some(stage) = lent.next() {
                stage.holds = Holds::Nothing;
                freed = freed.saturating_add(1);
            }
        }
        freed
    }

    /// The units that are down taken into the free places, in the ring's order, which `staged` says; what the port cannot
    /// give goes back at once, counted.
    pub fn stage<const BYTES: usize, const DOWN: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        ends: &mut PortEnds<HandleSet<H::Brand>, L, DOWN>,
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
    pub(crate) fn stage_by<const BYTES: usize, const DOWN: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        ends: &mut PortEnds<HandleSet<H::Brand>, L, DOWN>,
        (reception, staged): (&impl Reception, &mut StagedPlaces),
        header: impl Fn(&Handle<H::Brand>) -> [u8; HEADER],
    ) -> Up {
        let mut up = Up::Nothing;
        while let Some(at) = self.free() {
            let Some((down, cycle)) = ends.gathered.pop_front() else {
                break;
            };
            // The unit is said where it will lie; refused, it leaves the place vacant.
            let Stage {
                unit,
                holds,
                landed,
                began,
            } = at.slot(&mut self.stages);
            *landed = cycle;
            let taken = match down {
                Down::Rebound { mut buffer, len } => {
                    let head = header(&buffer);
                    if let Some(prefix) = head.first_chunk() {
                        *began = WifiRxControlPrefix::new(prefix).timestamp().value();
                    }
                    let read = read(&head, len, arena.bytes(&buffer), reception, unit)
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
                        // Its place is one of the ring's few, in ordinary memory: it is
                        // copied, never lent.
                        Ok(octets) => Ok(Holds::Joined(Joined { place, octets })),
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

    /// Take the unit staged at `place`; `None`: none is staged there.
    pub fn take<const BYTES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES>,
    ) -> Option<Taken<Held<H>>> {
        let stage = Self::own(place).slot(&mut self.stages);
        match core::mem::replace(&mut stage.holds, Holds::Taken) {
            Holds::Buffer(buffer) => Some(Taken::Lendable(arena.hold(buffer))),
            other => {
                let joined = matches!(other, Holds::Joined(_));
                stage.holds = other;
                joined.then_some(Taken::Joined)
            }
        }
    }

    /// The cycle in which the unit at `place` landed.
    pub(crate) fn landed(&self, place: Index<PLACES>) -> u32 {
        Self::own(place).entry(&self.stages).landed
    }

    /// The MAC's time of the PPDU's begin, of the unit at `place`.
    pub(crate) fn began(&self, place: Index<PLACES>) -> u32 {
        Self::own(place).entry(&self.stages).began
    }

    /// The places that are taken.
    pub(crate) fn taken(&self) -> usize {
        let taken = |stage: &&Stage<H::Brand, L>| !matches!(stage.holds, Holds::Nothing);
        self.stages.iter().filter(taken).count()
    }

    /// What the unit at `place` is, and the evidence of it.
    pub fn unit(&self, place: Index<PLACES>) -> &Staged<UnitMeta> {
        &Self::own(place).entry(&self.stages).unit
    }

    /// The frame of the joined unit at `place`. Its handle alone asks, which was made as the long
    /// place lay here and goes before it does; no type says so, for the handle is an index and
    /// the place is this table's: another place holds no octets.
    pub fn joined(&self, place: Index<PLACES>) -> &[u8] {
        match &Self::own(place).entry(&self.stages).holds {
            Holds::Joined(joined) => joined.bytes(),
            Holds::Nothing | Holds::Buffer(_) | Holds::Taken | Holds::Lent => &[],
        }
    }

    /// The unit of `held`, taken from `place`, on loan: a place is taken until one comes home.
    pub fn lend<const BYTES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES>,
        held: Held<H>,
    ) -> Loan<H, BYTES> {
        Self::own(place).slot(&mut self.stages).holds = Holds::Lent;
        arena.loan(held)
    }

    /// The round closes: the places of `back` are free, and what lies in one goes back to the ring.
    pub fn close<const DOWN: usize>(
        &mut self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN>,
        back: PlaceSet,
    ) -> (Rest, Up) {
        let mut up = Up::Nothing;
        for (at, stage) in Index::<STAGING>::every().zip(&mut self.stages) {
            if !back.has(at.widen()) {
                continue;
            }
            match core::mem::replace(&mut stage.holds, Holds::Nothing) {
                Holds::Buffer(buffer) => ends.spares.put(buffer),
                Holds::Joined(Joined { place, .. }) => place.give_back(),
                // Its owner let the buffer go: one that is home goes up for it. Which one is of no
                // weight; what else is home is the next opening's.
                Holds::Taken => match H::SET.pick() {
                    Some(buffer) => ends.spares.put(buffer),
                    None => continue,
                },
                // No round names a place that it staged nothing into, nor one it lent.
                Holds::Nothing | Holds::Lent => continue,
            }
            up = Up::Something;
        }
        let rest = if self.free().is_some() && !(ends.down.is_empty() && ends.gathered.is_empty()) {
            Rest::Round
        } else {
            Rest::Signal
        };
        (rest, up)
    }

    /// The radio stopped, and no engine holds a unit: what was staged and not read goes back, and
    /// the place of a unit whose owner was dropped is free. A lent one waits for its loan.
    pub fn stop<const DOWN: usize>(&mut self, ends: &PortEnds<HandleSet<H::Brand>, L, DOWN>) {
        for stage in &mut self.stages {
            match core::mem::replace(&mut stage.holds, Holds::Nothing) {
                Holds::Buffer(buffer) => ends.spares.put(buffer),
                Holds::Joined(Joined { place, .. }) => place.give_back(),
                Holds::Lent => stage.holds = Holds::Lent,
                Holds::Nothing | Holds::Taken => {}
            }
        }
    }

    /// The port's own place of the round's.
    fn own(place: Index<PLACES>) -> Index<STAGING> {
        // The round names the places that `stage` gave it, widened: no residue changes one.
        Index::residue(place.get())
    }

    /// The first free place.
    fn free(&self) -> Option<Index<STAGING>> {
        Index::every()
            .zip(&self.stages)
            .find(|(_, stage)| matches!(stage.holds, Holds::Nothing))
            .map(|(at, _)| at)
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
    let vouched = received::frame(header, written).map_err(Why::Unvouched)?;
    let octets = vouched.octets;
    let frame = bytes.get(..octets.get()).ok_or(Why::LENGTH)?;
    let Staged { head, meta } = unit;
    *head = RxHead::of(frame).ok_or(Why::Unread)?;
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
    *meta = vouched
        .meta(reception.channel(), reception.noise())
        .with_crypto(crypto);
    Ok(octets)
}

#[cfg(test)]
mod tests;
