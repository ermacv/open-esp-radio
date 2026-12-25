//! The stretches in which two clocks keep one relation: a [`Generation`] names one, and a [`Stamp`]
//! is a coordinate with the stretch that it was taken in.

use core::{
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
};

use crate::DomainInstant;

/// One stretch of the relation between the domains `A` and `B`: it changes
/// whenever the relation breaks (a clock restarts, sleeps or jumps), so a
/// coordinate is compared only with one of its own generation.
///
/// A generation has no public constructor: only the relation's owner makes
/// one, through its [`GenerationSource`]. A generation of another relation
/// does not compare with it:
///
/// ```compile_fail,E0308
/// use oer_portable_time_values::GenerationSource;
///
/// enum Radio {}
/// enum Tsf {}
/// let radio = GenerationSource::<Radio, oer_portable_time_values::Monotonic>::new(1).current();
/// let tsf = GenerationSource::<Tsf, Radio>::new(1).current();
/// let _ = radio == tsf;
/// ```
pub struct Generation<A, B> {
    epoch: u32,
    jump: u32,
    relation: PhantomData<fn() -> (A, B)>,
}

impl<A, B> Generation<A, B> {
    /// The epoch the relation's owner took when it was created.
    pub const fn epoch(self) -> u32 {
        self.epoch
    }

    /// The breaks of the relation since its owner was created.
    pub const fn jump(self) -> u32 {
        self.jump
    }
}

impl<A, B> Clone for Generation<A, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A, B> Copy for Generation<A, B> {}

impl<A, B> PartialEq for Generation<A, B> {
    fn eq(&self, other: &Self) -> bool {
        self.epoch == other.epoch && self.jump == other.jump
    }
}

impl<A, B> Eq for Generation<A, B> {}

impl<A, B> Hash for Generation<A, B> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.epoch.hash(state);
        self.jump.hash(state);
    }
}

impl<A, B> fmt::Debug for Generation<A, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Generation")
            .field("epoch", &self.epoch)
            .field("jump", &self.jump)
            .finish()
    }
}

/// The owner of a relation's generations: it starts in an epoch the owner
/// takes from a source shared by every owner of one radio start, so two
/// owners never share a generation, and moves to the next generation at
/// each break of the relation. It is neither `Copy` nor `Clone`: a copy
/// would hand out the same generation for two different breaks.
///
/// ```compile_fail,E0599
/// use oer_portable_time_values::GenerationSource;
///
/// enum Radio {}
/// let source = GenerationSource::<Radio, oer_portable_time_values::Monotonic>::new(0);
/// let _ = source.clone();
/// ```
pub struct GenerationSource<A, B> {
    current: Generation<A, B>,
}

impl<A, B> GenerationSource<A, B> {
    /// A source whose first generation opens `epoch`.
    pub const fn new(epoch: u32) -> Self {
        Self {
            current: Generation {
                epoch,
                jump: 0,
                relation: PhantomData,
            },
        }
    }

    /// The current generation.
    pub const fn current(&self) -> Generation<A, B> {
        self.current
    }

    /// Break the relation: the next generation of the same epoch, which no
    /// earlier coordinate belongs to. The counter wraps after 2^32 breaks.
    pub fn jump(&mut self) -> Generation<A, B> {
        self.current.jump = self.current.jump.wrapping_add(1);
        self.current
    }
}

impl<A, B> PartialEq for GenerationSource<A, B> {
    fn eq(&self, other: &Self) -> bool {
        self.current == other.current
    }
}

impl<A, B> Eq for GenerationSource<A, B> {}

impl<A, B> fmt::Debug for GenerationSource<A, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GenerationSource")
            .field("current", &self.current)
            .finish()
    }
}

/// A coordinate of domain `A` with the generation of its relation to `B` it
/// was taken in.
pub struct Stamp<A, B> {
    /// The coordinate.
    pub at: DomainInstant<A>,
    /// The relation `at` belongs to.
    pub generation: Generation<A, B>,
}

impl<A, B> Clone for Stamp<A, B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A, B> Copy for Stamp<A, B> {}

impl<A, B> PartialEq for Stamp<A, B> {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.generation == other.generation
    }
}

impl<A, B> Eq for Stamp<A, B> {}

impl<A, B> fmt::Debug for Stamp<A, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Stamp")
            .field("at", &self.at)
            .field("generation", &self.generation)
            .finish()
    }
}

#[cfg(test)]
mod tests;
