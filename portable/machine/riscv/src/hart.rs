//! A hart's number, and the proof that code runs on one hart.
//!
//! A hart's identity is the architecture's (`mhartid`). [`OnHart<H>`] is
//! made only where the hart is known by construction: [`OnHart::check`]
//! reads `mhartid` where a proof is taken once (a hart's start), and
//! [`OnHart::assume`] is the promise of code that runs on its hart by
//! construction (an interrupt entry's vector), where a read on every entry
//! would add a branch that cannot be taken.

use core::marker::PhantomData;

/// The number by which a hart names itself (`mhartid`), and no right to run there: that is [`OnHart`]'s. A path that
/// fails may read one that no hart of the chip has, and records it as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HartId(u32);

impl HartId {
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The running hart's.
    #[cfg(target_arch = "riscv32")]
    #[must_use]
    pub fn running() -> Self {
        Self(oer_portable_values_bounded::bits::U32::<32>::field_usize::<0>(crate::hart_id()).get())
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// Whether it is `other`: `==`, which a constant cannot ask.
    #[must_use]
    pub const fn is(self, other: Self) -> bool {
        self.0 == other.0
    }

    /// In one octet, for who has no room for more: 255 for every number past it, which no hart of
    /// a chip has.
    #[must_use]
    pub const fn octet(self) -> u8 {
        if self.0 > u8::MAX as u32 {
            u8::MAX
        } else {
            oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(self.0).get()
        }
    }
}

/// The proof that the code holding it runs on hart `H`. Zero-sized; neither
/// `Send` nor `Sync`, so it never leaves its hart and is never shared with
/// a context of another:
///
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<oer_portable_machine_riscv::OnHart<0>>();
/// ```
/// ```compile_fail
/// fn sync<T: Sync>() {}
/// sync::<oer_portable_machine_riscv::OnHart<0>>();
/// ```
///
/// An identity is one of its execution environment: a chip may have another core
/// beside the harts whose `mhartid` reads 0 too (the ESP32-S31's LP core does), and
/// there [`OnHart::<0>::check`] would hold on the wrong core. So a crate that takes or
/// makes this proof is built for the harts alone, never for such a core.
///
/// **`H` is a bare number**, here and at every line, router and executor of one hart: stable Rust takes no type of ours
/// as a parameter's. [`OnHart::HART`] is the constant that holds it together with a [`HartId`].
///
/// No safe constructor makes it from nothing on the host:
///
/// ```compile_fail
/// let _ = oer_portable_machine_riscv::OnHart::<0> { _here: core::marker::PhantomData };
/// ```
#[derive(Debug)]
pub struct OnHart<const H: u8> {
    _here: PhantomData<*mut ()>,
}

/// The hart the code runs on is another than the one asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OtherHart {
    /// As read.
    pub hart: HartId,
}

impl<const H: u8> OnHart<H> {
    /// `H`, as a number of a hart.
    pub const HART: HartId = HartId(H as u32);

    /// The proof, when `mhartid` reads `H`: for where a proof is taken once,
    /// as a hart starts.
    ///
    /// # Errors
    ///
    /// [`OtherHart`] with the identity read, when the code runs on another
    /// hart.
    #[cfg(target_arch = "riscv32")]
    pub fn check() -> Result<Self, OtherHart> {
        let hart = HartId::running();
        if hart.is(Self::HART) {
            Ok(Self { _here: PhantomData })
        } else {
            Err(OtherHart { hart })
        }
    }

    /// The proof, by the caller's promise.
    ///
    /// # Safety
    ///
    /// The caller runs on hart `H` by construction. The proof's type keeps
    /// it there: neither `Send` nor `Sync`, it reaches no code of another
    /// hart.
    #[expect(
        unsafe_code,
        reason = "the promise of code that runs on its hart by construction"
    )]
    #[inline(always)]
    pub const unsafe fn assume() -> Self {
        Self { _here: PhantomData }
    }

    /// A proof for a host test, which has no `mhartid`: only with the
    /// `test-support` feature, which only test builds enable, and never on
    /// the target.
    #[cfg(all(not(target_arch = "riscv32"), feature = "test-support"))]
    pub const fn host() -> Self {
        Self { _here: PhantomData }
    }

    /// The hart the proof names.
    pub const fn hart(&self) -> HartId {
        Self::HART
    }
}

#[cfg(test)]
mod tests {
    use super::{HartId, OnHart};

    /// The octet a table or a record has is the number, and 255 for what none has room for.
    #[test]
    fn a_number_fits_its_octet_or_is_told_as_none() {
        for (raw, octet) in [
            (0, 0),
            (1, 1),
            (254, 254),
            (255, 255),
            (256, 255),
            (u32::MAX, 255),
        ] {
            assert_eq!(HartId::new(raw).octet(), octet);
        }
        assert_eq!(OnHart::<1>::HART, HartId::new(1));
        assert!(!OnHart::<1>::HART.is(OnHart::<0>::HART));
    }

    #[test]
    fn a_proof_is_zero_sized() {
        assert_eq!(core::mem::size_of::<OnHart<0>>(), 0);
        assert_eq!(core::mem::size_of::<OnHart<1>>(), 0);
    }
}
