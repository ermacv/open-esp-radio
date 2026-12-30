//! Hart-local execution identity and the interval before interrupt admission.

use core::marker::PhantomData;

/// Execution identity minted by the runtime handoff. It cannot be copied,
/// sent to another hart or shared with a concurrent context.
///
/// ```compile_fail
/// use oer_soc_espressif_family_platform_runtime::{Hart, BOOT_HART};
/// fn send<T: Send>() {}
/// send::<Hart<BOOT_HART>>();
/// ```
/// ```compile_fail
/// use oer_soc_espressif_family_platform_runtime::{Hart, BOOT_HART};
/// fn sync<T: Sync>() {}
/// sync::<Hart<BOOT_HART>>();
/// ```
#[derive(Debug)]
pub struct Hart<const H: u8> {
    _local: PhantomData<*mut ()>,
}

impl<const H: u8> Hart<H> {
    /// The architectural identity, admitted against the chip geometry.
    pub const fn id(&self) -> oer_portable_machine_riscv::HartId {
        oer_portable_machine_riscv::OnHart::<H>::HART
    }

    /// The proof that the code runs on hart `H`, for the tasks the hart
    /// starts: the identity the hand-off minted is the proof.
    #[expect(
        unsafe_code,
        reason = "the hand-off's identity of the hart is the promise `assume` asks"
    )]
    pub fn on_hart(&self) -> oer_portable_machine_riscv::OnHart<H> {
        // SAFETY: a `Hart<H>` is made only by the runtime's hand-off on hart
        // `H` (the boot entry's `PreAdmission`, a secondary hart's
        // `SecondaryHandoff`), and it is neither `Send` nor `Sync`, so the
        // code that borrows it runs on hart `H`.
        unsafe { oer_portable_machine_riscv::OnHart::assume() }
    }
}

/// The hart's unique authority to install its inactive interrupt stack.
/// Only the boot hart's handoff or a secondary hart's `SecondaryHandoff`
/// constructs it; interrupt admission consumes it.
///
/// ```compile_fail
/// use oer_soc_espressif_family_platform_runtime::{PreAdmission, BOOT_HART};
/// let admission = PreAdmission::<BOOT_HART>::new();
/// ```
/// A secondary hart's authority comes only from its root's
/// `SecondaryHandoff` (`secondary_entry!`):
/// ```compile_fail
/// use oer_soc_espressif_family_platform_runtime::PreAdmission;
/// let admission = PreAdmission::<1>::new();
/// ```
/// ```compile_fail,E0505
/// use oer_soc_espressif_family_platform_runtime::Entered;
/// fn cannot_keep_authority<P>(mut entered: Entered<P>) {
///     let admission = entered.pre_admission();
///     drop(entered);
///     let _ = admission.hart();
/// }
/// ```
#[derive(Debug)]
pub struct PreAdmission<const H: u8> {
    hart: Hart<H>,
}

impl<const H: u8> PreAdmission<H> {
    /// Called only while wrapping the boot entry's handoff proof or minting a
    /// secondary hart's `SecondaryHandoff`.
    pub(crate) const fn new() -> Self {
        const {
            if (H as usize) >= oer_soc_espressif_family_contracts_platform::HARTS {
                panic!("a hart's number is below the chip's hart count");
            }
        };
        Self {
            hart: Hart {
                _local: PhantomData,
            },
        }
    }

    /// This admission's local execution identity.
    pub const fn hart(&self) -> &Hart<H> {
        &self.hart
    }

    /// End stack-install authority while retaining the local execution identity.
    pub(crate) const fn into_hart(self) -> Hart<H> {
        self.hart
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_keeps_the_facts_defined_local_identity_without_storage() {
        let admission = PreAdmission::<{ crate::BOOT_HART }>::new();
        assert_eq!(admission.hart().id().octet(), crate::BOOT_HART);
        assert_eq!(core::mem::size_of_val(&admission), 0);
        let hart = admission.into_hart();
        assert_eq!(hart.id().octet(), crate::BOOT_HART);
    }
}
