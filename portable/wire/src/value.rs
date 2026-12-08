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
