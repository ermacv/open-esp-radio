//! The witness that code runs as an entry's handler, on the entry's hart.
//!
//! The generated vector of an entry is the one place where "this code runs
//! as entry `E`, on `E`'s hart" holds by construction: the vector is
//! exported as `__oer_interrupt_h<HART>_l<LINE>`, which only hart `HART`'s
//! vector table names (generated from the chip facts), and the router binds
//! `E` only on `E::HART`. The vector's one entry point,
//! [`vector`](crate::__private::vector) or
//! [`task_vector`](crate::__private::task_vector), lends the entry's part and
//! a [`Here<'_, E>`] for the call: both are `unsafe fn`, whose caller promises
//! to be that vector, and the vector itself has no name.

use core::marker::PhantomData;

use oer_portable_machine_riscv::{OnHart, clic};
use oer_portable_values_bounded::Index;

use crate::Entry;

/// The witness that the code holding it runs as entry `E`'s handler, on
/// `E`'s hart, for one call of the handler: zero-sized, neither `Send` nor
/// `Sync`, and bounded by the call. Only the entry's vector makes one.
///
/// ```compile_fail
/// # oer_soc_espressif_family_interrupt_table::__fake_table!();
/// fn send<T: Send>() {}
/// send::<oer_soc_espressif_family_interrupt_table::Here<'static, TimerToken>>();
/// ```
/// ```compile_fail
/// # oer_soc_espressif_family_interrupt_table::__fake_table!();
/// fn sync<T: Sync>() {}
/// sync::<oer_soc_espressif_family_interrupt_table::Here<'static, TimerToken>>();
/// ```
/// ```compile_fail,E0451
/// # oer_soc_espressif_family_interrupt_table::__fake_table!();
/// // No constructor outside the vector.
/// let _ = oer_soc_espressif_family_interrupt_table::Here::<'static, TimerToken> {
///     _call: core::marker::PhantomData,
/// };
/// ```
/// ```compile_fail,E0624
/// # oer_soc_espressif_family_interrupt_table::__fake_table!();
/// // Nor by the vector's own maker.
/// let _ = oer_soc_espressif_family_interrupt_table::Here::<'static, TimerToken>::new();
/// ```
pub struct Here<'call, E> {
    _call: PhantomData<CallMarks<'call, E>>,
}

/// A witness's marks: the call it lives in, a pointer that is neither `Send`
/// nor `Sync`, and the entry it names.
type CallMarks<'call, E> = (&'call (), *mut (), fn() -> E);

impl<E> core::fmt::Debug for Here<'_, E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Here")
    }
}

impl<E: Entry> Here<'_, E> {
    /// The witness of the call the vector makes.
    #[inline(always)]
    pub(crate) const fn new() -> Self {
        Self { _call: PhantomData }
    }

    /// The proof of the entry's hart, with the build's check that it is
    /// hart `H`:
    ///
    /// ```compile_fail,E0080
    /// # oer_soc_espressif_family_interrupt_table::__fake_table!();
    /// // The radio's entry is hart 1's.
    /// fn on(
    ///     here: &oer_soc_espressif_family_interrupt_table::Here<'_, RadioToken>,
    /// ) -> oer_portable_machine_riscv::OnHart<0> {
    ///     here.on_hart::<0>()
    /// }
    /// # fn main() {
    /// #     let on: for<'a> fn(&oer_soc_espressif_family_interrupt_table::Here<'a, RadioToken>) -> oer_portable_machine_riscv::OnHart<0> = on;
    /// #     core::hint::black_box(on);
    /// # }
    /// ```
    #[inline(always)]
    pub fn on_hart<const H: u8>(&self) -> OnHart<H> {
        const {
            if !E::HART.is(OnHart::<H>::HART) {
                panic!("an entry's witness proves the entry's own hart")
            }
        };
        #[expect(
            unsafe_code,
            reason = "the promise of an entry's vector, which runs on its hart by construction"
        )]
        // SAFETY: a `Here<'_, E>` exists only for one call that the entry's
        // vector makes: (1) its makers, `vector` and `task_vector`, are
        // called only from the generated vector of `E` (their contract);
        // (2) that vector is exported as `__oer_interrupt_h<E::HART>_l<LINE>`,
        // which only hart `E::HART`'s vector table names, generated from the
        // chip facts; (3) the router binds `E` only on hart `E::HART`
        // (checked at compile time), so the vector runs only there. The
        // build checked `E::HART == H` above, and the proof, neither `Send`
        // nor `Sync`, stays on that hart.
        unsafe {
            OnHart::assume()
        }
    }
}

/// The witness that the code runs as the one entry of the lines without a row in the image's
/// table, for one call: zero marks of an entry, since no table names one, and the cause that
/// the trap left in the entry's frame. The register keeps the last cause after an `mret`, so
/// it names no line of its own to code outside an interrupt.
///
/// ```compile_fail,E0624
/// // Only the runtime's entry of such lines makes one.
/// let _ = oer_soc_espressif_family_interrupt_table::Unserved::new(0);
/// ```
pub struct Unserved<'call> {
    cause: usize,
    _call: PhantomData<(&'call (), *mut ())>,
}

impl Unserved<'_> {
    #[inline(always)]
    pub(crate) const fn new(cause: usize) -> Self {
        Self {
            cause,
            _call: PhantomData,
        }
    }

    /// The line whose interrupt was entered.
    #[inline(always)]
    pub fn line(&self) -> Option<Index<{ clic::CODES }>> {
        clic::line_of_cause(self.cause)
    }
}
