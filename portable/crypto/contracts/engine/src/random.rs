//! The source of random octets a protocol step draws from: lent to the step
//! that needs a draw, like the AES engine, and never kept by a core.

/// The one refusal of a random source: it gives no octets now. It carries
/// nothing: what the source observed (a spent stream, a failed read of the
/// hardware) is its owner's record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomRefused;

/// A source of cryptographically random octets, answered within the step.
///
/// A draw may be refused. The refusal is an outcome of the operation that
/// needed the draw, never a dummy value: a caller of [`Self::fill`] uses
/// nothing of `octets` after it.
pub trait RandomSource {
    /// Fill `octets` with fresh random octets.
    ///
    /// # Errors
    ///
    /// The source gives none; `octets` holds no usable value.
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused>;
}

/// An array of `N` fresh random octets from `source`.
///
/// # Errors
///
/// The source refused the draw.
pub fn draw<const N: usize, R: RandomSource>(source: &mut R) -> Result<[u8; N], RandomRefused> {
    let mut octets = [0; N];
    source.fill(&mut octets)?;
    Ok(octets)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives each octet its number until its stock is spent.
    struct Stock(u8);

    impl RandomSource for Stock {
        fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
            for octet in octets {
                self.0 = self.0.checked_sub(1).ok_or(RandomRefused)?;
                *octet = self.0;
            }
            Ok(())
        }
    }

    #[test]
    fn a_draw_is_whole_or_refused() {
        let mut source = Stock(5);
        assert_eq!(draw::<3, _>(&mut source), Ok([4, 3, 2]));
        assert_eq!(draw::<3, _>(&mut source), Err(RandomRefused));
    }
}
