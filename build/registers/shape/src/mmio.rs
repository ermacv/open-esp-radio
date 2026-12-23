//! A block reached by MMIO, bound to no chip: its type file, one hardware
//! block with every register at an offset from the block's base; the
//! checks it passes alone; and its render, the register modules and the
//! accessors of an owner's words over `oer-portable-machine-mmio`.
//!
//! What a chip adds comes in as values: the numbers its facts give a
//! symbol are in the text before [`BlockType::read`], the dictionaries its
//! types share are [`Definitions`], and the RAM regions and the layouts'
//! ranges a field names are [`render::TypePlan::new`]'s arguments. Where an
//! instance lies and who owns its words is the chip's model's.

mod block_type;
mod error;
pub mod forms;
pub mod owner;
pub mod render;
mod source;
#[cfg(test)]
mod tests;

pub use block_type::{
    BlockType, Context, Element, ExpansionBudget, ONE_BIT, bits, bytes, check_dictionary,
    check_flags, check_name, mask, parse_bits,
};
pub use error::{Error, ErrorKind};
pub use source::{
    Arithmetic, Command, DMA_REGION, DeclaredValues, Definitions, Dictionary, Dim, Field,
    FieldClass, Flag, FlagSet, Group, Integer, InterruptOutput, InterruptPair, OpaqueReview,
    Pointer, PointerEncoding, ReadSafe, Register, Reserved, Reset, ReviewOverride, Sourced, Space,
    StoredWhole, TYPE_SCHEMA, TypeFile, TypeHeader, TypeReview, Value, ValueRange, VendorNarrowing,
    View, Window, WriteRange,
};
