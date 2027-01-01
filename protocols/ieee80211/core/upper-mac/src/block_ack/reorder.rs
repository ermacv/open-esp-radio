//! The receive reorder buffer of one Block Ack agreement.
//!
//! IEEE Std 802.11-2024 10.25.6 makes the recipient of a Block Ack
//! agreement release MSDUs to the upper layer in sequence order. Reordering
//! is software above the lower-MAC port. [`RxReorderBuffer`] is that software: it
//! holds the window of one agreement and decides which buffered MPDUs a
//! received MPDU, a BlockAckReq, a gap timeout or a teardown releases.
//!
//! The buffer never holds frame bytes. Every retained MPDU is a
//! slot ([`RxReorderMpdu::slot`]) of the caller's own frame storage, which the caller
//! chose: that no other MPDU lies in it is the caller's, who keeps the slots. **No operation builds a list**: each gives what it releases,
//! one MPDU after another in sequence order, to a closure that it is lent, and
//! the caller has each slot back there. An MPDU's place in the window is its
//! distance from the window's start, so the walk is the order. The buffer never
//! reads time: the caller decides when a gap has waited long enough and calls
//! [`RxReorderBuffer::expire_gap`].
//!
//! `WINDOW_CAPACITY` bounds the negotiated window (at most
//! [`MAX_RX_REORDER_WINDOW`]) and sizes
//! the retained-MPDU table; `SLOT_CAPACITY` is the size of the caller's slot
//! domain. A backend whose memory profile needs a smaller window chooses a
//! smaller `WINDOW_CAPACITY`.
//!
//! Received bytes reach this module; nothing here panics on them.

use crate::sequence::SequenceSpace;
use oer_protocols_ieee80211_wire::block_ack::frame::{BlockAckWindow, WindowWithin};

use oer_portable_values_bounded::{Index, IndexOctet, Length};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// The positions of the widest window a [`RxReorderBuffer`] holds. 64 is our choice, and the limit
/// of a station without HE; between HE stations an agreement may have more, as it is negotiated
/// (IEEE Std 802.11-2024, 10.25.6.1, 26.4.3).
pub const MAX_RX_REORDER_WINDOW: usize = 64;

/// One received MPDU of the agreement: its sequence number and the slot of
/// the caller's storage that holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxReorderMpdu<const SLOT_CAPACITY: usize> {
    pub sequence: SequenceNumber,
    pub slot: Index<SLOT_CAPACITY>,
}

/// Why the window does not take an MPDU; the buffer did not change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxReorderError {
    /// The sequence is already buffered.
    DuplicateSequence(SequenceNumber),
    /// The sequence lies behind the window: the caller discards the MPDU.
    Behind(SequenceNumber),
}

/// What one operation did to the window. The MPDUs it released went to the
/// closure it was lent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RxReorderMoved {
    /// How many it released: a whole window at most.
    pub released: Length<MAX_RX_REORDER_WINDOW>,
    /// Sequence numbers the window moved past without an MPDU.
    pub missing: u16,
    /// What became of the MPDU this operation received.
    pub received: Received,
    /// Whether the window holds any after it.
    pub holds: Holds,
}

/// Whether a window holds an MPDU, which waits then for one that is missing before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holds {
    Nothing,
    Mpdus,
}

/// What became of the MPDU an operation received.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Received {
    /// The operation received none: a gap's timeout, a window move, a flush.
    Nothing,
    /// It is released, in order, among the operation's MPDUs.
    Released,
    /// It stays buffered in the window.
    Buffered,
}

/// Whether the window may keep an MPDU that comes behind a hole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stay {
    /// It may: it waits for the numbers before it.
    Allowed,
    /// It may not, since its caller has nowhere to keep it: the window waits for none of the numbers
    /// before it, as if their time were over, and begins at it.
    Never,
}

/// Whether an MPDU passes the window without a place in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Passage {
    /// It was the window's start, and the number after it is not buffered: it goes
    /// out at once, and the window moved past it.
    AtOnce,
    /// It needs [`RxReorderBuffer::admit`]; nothing changed.
    Admission,
}

