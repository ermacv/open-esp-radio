//! Words in the computer's own order, as the kernel's interfaces have them.
#![expect(
    clippy::host_endian_bytes,
    reason = "the kernel reads and writes these words in the computer's own order"
)]

/// A word of the kernel's.
pub trait Word: Sized {
    type Octets;
    fn octets(self) -> Self::Octets;
    fn of(octets: Self::Octets) -> Self;
}

macro_rules! words {
    ($($word:ty),*) => {$(
        impl Word for $word {
            type Octets = [u8; size_of::<$word>()];
            fn octets(self) -> Self::Octets {
                self.to_ne_bytes()
            }
            fn of(octets: Self::Octets) -> Self {
                Self::from_ne_bytes(octets)
            }
        }
    )*};
}

words!(u16, u32, i32);
