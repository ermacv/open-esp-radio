//! Where a received unit lies from the ring's queue to its return: the staging places of the
//! port's round.
//!
//! A unit comes down from the ring's service, is read once and takes a place, or goes back at
//! once, counted, where the port cannot vouch for it or no rule asks for it. In its place it is
//! read, rewritten, and then lent or returned. A place whose unit is on loan stays taken until a
//! loan comes home: which one is of no weight, for a lent place holds nothing and nobody names it.
//!
//! It serves no ring and pends nobody: whoever composes the round says when units are down and
//! learns from each step whether something went up.

use oer_portable_memory_dma::arena::{Arena, Beyond, Brand, Handle, HandleSet, Home, Loan};
use oer_portable_memory_hand_over::AffineSpscSender;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    EthernetAddresses, Lendable, OutsideTheUnit, PLACES, PlaceSet, Rest, RxCryptoStatus,
    RxEvidence, RxHead, RxHeader, RxMeta, Staged, StagedPlaces, data::Sealed,
};
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::{Down, FrameBytes, Place};

use crate::{
    PortEnds,
    received::{self, HEADER, Mic, Unvouched},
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
    /// What a checked MIC of the frame `header` says of the keys installed now.
    fn verified(&self, header: &RxHeader) -> RxCryptoStatus;
    /// The channel received on.
    fn channel(&self) -> Channel;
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

    fn bytes_mut(&mut self) -> &mut [u8] {
        let frame = self.place.get_mut(HEADER..).unwrap_or(&mut []);
        let end = self.octets.get().min(frame.len());
        frame.get_mut(..end).unwrap_or(&mut [])
    }
}

/// What a staging place holds.
enum Holds<B: Brand, const L: usize> {
    Nothing,
    /// A unit in its buffer, whose handle's span is the frame.
    Buffer(Handle<B>),
    /// A unit joined into a long place.
    Joined(Joined<L>),
    /// The place of a unit on loan.
    Lent,
}

/// What stands for the unit of a place that never had one: nobody reads it.
const VACANT: Staged<RxMeta> = Staged::vacant(RxMeta::unavailable(
    match Channel::ghz2_4(1, ChannelWidth::Mhz20) {
        Ok(channel) => channel,
        Err(_) => panic!("channel 1 is a channel"),
    },
));

struct Stage<B: Brand, const L: usize> {
    /// What the unit is, the last one's where the place holds none.
    unit: Staged<RxMeta>,
    holds: Holds<B, L>,
}

/// The staging places of a port, `STAGING` of them, over the buffers of the brand that `H` is the
/// home of. It stays where it is built.
pub struct Staging<H: Home, const L: usize, const STAGING: usize> {
    stages: [Stage<H::Brand, L>; STAGING],
    returned: Returned,
}