/// One received MPDU that the window takes: what is left is to take it. The
/// caller puts the frame into the MPDU's slot first, since the take may
/// release it. Dropped, it changed nothing.
#[must_use = "an admitted MPDU is taken, or its frame is still its caller's"]
pub struct AdmittedMpdu<'r, const WINDOW_CAPACITY: usize, const SLOT_CAPACITY: usize> {
    reorder: &'r mut RxReorderBuffer<WINDOW_CAPACITY, SLOT_CAPACITY>,
    frame: RxReorderMpdu<SLOT_CAPACITY>,
    /// From the window's start: within the forward half of the sequence space.
    distance: u16,
}

impl<const WINDOW_CAPACITY: usize, const SLOT_CAPACITY: usize>
    AdmittedMpdu<'_, WINDOW_CAPACITY, SLOT_CAPACITY>
{
    /// Take it: `out` gets what the window passes and the run from its start,
    /// this MPDU among them when it is of the run, which it always is when it may not stay
    /// ([`Stay::Never`]). It cannot refuse.
    pub fn take(self, stay: Stay, out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>)) -> RxReorderMoved {
        let Self {
            reorder,
            frame,
            distance,
        } = self;
        let window = reorder.window().get();
        let advance = match stay {
            Stay::Never => distance,
            // 1 <= window <= distance < 2048, so this is 1..=2047 and does not wrap.
            Stay::Allowed if distance >= window => distance.wrapping_sub(window).wrapping_add(1),
            Stay::Allowed => 0,
        };
        let start = reorder.next_sequence.wrapping_add(advance);
        let span = advance.wrapping_add(reorder.contiguous_from(start, Some(frame.sequence)));
        let arrives = (distance < span).then_some((distance, frame));
        let (released, missing) = reorder.advance_by(advance, span, arrives, out);
        if arrives.is_some() {
            return RxReorderMoved {
                released,
                missing,
                received: Received::Released,
                holds: reorder.holds(),
            };
        }
        // Past the run, so within the window that begins behind it.
        let position = reorder.position(distance.wrapping_sub(span));
        *position.slot(&mut reorder.slots) = Some(IndexOctet::of(frame.slot));
        RxReorderMoved {
            released,
            missing,
            received: Received::Buffered,
            // This one, at least.
            holds: Holds::Mpdus,
        }
    }
}

/// The reorder window of one receive Block Ack agreement.
pub struct RxReorderBuffer<const WINDOW_CAPACITY: usize, const SLOT_CAPACITY: usize> {
    next_sequence: SequenceNumber,
    window: WindowWithin<WINDOW_CAPACITY>,
    /// Physical position of `next_sequence`, always vacant between inputs.
    /// Mapping relative to this head also works when WINDOW_CAPACITY does
    /// not divide the 4096-value sequence space.
    head: Index<WINDOW_CAPACITY>,
    /// The slot of the MPDU at each position, whose distance from the head is its
    /// sequence number's from `next_sequence`.
    slots: [Option<IndexOctet<SLOT_CAPACITY>>; WINDOW_CAPACITY],
}

