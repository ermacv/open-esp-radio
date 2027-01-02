//! What the facts say of each word that a test's journal holds (`oer-portable-machine-model`): the table
//! of a unit, and the words that a chip's table is made of. For tests alone: no register's module has any
//! of it.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use oer_portable_values_bounded::{Index, Length};

use crate::{
    Error,
    mmio::{BlockType, Element, FieldClass, Register, Reset, parse_bits},
    unit::Unit,
};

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
    /// It stands through its block's reset.
    stands: bool,
    /// The bits that are the gates of other blocks' registers.
    opens: u32,
    /// The blocks, by their bases, that a reset line in this word erases.
    erases: Vec<u64>,
}

/// What keeps registers from the CPU, which says how its bit stands as they are kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keeper {
    /// A clock's gate: shut as zero.
    Clock,
    /// The power of memories: off as one.
    Power,
}

/// One bit of a word of a chip: a gate, a power's switch or a reset line, in the block at `base`.
#[derive(Clone, Debug)]
pub struct Control {
    pub name: String,
    pub base: u64,
    pub offset: u64,
    pub mask: u32,
}

impl Control {
    fn render(&self) -> String {
        format!(
            "::oer_portable_machine_model::Control {{ name: {:?}, base: \
             ::oer_portable_values_address_space::Address::new({:#x}), offset: \
             ::oer_portable_values_address_space::Offset::new({:#x}), mask: {:#x} }}",
            self.name, self.base, self.offset, self.mask
        )
    }
}

/// What of the chip around it a block's registers depend on.
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// What keeps them, each from its offset on.
    pub gates: Vec<(Keeper, Control, u32)>,
    /// The lines that erase them, all together.
    pub lines: Vec<Control>,
}

/// One field of a register, as the table takes it.
#[derive(Clone, Copy, Debug)]
pub struct Bits {
    pub low: Index<32>,
    pub width: Length<32>,
    pub class: FieldClass,
    /// What every read of it gives, where a record showed it.
    pub reads: Option<u32>,
}

/// The words of one block, by their offset.
#[derive(Clone, Debug, Default)]
pub struct Words(BTreeMap<u64, Word>);

/// The bits of `width` from `low` on.
fn bits(low: Index<32>, width: Length<32>) -> u32 {
    let ones = u32::MAX
        .checked_shr(32_u32.saturating_sub(width.to_u32()))
        .unwrap_or(0);
    ones.wrapping_shl(low.to_u32())
}

impl Words {
    /// The register `name` of `width` bits lies at byte `offset` of the block.
    pub fn take(
        &mut self,
        name: &str,
        offset: u64,
        width: Length<32>,
        reset: Option<Reset>,
        stands: bool,
        fields: impl IntoIterator<Item = Bits>,
    ) {
        let lane = offset % 4;
        let shift = u32::try_from(lane).unwrap_or(0).saturating_mul(8);
        let place = |bits: u32| bits.wrapping_shl(shift);
        let word = self.0.entry(offset.saturating_sub(lane)).or_default();
        word.names.push(name.to_owned());
        word.stands |= stands;
        if let Some(reset) = reset {
            let whole = bits(Index::constant::<0>(), width);
            let known = reset.mask.unwrap_or(whole) & whole;
            word.known |= place(known);
            word.reset |= place(reset.value & known);
        }
        for Bits {
            low,
            width,
            class,
            reads,
        } in fields
        {
            let field = place(bits(low, width));
            match class {
                FieldClass::ReadOnly | FieldClass::ReadObserved | FieldClass::DebugOnly => {
                    word.hardware |= field;
                }
                FieldClass::WriteTrigger => word.triggers |= field,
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
                word.hardware |= field;
                word.known |= field;
                word.reset = word.reset & !field | place(value.wrapping_shl(low.to_u32())) & field;
            }
        }
    }

    /// The bits of `mask` in the word at `offset` are the gate of a block's registers.
    pub fn opens(&mut self, offset: u64, mask: u32) {
        self.0.entry(offset).or_default().opens |= mask;
    }

    /// A reset line in the word at `offset` erases the block at `base`.
    pub fn erases(&mut self, offset: u64, base: u64) {
        let erases = &mut self.0.entry(offset).or_default().erases;
        if !erases.contains(&base) {
            erases.push(base);
        }
    }

