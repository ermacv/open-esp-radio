#![no_std]
use oer_portable_values_bounded::Length;

#[cfg(not(ui_reject))]
pub const LENGTH: Length<4> = Length::constant::<4>();
// One past the maximum is no length within it.
#[cfg(ui_reject)]
pub const LENGTH: Length<4> = Length::constant::<5>();
// ui-error@outside: E0080: evaluation panicked: the length lies within its maximum
