//! How deep a painted stack was written.

/// What the start writes into each word of a stack.
pub const PAINT: u32 = 0xa55a_a55a;

use oer_portable_values_address_space::Offset;

/// How far a stack was written, from its top down to the deepest word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Depth(Offset);

/// The depths of one hart's two stacks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HartDepths {
    pub task: Depth,
    pub interrupt: Depth,
}

impl Depth {
    /// Of a stack of `length`, whose `words` are given from its bottom up.
    pub fn of(length: Offset, words: impl Iterator<Item = u32>) -> Self {
        Self(
            words
                .take_while(|word| *word == PAINT)
                .fold(length, |rest, _| rest.saturating_sub(Offset::new(4))),
        )
    }

    pub const fn octets(self) -> Offset {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(stack: &[u32]) -> u32 {
        let length = Offset::of_usize(size_of_val(stack)).unwrap();
        Depth::of(length, stack.iter().copied()).octets().get()
    }

    #[test]
    fn the_deepest_written_word_counts_whatever_lies_above_it() {
        let mut stack = [PAINT; 16];
        assert_eq!(depth(&stack), 0);
        stack[12] = 7;
        assert_eq!(depth(&stack), 16);
        stack[5] = 9;
        assert_eq!(depth(&stack), 44);
        // What was written back to the paint above it hides nothing.
        stack[12] = PAINT;
        assert_eq!(depth(&stack), 44);
        stack[0] = 1;
        assert_eq!(depth(&stack), 64);
        assert_eq!(depth(&[]), 0);
    }
}
