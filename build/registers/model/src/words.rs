//! What a chip's facts say of each word that a test's journal holds (`oer-portable-machine-model`):
//! rendered for tests alone, beside the PAC and never in it.

use std::{collections::BTreeMap, fmt::Write as _};

use oer_build_registers_shape::words::{Bits, Words};

use crate::chip_model::{ChipModel, Location};

/// The table of `model`'s blocks: one `BlockFacts` an MMIO instance, by its base, its words by their
/// offset.
pub fn render(model: &ChipModel) -> String {
    let mut blocks = BTreeMap::new();
    for instance in model.instances() {
        let mut words = Words::default();
        for register in model.registers() {
            let Location::Mmio { address } = register.location else {
                continue;
            };
            if register.instance != instance.name {
                continue;
            }
            let name = register
                .identity
                .strip_prefix(&register.instance)
                .and_then(|name| name.strip_prefix('.'))
                .unwrap_or(&register.identity);
            words.take(
                name,
                // The expansion places a register from its instance's base on.
                address.saturating_sub(instance.base),
                register.width,
                register.reset,
                register.fields.iter().map(|field| Bits {
                    low: field.low,
                    width: field.width,
                    class: field.class,
                    reads: field.reads,
                }),
            );
        }
        blocks.insert(instance.base, words.render(&instance.name));
    }
    let mut out = String::from(
        "/// What the chip's facts say of each block, by its base.\n\
         pub static BLOCKS: &[(u32, ::oer_portable_machine_model::BlockFacts)] = &[\n",
    );
    for (base, block) in &blocks {
        let _infallible = writeln!(out, "    ({base:#010x}, {block}),");
    }
    out.push_str("];\n");
    out
}