impl<H: Home, const L: usize, const STAGING: usize> Staging<H, L, STAGING> {
    /// The places, every one free.
    ///
    /// The arena's buffers are the ring's `RING`, one a staging place and `RESERVE` more, and the
    /// queue down, of `DOWN` cells, has one for every spare and each of the `LONG` long places: so
    /// no unit's way down is ever full, and a place is what a unit waits for. Another count does
    /// not build.
    ///
    /// ```
    /// # use oer_portable_memory_dma::arena::{HandleSet, Home};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::Staging;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 5, size 128, floor 64,
    /// #         placed by oer_soc_espressif_esp32s31_hal::dma_static in block "doc_staged";
    /// # }
    /// # struct Port;
    /// # static SET: HandleSet<Rx> = HandleSet::new();
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: &'static HandleSet<Rx> = &SET;
    /// #     fn came() {}
    /// # }
    /// // Five buffers: two in the ring, two staging places, one more.
    /// let _ = Staging::<Port, 192, 2>::new::<2, 1, 4, 1>();
    /// ```
    ///
    /// ```compile_fail,E0080
    /// # use oer_portable_memory_dma::arena::{HandleSet, Home};
    /// # use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::staged::Staging;
    /// # oer_portable_memory_dma::arena! {
    /// #     Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 5, size 128, floor 64,
    /// #         placed by oer_soc_espressif_esp32s31_hal::dma_static in block "doc_staged";
    /// # }
    /// # struct Port;
    /// # static SET: HandleSet<Rx> = HandleSet::new();
    /// # impl Home for Port {
    /// #     type Brand = Rx;
    /// #     const SET: &'static HandleSet<Rx> = &SET;
    /// #     fn came() {}
    /// # }
    /// // A cell too few in the queue down.
    /// let _ = Staging::<Port, 192, 2>::new::<2, 1, 3, 1>();
    /// ```
    pub const fn new<
        const RING: usize,
        const RESERVE: usize,
        const DOWN: usize,
        const LONG: usize,
    >() -> Self {
        const {
            if STAGING == 0 || STAGING > PLACES {
                panic!("a round has a bit for each staging place");
            }
            if H::Brand::COUNT != RING + STAGING + RESERVE {
                panic!("the arena is the ring, a buffer a staging place, and the reserve");
            }
            if DOWN < STAGING + RESERVE + LONG {
                panic!("the queue down has a cell for every spare and every long place");
            }
            if H::Brand::FLOOR != HEADER {
                panic!("a buffer's floor is the receive header");
            }
        }
        Self {
            stages: [const {
                Stage {
                    unit: VACANT,
                    holds: Holds::Nothing,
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

    /// What went back unread since the port's start.
    pub const fn returned(&self) -> Returned {
        self.returned
    }

    /// A round opens: every loan that came home rests among the ring's `spares`, and a lent place
    /// is free for each; how many.
    pub fn open(&mut self, spares: &HandleSet<H::Brand>) -> usize {
        let mut home = 0_usize;
        for stage in &mut self.stages {
            if !matches!(stage.holds, Holds::Lent) {
                continue;
            }
            let Some(buffer) = H::SET.pick() else {
                break;
            };
            spares.put(buffer);
            stage.holds = Holds::Nothing;
            home = home.saturating_add(1);
        }
        home
    }

    /// The units that are down taken into the free places, in the ring's order; what the port cannot
    /// give goes back at once, counted.
    pub fn stage<const BYTES: usize, const DOWN: usize, const LONG: usize>(
        &mut self,
        seal: &Sealed,
        arena: &Arena<H::Brand, BYTES>,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, LONG>,
        reception: &impl Reception,
    ) -> (StagedPlaces, Up) {
        self.stage_by(seal, arena, ends, reception, |buffer| {
            arena.floor(buffer).copy::<HEADER>()
        })
    }

    /// [`Self::stage`], the header of a unit in its buffer read by `header`: it lies below the
    /// floor, where the hardware alone writes.
    fn stage_by<const BYTES: usize, const DOWN: usize, const LONG: usize>(
        &mut self,
        seal: &Sealed,
        arena: &Arena<H::Brand, BYTES>,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, LONG>,
        reception: &impl Reception,
        header: impl Fn(&Handle<H::Brand>) -> [u8; HEADER],
    ) -> (StagedPlaces, Up) {
        let (mut staged, mut up) = (StagedPlaces::EMPTY, Up::Nothing);
        while let Some(at) = self.free() {
            let Ok(down) = ends.down.try_receive() else {
                break;
            };
            let taken = match down {
                Down::Rebound { mut buffer, len } => {
                    let read = read(&header(&buffer), len, arena.bytes(&buffer), reception)
                        .and_then(|(octets, head, meta)| {
                            buffer.keep(octets.get()).map_err(|Beyond| Why::LENGTH)?;
                            Ok((head, meta))
                        });
                    match read {
                        Ok((head, meta)) => Ok(Stage {
                            unit: Staged {
                                head,
                                meta,
                                lendable: Some(Lendable::staged(seal)),
                            },
                            holds: Holds::Buffer(buffer),
                        }),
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
                        .and_then(|(header, bytes)| read(header, frame, bytes, reception));
                    match read {
                        Ok((octets, head, meta)) => Ok(Stage {
                            // Its place is one of the ring's few, in ordinary memory: it is
                            // copied, never lent.
                            unit: Staged {
                                head,
                                meta,
                                lendable: None,
                            },
                            holds: Holds::Joined(Joined { place, octets }),
                        }),
                        Err(why) => {
                            give(&ends.places, place);
                            Err(why)
                        }
                    }
                }
            };
            match taken {
                Ok(stage) => {
                    *at.slot(&mut self.stages) = stage;
                    staged.push(at.widen());
                }
                Err(why) => {
                    self.returned.count(why);
                    up = Up::Something;
                }
            }
        }
        (staged, up)
    }

    /// The unit staged at `place`: what it is, and its frame.
    pub fn unit<'s, const BYTES: usize>(
        &'s self,
        arena: &'s Arena<H::Brand, BYTES>,
        place: Index<PLACES>,
    ) -> (&'s Staged<RxMeta>, &'s [u8]) {
        let stage = Self::own(place).entry(&self.stages);
        let bytes = match &stage.holds {
            Holds::Buffer(buffer) => arena.bytes(buffer),
            Holds::Joined(joined) => joined.bytes(),
            Holds::Nothing | Holds::Lent => &[],
        };
        (&stage.unit, bytes)
    }

    /// The unit at `place` on loan, its place taken until one comes home; `None` of a unit that
    /// lies in no buffer, which stays as it is.
    pub fn lend<const BYTES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES>,
    ) -> Option<Loan<H, BYTES>> {
        let stage = Self::own(place).slot(&mut self.stages);
        match core::mem::replace(&mut stage.holds, Holds::Lent) {
            Holds::Buffer(buffer) => Some(arena.loan(buffer)),
            other => {
                stage.holds = other;
                None
            }
        }
    }

    /// Write `addresses` into the unit at `place`.
    ///
    /// # Errors
    ///
    /// The twelve octets fall outside the unit; nothing was written.
    pub fn write_addresses<const BYTES: usize>(
        &mut self,
        arena: &Arena<H::Brand, BYTES>,
        place: Index<PLACES>,
        addresses: EthernetAddresses,
    ) -> Result<(), OutsideTheUnit> {
        let bytes = match &mut Self::own(place).slot(&mut self.stages).holds {
            Holds::Buffer(buffer) => arena.bytes_mut(buffer),
            Holds::Joined(joined) => joined.bytes_mut(),
            Holds::Nothing | Holds::Lent => &mut [],
        };
        let end = usize::from(addresses.ether_type_at);
        let target = end
            .checked_sub(12)
            .and_then(|start| bytes.get_mut(start..end))
            .and_then(|target| target.first_chunk_mut::<12>())
            .ok_or(OutsideTheUnit)?;
        let [d0, d1, d2, d3, d4, d5] = addresses.destination.octets();
        let [s0, s1, s2, s3, s4, s5] = addresses.source.octets();
        *target = [d0, d1, d2, d3, d4, d5, s0, s1, s2, s3, s4, s5];
        Ok(())
    }

    /// The round closes: the units of `back` go back to the ring.
    pub fn close<const DOWN: usize, const LONG: usize>(
        &mut self,
        ends: &PortEnds<HandleSet<H::Brand>, L, DOWN, LONG>,
        back: PlaceSet,
    ) -> (Rest, Up) {
        let mut up = Up::Nothing;
        for (at, stage) in Index::<STAGING>::every().zip(&mut self.stages) {
            if !back.has(at.widen()) {
                continue;
            }
            match core::mem::replace(&mut stage.holds, Holds::Nothing) {
                Holds::Buffer(buffer) => ends.spares.put(buffer),
                Holds::Joined(Joined { place, .. }) => give(&ends.places, place),
                // No round names a place that it staged nothing into, nor one it lent.
                Holds::Nothing | Holds::Lent => continue,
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

    /// The port's own place of the round's.
    fn own(place: Index<PLACES>) -> Index<STAGING> {
        // The round names the places that `stage` gave it, widened: no residue changes one.
        Index::residue(place.get())
    }

    /// The first free place.
    fn free(&self) -> Option<Index<STAGING>> {
        Index::every()
            .find(|at: &Index<STAGING>| matches!(at.entry(&self.stages).holds, Holds::Nothing))
    }
}

/// What the port says of the unit behind `header`, of which the ring wrote `written` octets at the
/// head of `bytes`: its frame's octets, what it is and the evidence of it, or why it goes back.
fn read(
    header: &[u8; HEADER],
    written: FrameBytes,
    bytes: &[u8],
    reception: &impl Reception,
) -> Result<(Length<{ u16::MAX as usize }>, RxHead, RxMeta), Why> {
    let received::Frame { octets, mic } =
        received::frame(header, written).map_err(Why::Unvouched)?;
    let frame = bytes.get(..octets.get()).ok_or(Why::LENGTH)?;
    let head = RxHead::of(frame).ok_or(Why::Unread)?;
    if reception.asks(&head) == Asked::ByNone {
        return Err(Why::Unasked);
    }
    let crypto = match (&head, mic) {
        (RxHead::Frame(header), Mic::Checked) if header.control.protected() => {
            RxEvidence::HardwareObserved(reception.verified(header))
        }
        // A MIC cut from a frame that says it had none.
        (_, Mic::Checked) => return Err(Why::LENGTH),
        // Sealed as it was sent: the MAC had no key for it, or leaves it to its reader.
        (RxHead::Frame(header), Mic::AsSent) if header.control.protected() => {
            RxEvidence::Unavailable
        }
        (_, Mic::AsSent) => RxEvidence::HardwareObserved(RxCryptoStatus::Unprotected),
    };
    let meta = RxMeta {
        crypto,
        ..received::evidence(header, reception.channel())
    };
    Ok((octets, head, meta))
}

/// A long place back up. Its queue has a cell for each of them ([`Staging::new`]), so it is never
/// refused.
fn give<const L: usize, const LONG: usize>(
    places: &AffineSpscSender<'static, Place<'static, L>, LONG>,
    place: Place<'static, L>,
) {
    if places.try_send(place).is_err() {
        // Not a case.
    }
}

#[cfg(test)]
mod tests;
