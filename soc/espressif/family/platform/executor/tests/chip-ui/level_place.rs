#![no_std]
use core::marker::PhantomData;
use oer_soc_espressif_family_interrupt_table::TaskEntry;
use oer_soc_espressif_family_platform_executor::Given;
use oer_soc_espressif_family_platform_executor::level::{LevelHost, LevelPlace, OwnLevel};

/// A host with everything of `H`'s but the entry.
pub struct Second<H, E>(PhantomData<(H, E)>);
impl<H: LevelHost, E: TaskEntry + 'static> LevelHost for Second<H, E> {
    type Entry = E;
    type Binding = H::Binding;
    type Start = H::Start;
    type Future<'a> = H::Future<'a>;
    type Output = H::Output;
    fn place() -> &'static LevelPlace<Self> {
        // A place is its one host's: a second host of it would bind it again.
        #[cfg(ui_reject)]
        return H::place(); // ui-error: E0308
        #[cfg(not(ui_reject))]
        loop {}
    }
    fn make<'a>(start: Given<'a, Self::Start>, own: OwnLevel) -> Self::Future<'a> {
        H::make(start, own)
    }
}
