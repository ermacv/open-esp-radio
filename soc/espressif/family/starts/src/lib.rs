//! What a start of the chip leaves in reset-retained memory, for the next start, for its program and for a host that asks
//! a board that fell silent: the last stage that the boot reached ([`stage`]), and the words beside it that count the
//! starts ([`words`]).
#![no_std]
#![forbid(unsafe_code)]

pub mod stage;
pub mod words;