impl<const WINDOW_CAPACITY: usize, const SLOT_CAPACITY: usize>
    RxReorderBuffer<WINDOW_CAPACITY, SLOT_CAPACITY>
{
    /// An empty window of `window` positions starting at the agreement's
    /// starting sequence.
    ///
    /// A buffer of more than [`MAX_RX_REORDER_WINDOW`] positions does
    /// not compile, nor one of none ([`WindowWithin`]), so the window
    /// arithmetic never reduces modulo zero:
    ///
    /// ```compile_fail,E0080
    /// use oer_protocols_ieee80211_core_upper_mac::block_ack::RxReorderBuffer;
    /// use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
    /// # use oer_protocols_ieee80211_wire::block_ack::frame::WindowWithin;
    /// let _ = RxReorderBuffer::<65, 8>::new(SequenceNumber::ZERO, WindowWithin::WHOLE);
    /// ```
    pub const fn new(
        starting_sequence: SequenceNumber,
        window: WindowWithin<WINDOW_CAPACITY>,
    ) -> Self {
        const {
            if WINDOW_CAPACITY == 0 || WINDOW_CAPACITY > MAX_RX_REORDER_WINDOW {
                panic!("a release and what is held count at most 64 window positions");
            }
        };
        Self {
            next_sequence: starting_sequence,
            window,
            head: Index::FIRST,
            slots: [None; WINDOW_CAPACITY],
        }
    }

    /// The sequence the window waits for (WinStartB).
    #[optimize(speed)] pub const fn next_sequence(&self) -> SequenceNumber {
        self.next_sequence
    }

    #[optimize(speed)] pub const fn window(&self) -> BlockAckWindow {
        self.window.window()
    }

    /// Whether an MPDU is buffered.
    pub(super) fn holds(&self) -> Holds {
        if self.slots.iter().any(Option::is_some) {
            Holds::Mpdus
        } else {
            Holds::Nothing
        }
    }

    /// Buffered MPDUs.
    #[cfg(test)]
    pub fn occupied(&self) -> Length<MAX_RX_REORDER_WINDOW> {
        let mut held = Length::ZERO;
        for _ in self.slots.iter().flatten() {
            held = held.increment();
        }
        held
    }

    /// Let the common in-order MPDU of `sequence` pass: it takes no place in the window,
    /// so its caller needs no slot for it.
    ///
    /// With a buffered successor the MPDU at the window's start releases the run
    /// behind it, and one that is ahead of the start or behind it is judged by
    /// [`Self::admit`].
    #[optimize(speed)] pub fn pass(&mut self, sequence: SequenceNumber) -> Passage {
        let successor = self.next_sequence.wrapping_add(1);
        if sequence != self.next_sequence || self.has_sequence(successor) {
            return Passage::Admission;
        }
        self.head = self.position(1);
        self.next_sequence = successor;
        Passage::AtOnce
    }

    /// Admit one received MPDU (IEEE Std 802.11-2024 10.25.6.4). Nothing changes
    /// until it is taken ([`AdmittedMpdu::take`]).
    ///
    /// # Errors
    ///
    /// The window does not take it: it is behind, or it is buffered already.
    pub fn admit(
        &mut self,
        frame: RxReorderMpdu<SLOT_CAPACITY>,
    ) -> Result<AdmittedMpdu<'_, WINDOW_CAPACITY, SLOT_CAPACITY>, RxReorderError> {
        let distance = self.next_sequence.forward_distance(frame.sequence);
        if distance >= SequenceNumber::HALF_SPACE {
            return Err(RxReorderError::Behind(frame.sequence));
        }
        if self.has_sequence(frame.sequence) {
            return Err(RxReorderError::DuplicateSequence(frame.sequence));
        }
        Ok(AdmittedMpdu {
            reorder: self,
            frame,
            distance,
        })
    }

    /// Release the first buffered run after the caller's gap timer expired.
    ///
    /// The scan is bounded by the negotiated window. It never reads time or
    /// waits; the caller decides when this edge is due.
    pub fn expire_gap(&mut self, out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>)) -> RxReorderMoved {
        let run = (0..self.window().get()).find_map(|distance| {
            let start = self.next_sequence.wrapping_add(distance);
            self.has_sequence(start).then_some((distance, start))
        });
        // Nothing is buffered: the window stays.
        let (advance, span) = run.map_or((0, 0), |(advance, start)| {
            (
                advance,
                advance.wrapping_add(self.contiguous_from(start, None)),
            )
        });
        self.went_on(advance, span, out)
    }

    /// Move the window start to a received BlockAckReq's starting sequence.
    ///
    /// Every buffered MPDU before `starting_sequence` is released in order,
    /// then the contiguous run from the new start. A starting sequence equal
    /// to the current start or behind it (in the backward half of the
    /// sequence space) is ignored and returns `None`.
    ///
    /// SOURCE(esp32s31): `libnet80211.a::ieee80211_process_bar_info` ignores those two
    /// cases and otherwise calls `libnet80211[ieee80211_ht.o]::ampdu_dispatch_upto(ni, rx, ssn)`.
    /// The contiguous release after the move is the recipient behaviour of
    /// IEEE Std 802.11-2024 10.25.6.6.
    pub fn move_window_to(
        &mut self,
        starting_sequence: SequenceNumber,
        out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>),
    ) -> Option<RxReorderMoved> {
        let distance = self.next_sequence.forward_distance(starting_sequence);
        if distance == 0 || distance >= SequenceNumber::HALF_SPACE {
            return None;
        }
        // distance < 2048 and the run is at most 64: the span fits u16 and
        // never wraps the 4096-value sequence space.
        let span = distance.wrapping_add(self.contiguous_from(starting_sequence, None));
        Some(self.went_on(distance, span, out))
    }

    /// Wait for nothing any more: release every buffered MPDU in sequence
    /// order, the window after the last of them. `None`: none is buffered, and
    /// the window stays.
    pub fn give_up_holes(
        &mut self,
        out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>),
    ) -> Option<RxReorderMoved> {
        let last = (0..self.window().get())
            .rev()
            .map(|distance| self.next_sequence.wrapping_add(distance))
            .find(|sequence| self.has_sequence(*sequence))?;
        self.move_window_to(last.wrapping_add(1), out)
    }

    /// End the agreement: release every buffered MPDU in sequence order. The
    /// window stays where it is.
    pub fn stop(&mut self, mut out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>)) -> RxReorderMoved {
        let mut released = Length::ZERO;
        for distance in 0..self.window().get() {
            if let Some(frame) = self.take_at(distance) {
                released = released.increment();
                out(frame);
            }
        }
        RxReorderMoved {
            released,
            missing: 0,
            received: Received::Nothing,
            holds: Holds::Nothing,
        }
    }

    /// Plan the complete run before changing any retained slot. Each
    /// examined sequence is distinct: window <= 64 < the sequence space.
    fn contiguous_from(&self, start: SequenceNumber, received: Option<SequenceNumber>) -> u16 {
        (0..self.window().get())
            .find(|offset| {
                let sequence = start.wrapping_add(*offset);
                received != Some(sequence) && !self.has_sequence(sequence)
            })
            .unwrap_or(self.window().get())
    }

    /// [`Self::advance_by`] of an operation that received none.
    fn went_on(
        &mut self,
        advance: u16,
        span: u16,
        out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>),
    ) -> RxReorderMoved {
        let (released, missing) = self.advance_by(advance, span, None, out);
        RxReorderMoved {
            released,
            missing,
            received: Received::Nothing,
            holds: self.holds(),
        }
    }

    /// The window begins `span` further on. What it holds before that goes to
    /// `out` in sequence order, `arrives` among it at its own distance; of the
    /// first `advance` numbers those without an MPDU are missing. How many it released, and how many are
    /// missing.
    fn advance_by(
        &mut self,
        advance: u16,
        span: u16,
        mut arrives: Option<(u16, RxReorderMpdu<SLOT_CAPACITY>)>,
        mut out: impl FnMut(RxReorderMpdu<SLOT_CAPACITY>),
    ) -> (Length<MAX_RX_REORDER_WINDOW>, u16) {
        let mut released = Length::ZERO;
        let mut missing = advance;
        // What is buffered lies within the window, however far it moves.
        for distance in 0..span.min(self.window().get()) {
            let frame = match arrives {
                Some((at, frame)) if at == distance => {
                    arrives = None;
                    Some(frame)
                }
                Some(_) | None => self.take_at(distance),
            };
            let Some(frame) = frame else {
                continue;
            };
            if distance < advance {
                // At most one MPDU a number passed.
                missing = missing.wrapping_sub(1);
            }
            released = released.increment();
            out(frame);
        }
        // One from beyond the window is behind all that it held.
        if let Some((_, frame)) = arrives {
            released = released.increment();
            out(frame);
        }
        self.head = self.position(span);
        self.next_sequence = self.next_sequence.wrapping_add(span);
        (released, missing)
    }

    /// The MPDU at `distance` from the window's start, taken out.
    fn take_at(&mut self, distance: u16) -> Option<RxReorderMpdu<SLOT_CAPACITY>> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the window's MPDUs lie in a store of fixed size, and this empties a place of it"
        )]
        let slot = self.position(distance).slot(&mut self.slots).take()?;
        Some(RxReorderMpdu {
            sequence: self.next_sequence.wrapping_add(distance),
            slot: slot.at(),
        })
    }

    #[optimize(speed)] fn has_sequence(&self, sequence: SequenceNumber) -> bool {
        let distance = self.next_sequence.forward_distance(sequence);
        distance < self.window().get() && self.position(distance).entry(&self.slots).is_some()
    }

    /// Where the MPDU at `distance` from the window's start lies.
    fn position(&self, distance: u16) -> Index<WINDOW_CAPACITY> {
        Index::residue(self.head.get().wrapping_add(usize::from(distance)))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "reorder/slot_tests.rs"]
mod slot_tests;
