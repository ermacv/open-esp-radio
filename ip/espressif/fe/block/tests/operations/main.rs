//! The operations of the front end's divisions, over a journal of register accesses. They stand
//! outside the block's crate, whose types its models take.

mod estimator;
mod on_journal;
mod pbus;
mod pbus_memory;
mod receive_dc_offset;
