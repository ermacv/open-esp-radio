//! The operations of the front end's divisions, over a journal of register accesses. They stand
//! outside the block's crate, whose types its models take.

mod clocks;
mod estimator;
mod frequency;
mod front_end;
mod iq_correction;
mod on_journal;
mod pbus;
mod pbus_memory;
mod power_detector;
mod receive_dc_offset;
mod tones;
mod transmit_dc_offset;
