//! Where the chip's blocks lie: one place for each instance. What a part of the chip asks of a
//! place beyond that is a trait beside that part.
#![forbid(unsafe_code)]

use oer_portable_machine_mmio::{At, Instance, Placement};

pub(crate) mod sealed {
    /// Only this crate says where the blocks lie.
    pub trait Sealed {}
}

/// A place for each instance.
pub trait Places {
    /// The placement of the parts of the instance `I`.
    type At<I: Instance>: Placement;
}

/// The chip's own places, at their fixed addresses.
pub enum ChipPlaces {}

impl sealed::Sealed for ChipPlaces {}

impl Places for ChipPlaces {
    type At<I: Instance> = At<I>;
}
