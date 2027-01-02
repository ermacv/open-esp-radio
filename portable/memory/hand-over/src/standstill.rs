//! The right to hold the other side still.
//!
//! One side, the [`Rester`], says that it has nothing to do until a time. The other, the
//! [`Holder`], may ask for that rest and has it or not: [`Held`] is its proof that the rester does nothing but read this place, for
//! as long as it lives. An exchange has no like of it: there the asked side goes on.
//!
//! **The rester decides, and last.** Work that came to it between the question and its answer makes the answer no. What comes behind
//! its last look waits for the release.
//!
//! **A question is taken back.** The holder's wait for the answer is its own and may end. Then the question goes by an exchange of the
//! word, and so does the answer: one of the two is first. An answer that came before the question was taken back is the answer, and one
//! that comes behind it finds no question, so nobody is held that nobody knows of.
//!
//! **No write of the word is a plain store.** Each is an exchange, which follows the write before it: so the writes of both sides are one chain,
//! and no side reads behind its own write what stood before it.
//!
//! **The wake is apart.** Whoever changes the word tells the other side by its own means: the rester behind [`Rester::rest`], the
//! holder behind [`Holder::ask`]. Nobody is told of a release, for who is held reads the word ([`Rests::hold`]); it is the one
//! place of this crate where a side waits for the other, and how long is the holder's to bound.
#![forbid(unsafe_code)]

use core::marker::PhantomData;
use core::sync::atomic::Ordering;

use oer_portable_memory_waker::cell::AtomicU32;
use oer_portable_time_values::DomainInstant;

/// The rester has its own work, or is about to look for it. Written by the rester, and by the holder as it lets go or takes a question
/// back.
const BUSY: u32 = 0;
/// The rester rests. Written by it.
const RESTS: u32 = 1;
/// The holder asks. Written by it, over [`RESTS`] alone.
const ASKED: u32 = 2;
/// The rester is still. Written by it, over [`ASKED`] alone.
const HELD: u32 = 3;

/// The place, for a rest until an instant of the domain `D`.
pub struct Standstill<D> {
    stands: AtomicU32,
    /// The instant's two halves: written by the rester while it is busy, read by the holder while it holds.
    until: [AtomicU32; 2],
    domain: PhantomData<fn() -> D>,
}

impl<D> Default for Standstill<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D> Standstill<D> {
    /// The place, its rester busy.
    pub const fn new() -> Self {
        Self {
            stands: AtomicU32::new(BUSY),
            until: [AtomicU32::new(0), AtomicU32::new(0)],
            domain: PhantomData,
        }
    }

    /// The two ends, the rester busy.
    pub fn split(&mut self) -> (Rester<'_, D>, Holder<'_, D>) {
        // ORDERING: Relaxed: no end exists yet, and what carries one to another context orders the two.
        self.stands.store(BUSY, Ordering::Relaxed);
        let place = &*self;
        (Rester { place }, Holder { place })
    }

    /// The rester goes on, by its own word or by the holder's.
    #[inline(always)]
    fn goes_on(&self) {
        // ORDERING: Release: what the holder did while it held, or the rester before it goes on, is seen by who reads the word.
        let _ = self.stands.swap(BUSY, Ordering::Release);
    }
}

/// The end of the side that rests.
pub struct Rester<'a, D> {
    place: &'a Standstill<D>,
}

impl<D> Rester<'_, D> {
    /// Say that there is nothing to do until `until`; none where no time ends the rest. From here on this side does nothing but wait and
    /// look, until the rest ends. The holder is told by the caller.
    #[inline(always)]
    pub fn rest(&mut self, until: Option<DomainInstant<D>>) -> Rests<'_, D> {
        let place = self.place;
        let [a, b, c, d, e, f, g, h] = until
            .map_or(u64::MAX, DomainInstant::as_micros)
            .to_le_bytes();
        let [low, high] = &place.until;
        // ORDERING: Relaxed, both: the word behind them tells of them.
        low.store(u32::from_le_bytes([a, b, c, d]), Ordering::Relaxed);
        // ORDERING: Relaxed: as the low half.
        high.store(u32::from_le_bytes([e, f, g, h]), Ordering::Relaxed);
        // ORDERING: Release: the two halves, and all that this side did before, are seen by the holder that finds this word, or the
        // one that this side writes over its question.
        let _ = place.stands.swap(RESTS, Ordering::Release);
        Rests { place }
    }
}

/// The rest, on the rester's side. Its end is the rester's going on, whatever the holder asked meanwhile.
#[must_use = "its end is the end of the rest"]
pub struct Rests<'r, D> {
    place: &'r Standstill<D>,
}

/// What the holder did of a rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    /// Nothing.
    None,
    /// It asks to hold this side still: [`Rests::hold`] answers yes, the rest's end no.
    Still,
    /// It took its question back. The rest is over, and is said anew if it goes on.
    TakenBack,
}

