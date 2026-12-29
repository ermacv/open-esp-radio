//! What the facts say of each word that a test's journal holds (`oer-portable-machine-model`):
//! rendered for tests alone, beside the PAC and never in it.

use std::{collections::BTreeMap, fmt::Write as _};

use oer_build_registers_shape::mmio::FieldClass;
use oer_portable_values_bounded::{Index, Length};

use crate::chip_model::{ChipModel, ExpandedField, ExpandedRegister, Location};

/// One word of a block. Bits of no field and those of any other class are held as they are written.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Word {
    /// The registers that lie in it.
    names: Vec<String>,
    /// The bits that no write reaches: only the hardware writes them, or every read of them gives one
    /// value.
    hardware: u32,
    /// The bits that start something and hold nothing.
    triggers: u32,
    /// The value at the reset, or what every read gives, in the bits of `known`.
    reset: u32,
    known: u32,
}

/// The bits of `width` from `low` on.
fn bits(low: Index<32>, width: Length<32>) -> u32 {
    let ones = u32::MAX
        .checked_shr(32_u32.saturating_sub(width.to_u32()))
        .unwrap_or(0);
    ones.wrapping_shl(low.to_u32())
}

impl Word {
    /// `register`, whose lowest bit is the word's bit `shift`.
    fn take(&mut self, register: &ExpandedRegister, shift: u32) {
        let name = register
            .identity
            .strip_prefix(&register.instance)
            .and_then(|name| name.strip_prefix('.'))
            .unwrap_or(&register.identity);
        self.names.push(name.to_owned());
        let place = |bits: u32| bits.wrapping_shl(shift);
        if let Some(reset) = register.reset {
            let whole = bits(Index::constant::<0>(), register.width);
            let known = reset.mask.unwrap_or(whole) & whole;
            self.known |= place(known);
            self.reset |= place(reset.value & known);
        }
        for ExpandedField {
            low,
            width,
            class,
            reads,
            ..
        } in &register.fields
        {
            let field = place(bits(*low, *width));
            match class {
                FieldClass::ReadOnly | FieldClass::ReadObserved | FieldClass::DebugOnly => {
                    self.hardware |= field;
                }
                FieldClass::WriteTrigger => self.triggers |= field,
                FieldClass::Plain
                | FieldClass::WriteOnly
                | FieldClass::WriteOneToClear
                | FieldClass::SetOnly
                | FieldClass::SelfClearing
                | FieldClass::HardwareWritten
                | FieldClass::ReadClears
                | FieldClass::Unknown => {}
            }
            if let Some(value) = reads {
                self.hardware |= field;
                self.known |= field;
                self.reset = self.reset & !field | place(value.wrapping_shl(low.to_u32())) & field;
            }
        }
    }
}

/// The table of `model`'s blocks: one `BlockFacts` an MMIO instance, by its base, its words by their
/// offset.
pub(crate) fn render(model: &ChipModel) -> String {
    let mut blocks: BTreeMap<u64, (&str, BTreeMap<u64, Word>)> = model
        .instances()
        .iter()
        .map(|instance| (instance.base, (instance.name.as_str(), BTreeMap::new())))
        .collect();
    let bases: BTreeMap<String, u64> = blocks
        .iter()
        .map(|(base, (name, _))| ((*name).to_owned(), *base))
        .collect();
    for register in model.registers() {
        let Location::Mmio { address } = register.location else {
            continue;
        };
        let Some(base) = bases.get(&register.instance) else {
            continue;
        };
        let Some((offset, (_, words))) = address.checked_sub(*base).zip(blocks.get_mut(base))
        else {
            continue;
        };
        let shift = u32::try_from(offset % 4).unwrap_or(0).saturating_mul(8);
        words
            .entry(offset - offset % 4)
            .or_default()
            .take(register, shift);
    }
    let mut out = String::from(
        "/// What the chip's facts say of each block, by its base.\n\
         pub static BLOCKS: &[(u32, ::oer_portable_machine_model::BlockFacts)] = &[\n",
    );
    for (base, (name, words)) in &blocks {
        let _infallible = writeln!(
            out,
            "    ({base:#010x}, ::oer_portable_machine_model::BlockFacts {{ name: {name:?}, words: &["
        );
        for (offset, word) in words {
            let Word {
                names,
                hardware,
                triggers,
                reset,
                known,
            } = word;
            let names = names.join("/");
            let _infallible = writeln!(
                out,
                "        ::oer_portable_machine_model::WordFacts {{ offset: \
                 ::oer_portable_values_address_space::Offset::new({offset:#x}), name: {names:?}, \
                 hardware: {hardware:#x}, triggers: {triggers:#x}, reset: {reset:#x}, known: {known:#x} }},"
            );
        }
        out.push_str("    ] }),\n");
    }
    out.push_str("];\n");
    out
}
