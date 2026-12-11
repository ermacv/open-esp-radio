//! Unsigned values whose width is admitted once, before field insertion.

/// `narrow` turns the extracted `u64` into the raw type and `widen` the raw
/// value into the inserted `u64`: an `as` for a narrower type, nothing for
/// `u64` itself.
macro_rules! unsigned {
    ($name:ident, $raw:ty, narrow: [$($narrow:tt)*], widen: [$($widen:tt)*]) => {
        /// A value of exactly `WIDTH` bits, with no invalid public constructor.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[repr(transparent)]
        pub struct $name<const WIDTH: usize>($raw);

        impl<const WIDTH: usize> Default for $name<WIDTH> {
            fn default() -> Self {
                Self::ZERO
            }
        }

        impl<const WIDTH: usize> $name<WIDTH> {
            pub const ZERO: Self = Self::constant::<0>();

            /// Admit a dynamic value without discarding any bit.
            pub const fn new(value: $raw) -> Option<Self> {
                const {
                    if !(WIDTH > 0 && WIDTH <= <$raw>::BITS as usize) {
                        panic!("invalid wire field geometry or value");
                    }
                }
                if value <= const { <$raw>::MAX >> (<$raw>::BITS as usize - WIDTH) } {
                    Some(Self(value))
                } else {
                    None
                }
            }

            /// Admit a literal at compile time, including in runtime callers.
            pub const fn constant<const VALUE: $raw>() -> Self {
                const {
                    if !(WIDTH > 0 && WIDTH <= <$raw>::BITS as usize) {
                        panic!("invalid wire field geometry or value");
                    }
                    if !(VALUE <= <$raw>::MAX >> (<$raw>::BITS as usize - WIDTH)) {
                        panic!("invalid wire field geometry or value");
                    }
                }
                Self(VALUE)
            }

            /// Decode a field whose const geometry proves this exact width.
            ///
            /// ```compile_fail,E0080
            /// // A five-bit extraction cannot be a four-bit proof.
            /// let _ = oer_portable_wire::U8::<4>::from_field::<0, 5, true, 1>(&[0xff]);
            /// ```
            #[doc(hidden)]
            pub const fn from_field<
                const START: usize,
                const END: usize,
                const LITTLE: bool,
                const N: usize,
            >(
                bytes: &[u8; N],
            ) -> Self {
                const {
                    if !(START < END && END - START == WIDTH) {
                        panic!("invalid wire field geometry or value");
                    }
                    if !(WIDTH <= <$raw>::BITS as usize) {
                        panic!("invalid wire field geometry or value");
                    }
                }
                // Extraction returns exactly END-START bits; the const proof
                // makes this narrowing lossless, without a second mask.
                Self(crate::__private::get::<START, END, LITTLE, N>(bytes) $($narrow)*)
            }

            pub const fn get(self) -> $raw {
                self.0
            }

            /// Encode into a field whose const geometry proves this exact
            /// width, retaining every other bit.
            ///
            /// ```compile_fail,E0080
            /// // A four-bit proof cannot fill a five-bit field.
            /// oer_portable_wire::U8::<4>::ZERO.to_field::<0, 5, true, 1>(&mut [0]);
            /// ```
            #[doc(hidden)]
            pub const fn to_field<
                const START: usize,
                const END: usize,
                const LITTLE: bool,
                const N: usize,
            >(
                self,
                bytes: &mut [u8; N],
            ) {
                const {
                    if !(START < END && END - START == WIDTH) {
                        panic!("invalid wire field geometry or value");
                    }
                }
                crate::__private::set::<START, END, LITTLE, N>(bytes, self.0 $($widen)*);
            }

            /// Widen a proof without validating the same value again.
            pub const fn widen<const NEW_WIDTH: usize>(self) -> $name<NEW_WIDTH> {
                const {
                    if !(NEW_WIDTH >= WIDTH && NEW_WIDTH <= <$raw>::BITS as usize) {
                        panic!("invalid wire field geometry or value");
                    }
                }
                $name(self.0)
            }
        }
    };
}

