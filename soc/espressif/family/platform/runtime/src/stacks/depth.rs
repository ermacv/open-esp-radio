//! How deep a painted stack was written.

/// What the start writes into each word of a stack.
pub const PAINT: u32 = 0xa55a_a55a;

/// The octets of a stack from its top down to the deepest word that was written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Depth(usize);

/// The depths of one hart's two stacks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HartDepths {
    pub task: Depth,
    pub interrupt: Depth,
}

impl Depth {
    /// Of a stack of `length` octets, whose `words` are given from its bottom up.
    pub fn of(length: usize, words: impl Iterator<Item = u32>) -> Self {
        let plain = words.take_while(|word| *word == PAINT).count();
        Self(length.saturating_sub(plain.saturating_mul(size_of::<u32>())))
    }

    /// Its octets.
    pub const fn octets(self) -> usize {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(stack: &[u32]) -> usize {
        Depth::of(size_of_val(stack), stack.iter().copied()).octets()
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
