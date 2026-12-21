//! Rust names of the model's entities: the shape's rules
//! (`oer_tools_registers_shape::names`) and a block type's prefix.

pub(super) use oer_tools_registers_shape::names::{
    camel, camel_snake, ident, push_doc, snake, strip, valid,
};

use crate::chip_model::BlockType;

/// The vendor prefix of a block type's names: the shape's prefix of its
/// top-level registers and groups.
pub(super) fn block_prefix(block: &BlockType) -> String {
    oer_tools_registers_shape::names::prefix(
        block
            .file
            .registers
            .iter()
            .map(|register| register.name.as_str())
            .chain(block.file.groups.iter().map(|group| group.name.as_str())),
    )
}
