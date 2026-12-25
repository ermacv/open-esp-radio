#![no_std]
use core::future::{Ready, ready};
use core::marker::PhantomData;
use oer_soc_espressif_family_interrupt_table::TaskEntry;
use oer_soc_espressif_family_platform_executor::{
    Given, OwnLevel,
    level::{LevelHost, LevelPlace},
    task::Wakes,
};

/// A handle for good: what an output or a static would hold.
fn keep(_: Given<'static, u32>) {}

pub struct Kept<E, B>(PhantomData<fn() -> (E, B)>);

impl<E: TaskEntry + 'static, B: Wakes> LevelHost for Kept<E, B> {
    type Entry = E;
    type Binding = B;
    type Start = u32;
    type Future<'a> = Ready<()>;
    type Output = ();
    fn place() -> &'static LevelPlace<Self> {
        loop {}
    }
    /// The start's handle lives no longer than the future made around it: a
    /// maker may take the start, and never keep its handle.
    fn make<'a>(start: Given<'a, u32>, _: OwnLevel) -> Ready<()> {
        #[cfg(not(ui_reject))]
        let _start = start.take();
        #[cfg(ui_reject)]
        keep(start); // ui-error: E0521
        ready(())
    }
}

pub fn used(start: Given<'static, u32>) {
    keep(start);
}
