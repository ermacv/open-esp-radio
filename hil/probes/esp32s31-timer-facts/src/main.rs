#![cfg_attr(target_arch = "riscv32", no_std, no_main)]
#![cfg_attr(target_arch = "riscv32", feature(type_alias_impl_trait))]

//! SYSTIMER facts on the stand: targets loaded into
//! comparators 1 and 2 of unit 0, whose enables were written once at boot,
//! while the executor's own alarm keeps comparator 0. The host asks for a
//! case over HIL; the image runs it and answers with its counts and times
//! in the hart's cycles. Beside them a level's task waits by a timer of its
//! own, and is restarted. See the README.

#[cfg(target_arch = "riscv32")]
mod image;
#[cfg(target_arch = "riscv32")]
mod level;
#[cfg(any(target_arch = "riscv32", test))]
mod stamp;
#[cfg(any(target_arch = "riscv32", test))]
mod trial;
#[cfg(not(target_arch = "riscv32"))]
fn main() {}
