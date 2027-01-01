//! A length of at most `MAX`: the admitted prefix of an array of `MAX`
//! items, or a frame's length within its storage's capacity.

/// A length of at most `MAX`, made only by a checked constructor.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Length<const MAX: usize>(usize);

/// A length past its maximum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LengthError {
    /// The refused length.
    pub length: usize,
    /// The maximum it was checked against.
    pub maximum: usize,
}

impl<const MAX: usize> Length<MAX> {
    /// The empty length.
    pub const ZERO: Self = Self(0);

    /// The length `length`, if it is at most `MAX`.
    #[optimize(speed)] pub const fn new(length: usize) -> Result<Self, LengthError> {
        if length <= MAX {
            Ok(Self(length))
        } else {
            Err(LengthError {
                length,
                maximum: MAX,
            })
        }
    }

    /// The length `LENGTH`, checked at compile time
    /// (`tests/ui/length_constant.rs`).
    pub const fn constant<const LENGTH: usize>() -> Self {
        const {
            if LENGTH > MAX {
                panic!("the length lies within its maximum");
            }
        };
        Self(LENGTH)
    }

    /// The length `length`, or `MAX` past it.
    #[optimize(speed)] pub const fn clamped(length: usize) -> Self {
        Self(if length > MAX { MAX } else { length })
    }

    /// This length with one item more, at most `MAX`: a count its owner
    /// keeps within `MAX` (the items of one list of `MAX` places) stays
    /// exact.
    #[must_use]
    #[optimize(speed)] pub const fn increment(self) -> Self {
        if self.0 < MAX {
            Self(self.0.saturating_add(1))
        } else {
            self
        }
    }

    /// This length with one item less, at least zero.
    #[must_use]
    #[optimize(speed)] pub const fn decrement(self) -> Self {
        Self(self.0.saturating_sub(1))
    }

    /// This length less `other`, at least zero: the items of a list that
    /// are not in its prefix of `other`.
    #[must_use]
    #[optimize(speed)] pub const fn less<const M: usize>(self, other: Length<M>) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    /// The length.
    pub const fn get(self) -> usize {
        self.0
    }

    /// The length as a 16-bit count. It is lossless: a maximum past
    /// `u16::MAX` refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_values_bounded::Length::<65536>::ZERO.to_u16();
    /// ```
    #[optimize(speed)] pub const fn to_u16(self) -> u16 {
        const {
            if MAX > u16::MAX as usize {
                panic!("every length up to the maximum is a 16-bit count");
            }
        };
        // `self.0 <= MAX <= u16::MAX`: the two low octets are the whole value.
        let [.., high, low] = self.0.to_be_bytes();
        u16::from_be_bytes([high, low])
    }

    /// The length as a 32-bit count. It is lossless: a maximum past
    /// `u32::MAX` refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_values_bounded::Length::<{ 1 << 32 }>::ZERO.to_u32();
    /// ```
    pub const fn to_u32(self) -> u32 {
        const {
            if MAX > u32::MAX as usize {
                panic!("every length up to the maximum is a 32-bit count");
            }
        };
        // `self.0 <= MAX <= u32::MAX`: the four low octets are the whole value.
        let [.., b3, b2, b1, b0] = self.0.to_be_bytes();
        u32::from_be_bytes([b3, b2, b1, b0])
    }

    /// The length as an 8-bit count. It is lossless: a maximum past
    /// `u8::MAX` refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_values_bounded::Length::<256>::ZERO.to_u8();
    /// ```
    pub const fn to_u8(self) -> u8 {
        const {
            if MAX > u8::MAX as usize {
                panic!("every length up to the maximum is an 8-bit count");
            }
        };
        // `self.0 <= MAX <= u8::MAX`: the low octet is the whole value.
        let [.., low] = self.0.to_be_bytes();
        low
    }

    /// This length placed after `PREFIX` items, in an array of `M` items
    /// that holds `PREFIX + MAX`: the shifted length cannot exceed `M`,
    /// which is checked when the constants are chosen.
    ///
    /// ```compile_fail,E0080
    /// // Four items after a head of three do not fit six.
    /// let _ = oer_portable_values_bounded::Length::<4>::ZERO.after::<3, 6>();
    /// ```
    pub const fn after<const PREFIX: usize, const M: usize>(self) -> Length<M> {
        const {
            match PREFIX.checked_add(MAX) {
                Some(total) if total <= M => {}
                _ => panic!("the length after the head lies within the array"),
            }
        };
        // `self.0 <= MAX`, so the sum is at most `PREFIX + MAX`: it does
        // not saturate.
        Length(self.0.saturating_add(PREFIX))
    }

    /// The admitted prefix of `items`. The constructor is the bound's
    /// proof: trimming the iterator's unused tail forms the exact slice
    /// without a split that could panic.
    ///
    /// ```compile_fail
    /// let length = oer_portable_values_bounded::Length::<4>::constant::<3>();
    /// let _ = length.prefix(&[0; 5]);
    /// ```
    pub fn prefix<T>(self, items: &[T; MAX]) -> &[T] {
        let mut prefix = items.iter();
        let mut unused = self.0..MAX;
        if unused.next().is_some() {
            prefix.nth_back(unused.len());
        }
        prefix.as_slice()
    }

    /// The same admitted prefix, exclusively borrowed for writing.
    pub fn prefix_mut<T>(self, items: &mut [T; MAX]) -> &mut [T] {
        let mut prefix = items.iter_mut();
        let mut unused = self.0..MAX;
        if unused.next().is_some() {
            prefix.nth_back(unused.len());
        }
        prefix.into_slice()
    }
}

#[cfg(test)]
mod tests;