impl<D> Rests<'_, D> {
    /// What the holder wishes now. Behind it the caller looks for its own work once more, and not before.
    #[inline(always)]
    pub fn wish(&self) -> Wish {
        // ORDERING: Acquire: what the holder did before its question is seen behind it.
        match self.place.stands.load(Ordering::Acquire) {
            RESTS => Wish::None,
            ASKED => Wish::Still,
            // Nobody writes HELD but this side.
            _ => Wish::TakenBack,
        }
    }

    /// Be still: the answer to [`Wish::Still`]. It returns as the holder lets go, or at once where the question was taken back meanwhile.
    /// `turn` runs at each look at the word, and touches nothing that the holder may have while it holds.
    #[inline(always)]
    pub fn hold(self, mut turn: impl FnMut()) {
        let stands = &self.place.stands;
        // ORDERING: Release: all that this side did is behind it for the holder that finds the answer. Relaxed where there is no
        // question: nothing is learnt of it.
        let held = stands.compare_exchange(ASKED, HELD, Ordering::Release, Ordering::Relaxed);
        if held.is_ok() {
            // ORDERING: Acquire: what the holder did while it held is seen behind its release.
            while stands.load(Ordering::Acquire) == HELD {
                turn();
            }
        }
    }
}

impl<D> Drop for Rests<'_, D> {
    #[inline(always)]
    fn drop(&mut self) {
        // Behind a hold the word is busy already.
        self.place.goes_on();
    }
}

/// The end of the side that asks for the other's rest.
pub struct Holder<'a, D> {
    place: &'a Standstill<D>,
}

impl<D> Holder<'_, D> {
    /// Ask the other side to be still; none where it does not rest. The rester is told by the caller.
    #[inline(always)]
    pub fn ask(&mut self) -> Option<Question<'_, D>> {
        let place = self.place;
        // ORDERING: AcqRel: what the rester did before its rest is seen behind this, and what this side did before its question is seen
        // by the rester that finds it. Relaxed where nobody rests: nothing is learnt.
        place
            .stands
            .compare_exchange(RESTS, ASKED, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
            .then(|| Question { place })
    }
}

/// A question on its way. Its end takes it back, and lets the rester go where it has answered yes.
#[must_use = "its end takes the question back"]
pub struct Question<'h, D> {
    place: &'h Standstill<D>,
}

/// The answer to a [`Question`], if there is one.
pub enum Answer<'h, D> {
    /// The other side is still.
    Held(Held<'h, D>),
    /// It has work.
    No,
    /// Nothing yet.
    Waits(Question<'h, D>),
}

impl<'h, D> Question<'h, D> {
    /// Look for the answer.
    #[inline(always)]
    pub fn answer(self) -> Answer<'h, D> {
        let place = self.place;
        // ORDERING: Acquire: all that the rester did is behind it where it answered.
        match place.stands.load(Ordering::Acquire) {
            ASKED => Answer::Waits(self),
            HELD => Answer::Held(Held { _question: self }),
            // It went on, and may rest anew since.
            _ => Answer::No,
        }
    }

    /// Take the question back: no answer comes any more. If it came before, it is the answer.
    #[inline(always)]
    pub fn take_back(self) -> Option<Held<'h, D>> {
        (self.taken_back() == HELD).then(|| Held { _question: self })
    }

    /// The word that the question was taken back from, [`ASKED`], or what stood there instead.
    #[inline(always)]
    fn taken_back(&self) -> u32 {
        // ORDERING: Relaxed: the question alone goes, and nothing that this side did since is told by it. Acquire where the answer
        // came: as in `answer`.
        let went =
            self.place
                .stands
                .compare_exchange(ASKED, BUSY, Ordering::Relaxed, Ordering::Acquire);
        went.unwrap_or_else(|stands| stands)
    }
}

impl<D> Drop for Question<'_, D> {
    #[inline(always)]
    fn drop(&mut self) {
        if self.taken_back() == HELD {
            self.place.goes_on();
        }
    }
}

/// The other side is still, and reads nothing but this place. Its end lets it go.
#[must_use = "its end lets the other side go"]
pub struct Held<'h, D> {
    /// Whose end finds the answer, and releases it.
    _question: Question<'h, D>,
}

impl<D> Held<'_, D> {
    /// Until when the other side has nothing to do; none where no time ends its rest.
    #[inline(always)]
    pub fn until(&self) -> Option<DomainInstant<D>> {
        let [low, high] = &self._question.place.until;
        // ORDERING: Relaxed, both: the rester's word, which this side has read, orders them, and nobody writes them while it is held.
        let [a, b, c, d] = low.load(Ordering::Relaxed).to_le_bytes();
        // ORDERING: Relaxed: as the low half.
        let [e, f, g, h] = high.load(Ordering::Relaxed).to_le_bytes();
        let micros = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
        (micros != u64::MAX).then(|| DomainInstant::from_micros(micros))
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