    /// The value of the block `name` in what is `around` it: a `BlockFacts` of the journal's.
    pub fn render(&self, name: &str, around: &Around) -> String {
        let gates: Vec<_> = around
            .gates
            .iter()
            .map(|(keeper, control, from)| {
                format!(
                    "::oer_portable_machine_model::Gate {{ keeper: ::oer_portable_machine_model::Keeper::{keeper:?}, \
                     control: {}, from: ::oer_portable_values_address_space::Offset::new({from:#x}) }}",
                    control.render()
                )
            })
            .collect();
        let gates = gates.join(", ");
        let lines: Vec<_> = around.lines.iter().map(Control::render).collect();
        let mut out = format!(
            "::oer_portable_machine_model::BlockFacts {{ name: {name:?}, gates: &[{gates}], lines: &[{}], words: &[\n",
            lines.join(", ")
        );
        for (offset, word) in &self.0 {
            let Word {
                names,
                hardware,
                triggers,
                reset,
                known,
                stands,
                opens,
                erases,
            } = word;
            let erases: Vec<_> = erases
                .iter()
                .map(|base| format!("::oer_portable_values_address_space::Address::new({base:#x})"))
                .collect();
            let erases = erases.join(", ");
            let names = names.join("/");
            let _infallible = writeln!(
                out,
                "        ::oer_portable_machine_model::WordFacts {{ offset: \
                 ::oer_portable_values_address_space::Offset::new({offset:#x}), name: {names:?}, \
                 hardware: {hardware:#x}, triggers: {triggers:#x}, reset: {reset:#x}, known: {known:#x}, \
                 stands: {stands}, opens: {opens:#x}, erases: &[{erases}] }},"
            );
        }
        out.push_str("    ] }");
        out
    }
}

/// The reset of `element`, of its own where its register's elements differ.
fn reset_of(register: &Register, element: &Element) -> Option<Reset> {
    if register.element_resets.is_empty() {
        return register.reset;
    }
    let dim = register.dim?;
    let own = (0..dim.count).position(|index| {
        let index = dim.first.wrapping_add(index).to_string();
        register.name.replace("%s", &index) == element.name
    })?;
    register.element_resets.get(own).copied()
}

/// The table of a unit's `block`: a static of its name, its words by their offset.
///
/// # Errors
///
/// A field's bits do not parse, which its loading refuses before.
pub fn of_block(block: &BlockType) -> Result<String, Error> {
    let mut words = Words::default();
    for element in &block.elements {
        let Some(register) = block.templates.get(&element.key) else {
            continue;
        };
        let mut fields = Vec::with_capacity(register.fields.len());
        for field in &register.fields {
            let (low, width) = parse_bits(&field.bits).map_err(|kind| {
                Error::new(
                    &format!("{}.{}.{}", block.name(), element.name, field.name),
                    kind,
                )
            })?;
            fields.push(Bits {
                low,
                width,
                class: field.class,
                reads: field.reads.as_ref().map(|reads| reads.value),
            });
        }
        words.take(
            &element.name,
            u64::from(element.offset.get()),
            element.width,
            reset_of(register, element),
            register.stands_through_reset.is_some(),
            fields,
        );
    }
    Ok(format!(
        "/// The words of `{name}` by the unit's facts.\n\
         pub static {name}: ::oer_portable_machine_model::BlockFacts = {};\n",
        words.render(block.name(), &Around::default()),
        name = block.name(),
    ))
}

/// The recipe of the tests' tables of `units`, each its directory (`ip/<vendor>/<unit>`): their statics
/// written to `out/words.rs`; the directories of their facts, for the recipe to track.
///
/// # Errors
///
/// A unit does not load, or the file is not written.
pub fn render_into(units: &[PathBuf], out: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut text = String::new();
    for directory in units {
        let unit = Unit::load(&oer_host_os_files::Host, directory)?;
        text.push_str(&of_block(unit.block())?);
    }
    let path = out.join("words.rs");
    std::fs::write(&path, text).map_err(|error| Error::new(&path.display().to_string(), error))?;
    Ok(units.iter().map(|unit| unit.join("facts")).collect())
}
