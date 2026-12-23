#![no_std]
use core::marker::PhantomData;
use oer_portable_machine_riscv::OnHart;
use oer_soc_espressif_family_interrupt_table::{TaskEntry, TaskLineControl};
use oer_soc_espressif_family_platform_executor::Given;
use oer_soc_espressif_family_platform_executor::level::{LevelHost, LevelLine, LevelPlace, OwnLevel, Resting};

/// A host with everything of `H`'s but the entry.
pub struct Second<H, E>(PhantomData<(H, E)>);
impl<H: LevelHost, E: TaskEntry + 'static> LevelHost for Second<H, E> {
    type Entry = E;
    type Binding = H::Binding;
    type Start = H::Start;
    type Future<'a> = H::Future<'a>;
    type Output = H::Output;
    fn place() -> &'static LevelPlace<Self> {
        loop {}
    }
    fn make<'a>(start: Given<'a, Self::Start>, own: OwnLevel) -> Self::Future<'a> {
        H::make(start, own)
    }
}

/// The proof that one level task rests starts that one, though the two are
/// alike in every type but the host.
pub fn start<H, E, K>(
    line: &mut LevelLine<H, K>,
    rests: Resting<H>,
    other_rests: Resting<Second<H, E>>,
    start: H::Start,
    hart: &OnHart<0>,
) where
    H: LevelHost,
    E: TaskEntry + 'static,
    K: TaskLineControl<0>,
{
    #[cfg(not(ui_reject))]
    line.start(rests, start, hart);
    #[cfg(ui_reject)]
    line.start(other_rests, start, hart); // ui-error: E0308
}