unsigned!(U8, u8, narrow: [as u8], widen: [as u64]);
unsigned!(U16, u16, narrow: [as u16], widen: [as u64]);
unsigned!(U32, u32, narrow: [as u32], widen: [as u64]);
unsigned!(U64, u64, narrow: [], widen: []);

impl<const WIDTH: usize> U64<WIDTH> {
    /// The value in 32 bits. It is lossless: a width of at most 32 bits is
    /// checked when `WIDTH` is chosen.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_wire::U64::<33>::ZERO.to_u32();
    /// ```
    pub const fn to_u32(self) -> u32 {
        const {
            if WIDTH > u32::BITS as usize {
                panic!("invalid wire field geometry or value");
            }
        }
        // `self.0` has `WIDTH <= 32` bits: the low four octets are all of it.
        let [.., a, b, c, d] = self.0.to_be_bytes();
        u32::from_be_bytes([a, b, c, d])
    }
}

/// The admitted length of a prefix in an array of `N` octets.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct PrefixLength<const N: usize>(usize);

impl<const N: usize> PrefixLength<N> {
    pub const ZERO: Self = Self(0);

    pub const fn new(length: usize) -> Option<Self> {
        if length <= N {
            Some(Self(length))
        } else {
            None
        }
    }

    pub const fn constant<const LENGTH: usize>() -> Self {
        const {
            if !(LENGTH <= N) {
                panic!("invalid wire field geometry or value");
            }
        }
        Self(LENGTH)
    }

    pub const fn get(self) -> usize {
        self.0
    }

    /// The length as a 16-bit count. It is lossless: an array of at most
    /// `u16::MAX` octets is checked when `N` is chosen.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_wire::PrefixLength::<65536>::ZERO.to_u16();
    /// ```
    pub const fn to_u16(self) -> u16 {
        const {
            if N > u16::MAX as usize {
                panic!("invalid wire field geometry or value");
            }
        }
        // `self.0 <= N <= u16::MAX`: the two low octets are the whole value.
        let [.., high, low] = self.0.to_be_bytes();
        u16::from_be_bytes([high, low])
    }

    /// The length as an 8-bit count. It is lossless: an array of at most
    /// `u8::MAX` octets is checked when `N` is chosen.
    ///
    /// ```compile_fail,E0080
    /// let _ = oer_portable_wire::PrefixLength::<256>::ZERO.to_u8();
    /// ```
    pub const fn to_u8(self) -> u8 {
        const {
            if N > u8::MAX as usize {
                panic!("invalid wire field geometry or value");
            }
        }
        // `self.0 <= N <= u8::MAX`: the low octet is the whole value.
        let [.., low] = self.0.to_be_bytes();
        low
    }

    /// This prefix placed after `PREFIX` octets, in an array of `M`
    /// octets that holds `PREFIX + N`: the shifted length cannot exceed `M`,
    /// which is checked when the constants are chosen.
    ///
    /// ```compile_fail,E0080
    /// // Four octets after a head of three do not fit six.
    /// let _ = oer_portable_wire::PrefixLength::<4>::ZERO.after::<3, 6>();
    /// ```
    pub const fn after<const PREFIX: usize, const M: usize>(self) -> PrefixLength<M> {
        const {
            match PREFIX.checked_add(N) {
                Some(total) if total <= M => {}
                _ => panic!("invalid wire field geometry or value"),
            }
        }
        // `self.0 <= N`, so the sum is at most `PREFIX + N`: it does not
        // saturate.
        PrefixLength(self.0.saturating_add(PREFIX))
    }

    /// The constructor is the bounds proof. Trimming an iterator's unused
    /// tail forms the exact slice without a panicking split or re-admission.
    pub fn borrow<T>(self, bytes: &[T; N]) -> &[T] {
        let mut prefix = bytes.iter();
        let mut unused = self.0..N;
        if unused.next().is_some() {
            prefix.nth_back(unused.len());
        }
        prefix.as_slice()
    }

    /// The same admitted prefix, exclusively borrowed for writing.
    pub fn borrow_mut<T>(self, bytes: &mut [T; N]) -> &mut [T] {
        let mut prefix = bytes.iter_mut();
        let mut unused = self.0..N;
        if unused.next().is_some() {
            prefix.nth_back(unused.len());
        }
        prefix.into_slice()
    }
}
