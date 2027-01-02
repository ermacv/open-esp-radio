//! A block inside a SoC as its own directory holds it
//! (`ip/<vendor>/<unit>`): `facts/type.toml`, its registers
//! ([`mmio`]); `facts/unit.toml`, the clocks and resets it asks
//! for, how its words divide among its owners and which division serves
//! which of its interrupt outputs; and `facts/sources.toml`, what they
//! cite. Its reading and its render read no file of a chip.
//!
//! What a chip adds is in types: an instance is a type with a base
//! (`oer_portable_machine_mmio::Instance`), and the unit's `Outputs` asks it for
//! the source each interrupt output is bound to. Each reset that the unit asks for is a
//! type (`resets`), by which a chip binds the instance's line.

use oer_portable_values_address_space::Offset;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oer_host_os_files::FileSystem;
use serde::Deserialize;

use crate::{
    Error,
    layouts::{self, LayoutField, MemoryLayout, Reach},
    line,
    mmio::{
        BlockType, DMA_REGION, Definitions, ExpansionBudget, FieldClass, InterruptOutput, ONE_BIT,
        Register, Space, VendorNarrowing, bytes,
        forms::{
            self, FixedRegisterSequence, InterruptSnapshot, Proven, Site, StoredImage,
            ZeroBasedFieldWrite,
        },
        owner::{self, Division, Held, Owner, Reached},
        parse_bits,
        render::{Addressed, TypePlan, clean, render_type},
    },
    names::{self, push_doc},
    source::{Source, Sources},
};

#[cfg(test)]
mod tests;

/// The most divisions one block gives its parts (`oer_portable_machine_mmio`'s
/// `Block::divide`).
const PARTS: usize = 4;

/// The proof that the code runs on a hart, generic over the hart.
const HART_PROOF: &str = "oer_portable_machine_riscv::OnHart";

/// The unit's file, `facts/unit.toml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct UnitFile {
    inputs: Inputs,
    /// Each hart reaches its own copy of the block at one address: every division is one type a hart.
    #[serde(default)]
    hart_local: bool,
    divisions: Vec<DivisionEntry>,
    /// The stores of the shared divisions of a block that each hart has its own of.
    #[serde(default)]
    images: Vec<StoredImage>,
    #[serde(default)]
    undivided: Option<Undivided>,
    #[serde(default)]
    snapshots: Vec<InterruptSnapshot>,
    #[serde(default)]
    sequences: Vec<FixedRegisterSequence>,
    #[serde(default)]
    narrowings: Vec<VendorNarrowing>,
    #[serde(default)]
    zero_based_field_writes: Vec<ZeroBasedFieldWrite>,
    #[serde(default)]
    record_words: Vec<RecordWord>,
}

/// A register whose observation a diagnostic record keeps as the hardware has it: its read
/// value gives the whole word, undecoded.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RecordWord {
    /// The register, as the type names it.
    pub register: String,
    /// Which record keeps the word, and why its fields do not suffice.
    pub reason: String,
    pub sources: Vec<String>,
}

/// The access forms of the unit's words that no field accessor expresses,
/// each a method of the division that holds its words, a narrowing one of its
/// field's writer. A register is named as the type names it.
#[derive(Clone, Debug)]
pub struct Forms {
    pub snapshots: Vec<InterruptSnapshot>,
    pub sequences: Vec<FixedRegisterSequence>,
    pub narrowings: Vec<VendorNarrowing>,
    pub zero_based_field_writes: Vec<ZeroBasedFieldWrite>,
}

/// What the block asks of the SoC around it, by role: a chip binds each
/// role of each instance.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    #[serde(default)]
    pub clocks: Vec<String>,
    #[serde(default)]
    pub resets: Vec<String>,
    /// The powers of its memories.
    #[serde(default)]
    pub powers: Vec<String>,
    /// What its registers stand on that no one bit switches.
    #[serde(default)]
    pub conditions: Vec<String>,
    pub sources: Vec<String>,
}

/// The words one owner of the block holds.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DivisionEntry {
    /// Its type's name.
    pub name: String,
    pub description: String,
    /// The registers it holds whole, by the type's names: a repeated one
    /// (`%s`) with every element.
    #[serde(default)]
    pub registers: Vec<String>,
    /// Byte registers of shared divisions that it reads and never writes.
    #[serde(default)]
    pub observes: Vec<String>,
    /// Its fields of words of write triggers that divisions split.
    #[serde(default)]
    pub triggers: Vec<TriggerFields>,
    /// The interrupt outputs its owner's handler serves: one name, or a list
    /// where the bank of a `shared` division acknowledges several.
    #[serde(default, deserialize_with = "one_or_many")]
    pub interrupt: Vec<String>,
    /// Reached by every execution context at once through `&self`: words
    /// whose reads change nothing and whose writes read nothing back.
    #[serde(default)]
    pub shared: bool,
    /// A `shared` division whose owner is `Copy`, one value a holder: what it
    /// writes only clears interrupts.
    #[serde(default)]
    pub copy: bool,
    pub sources: Vec<String>,
}

/// A string, or a list of strings.
///
/// # Errors
///
/// The value is neither.
pub fn one_or_many<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(name) => vec![name],
        OneOrMany::Many(names) => names,
    })
}

/// Fields of one word of one-bit write triggers.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerFields {
    pub register: String,
    pub fields: Vec<String>,
}

/// The words no division holds.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undivided {
    #[serde(default)]
    registers: Vec<String>,
    #[serde(default)]
    triggers: Vec<TriggerFields>,
    reason: String,
}

/// The words the PAC's root claims for one instance at once, and what they
/// give: one division, or the divisions one block divides into.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Claim<'u> {
    /// The type of the word list.
    pub words: String,
    /// The function that divides the block, none for one division alone.
    pub divide: Option<String>,
    /// The divisions, in the order the function gives them.
    pub divisions: Vec<&'u str>,
}

/// A unit, read and checked: what its crate's recipe renders and what a
/// chip's register model takes of it.
#[derive(Clone, Debug)]
pub struct Unit {
    block: BlockType,
    file: UnitFile,
    /// What each division reaches, in the file's order.
    reached: Vec<Reached>,
    /// The divisions one block divides into, by position; empty when each
    /// stands alone.
    joined: Vec<usize>,
    forms: Forms,
    /// The structures in RAM it reads or writes.
    layouts: Vec<MemoryLayout>,
    /// The division that has each form but a narrowing, by the form's name.
    holders: BTreeMap<String, usize>,
    sources: Vec<Source>,
}

/// What a word is still to be given: whole, or its trigger fields.
enum Left {
    Word,
    Fields(BTreeSet<String>),
}

impl Unit {
    /// The three files of the unit at `directory`, its facts: its type, its
    /// divisions and its sources.
    pub fn files(directory: &Path) -> [PathBuf; 3] {
        let facts = directory.join("facts");
        [
            facts.join("type.toml"),
            facts.join("unit.toml"),
            facts.join("sources.toml"),
        ]
    }

    /// The unit at `directory` in `fs`, every rule of its files checked and
    /// every source it cites one of its sources.
    ///
    /// # Errors
    ///
    /// A file does not read or parse, or an entry is refused.
    pub fn load(fs: &dyn FileSystem, directory: &Path) -> Result<Self, Error> {
        let [type_path, unit_path, sources_path] = Self::files(directory);
        let sources = Sources::load(fs, &sources_path)?;
        let ids = sources
            .sources
            .iter()
            .map(|source| source.id.clone())
            .collect::<BTreeSet<_>>();
        let text = |path: &Path| {
            crate::read_text(fs, path)
                .map_err(|error| Error::new(&path.display().to_string(), error))
        };
        let block = BlockType::read(
            &type_path,
            &text(&type_path)?,
            &ids,
            &mut ExpansionBudget::default(),
            &Definitions::default(),
        )
        .map_err(|error| {
            Error::new(
                &error.entity,
                format!("{}: {}", type_path.display(), error.kind),
            )
        })?;
        let file: UnitFile = toml_edit::de::from_str(&text(&unit_path)?)
            .map_err(|error| Error::new(&unit_path.display().to_string(), error.to_string()))?;
        let layouts = Self::load_layouts(fs, directory, &ids)?;
        layouts::check_carries(&block, &layouts)
            .map_err(|error| Error::new(&error.entity, error.kind))?;
        Self::check_pointers(&block, &layouts, &ids)?;
        Self::check(block, file, layouts, sources.sources, &ids)
    }

    /// The layouts of `facts/layouts`, none where there is no such directory:
    /// each cites the unit's sources. The one memory it names is its
    /// instance's, by the DMA region's name.
    fn load_layouts(
        fs: &dyn FileSystem,
        directory: &Path,
        ids: &BTreeSet<String>,
    ) -> Result<Vec<MemoryLayout>, Error> {
        let facts = directory.join("facts");
        let entries = facts.join("layouts");
        if fs.metadata(&entries).is_err() {
            return Ok(Vec::new());
        }
        let mut files = fs
            .read_dir(&entries)
            .map_err(|error| Error::new(&entries.display().to_string(), error))?
            .into_iter()
            .map(|name| format!("layouts/{}", name.to_string_lossy()))
            .collect::<Vec<_>>();
        files.sort();
        let layouts = layouts::parse_layouts(fs, &facts, &files)?;
        layouts::validate_layout_set(&layouts)?;
        for layout in &layouts {
            for review in &layout.review {
                if let Some(id) = review.sources.iter().find(|id| !ids.contains(*id)) {
                    return Err(Error::new(
                        &review.entity,
                        format!("cites {id}, no source of the unit"),
                    ));
                }
            }
            // Of a field's address the reader allows this region alone.
            if let Some(region) = layout.placement.iter().find(|region| *region != DMA_REGION) {
                return Err(Error::new(
                    &layout.name,
                    format!(
                        "names the RAM region {region}, a chip's: a unit has its instance's memory alone (`{DMA_REGION}`)"
                    ),
                ));
            }
            if layout
                .units
                .iter()
                .flat_map(|unit| &unit.fields)
                .any(LayoutField::is_word_index)
            {
                return Err(Error::new(
                    &layout.name,
                    "holds an index of a chip's memory: a unit holds addresses alone",
                ));
            }
            if !layout.placement.is_empty() && !layout.is_dma_target() {
                return Err(Error::new(
                    &layout.name,
                    "is placed, and is no structure of words or array of them",
                ));
            }
        }
        Ok(layouts)
    }

    /// Whether its registers or its layouts hold an address: its instance names
    /// the memory they lie in (`Addresses` of `oer-portable-machine-mmio`).
    pub fn addresses_memory(&self) -> bool {
        !layouts::of_an_instance(&self.layouts).is_empty()
            || self
                .block
                .templates
                .values()
                .flat_map(|register| &register.fields)
                .any(|field| field.pointer.is_some())
    }

    /// Each pointer of `block` cites a source of `ids` and names the instance's
    /// memory, and a layout of `layouts` placed in it.
    fn check_pointers(
        block: &BlockType,
        layouts: &[MemoryLayout],
        ids: &BTreeSet<String>,
    ) -> Result<(), Error> {
        for (key, register) in &block.templates {
            for field in &register.fields {
                let Some(pointer) = &field.pointer else {
                    continue;
                };
                let fail = |why: String| {
                    Error::new(&format!("{}.{key}.{}", block.name(), field.name), why)
                };
                if let Some(id) = pointer.sources.iter().find(|id| !ids.contains(*id)) {
                    return Err(fail(format!("cites {id}, no source of the unit")));
                }
                if pointer.placement != DMA_REGION {
                    return Err(fail(format!(
                        "its address lies in {}, a chip's region: a unit has its instance's memory alone (`{DMA_REGION}`)",
                        pointer.placement
                    )));
                }
                if let Some(target) = &pointer.points_to
                    && !layouts
                        .iter()
                        .any(|layout| layout.name == *target && layout.is_dma_target())
                {
                    return Err(fail(format!(
                        "it points to {target}, no layout of the unit placed in `{DMA_REGION}`"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Whether each hart reaches its own copy of the block, so that every owner of it says its hart.
    pub fn hart_local(&self) -> bool {
        self.file.hart_local
    }

    /// The type's name.
    pub fn name(&self) -> &str {
        self.block.name()
    }

    /// Its registers.
    pub fn block(&self) -> &BlockType {
        &self.block
    }

    /// What it asks of the SoC.
    pub fn inputs(&self) -> &Inputs {
        &self.file.inputs
    }

    /// Its interrupt outputs.
    pub fn outputs(&self) -> &[InterruptOutput] {
        &self.block.file.interrupt_outputs
    }

    /// Its divisions.
    pub fn divisions(&self) -> &[DivisionEntry] {
        &self.file.divisions
    }

    /// The structures in RAM it reads or writes.
    pub fn layouts(&self) -> &[MemoryLayout] {
        &self.layouts
    }

    /// The access forms of its words.
    pub const fn forms(&self) -> &Forms {
        &self.forms
    }

    /// The division that has the form `name`, a narrowing apart.
    pub fn holder(&self, name: &str) -> Option<&DivisionEntry> {
        self.file.divisions.get(*self.holders.get(name)?)
    }

    /// The division `name`.
    pub fn division(&self, name: &str) -> Option<&DivisionEntry> {
        self.file
            .divisions
            .iter()
            .find(|division| division.name == name)
    }

    /// The claims of one instance: together they hold every divided word
    /// once.
    pub fn claims(&self) -> Vec<Claim<'_>> {
        let alone = self
            .file
            .divisions
            .iter()
            .enumerate()
            .filter(|(position, _)| !self.joined.contains(position))
            .map(|(_, division)| Claim {
                words: format!("{}Words", division.name),
                divide: None,
                divisions: vec![division.name.as_str()],
            });
        let joined = (!self.joined.is_empty()).then(|| Claim {
            words: self.joined_name(),
            divide: Some(format!("{}_divide", self.stem())),
            divisions: self
                .joined
                .iter()
                .filter_map(|position| self.file.divisions.get(*position))
                .map(|division| division.name.as_str())
                .collect(),
        });
        alone.chain(joined).collect()
    }

    /// What its facts cite, in the file's order.
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    fn stem(&self) -> String {
        names::snake(self.name())
    }

    /// The type of the words several divisions share a block of.
    fn joined_name(&self) -> String {
        format!("{}Division", names::camel(self.name()))
    }

    fn check(
        block: BlockType,
        mut file: UnitFile,
        layouts: Vec<MemoryLayout>,
        sources: Vec<Source>,
        ids: &BTreeSet<String>,
    ) -> Result<Self, Error> {
        let name = block.name().to_owned();
        let cite = |entity: &str, cited: &[String]| -> Result<(), Error> {
            if cited.is_empty() {
                return Err(Error::new(entity, "it cites no source"));
            }
            match cited.iter().find(|id| !ids.contains(*id)) {
                Some(id) => Err(Error::new(
                    entity,
                    format!("cites {id}, no source of the unit"),
                )),
                None => Ok(()),
            }
        };
        if block.space() != Space::Mmio {
            return Err(Error::new(&name, "a unit's registers are reached by MMIO"));
        }
        if let Some(element) = block
            .elements
            .iter()
            .find(|element| !matches!(bytes(element.width), 1 | 4))
        {
            return Err(Error::new(
                &format!("{name}.{}", element.name),
                "a unit's division holds 32-bit words and bytes",
            ));
        }
        cite(&name, &file.inputs.sources)?;
        for pair in &block.file.interrupt_pairs {
            let entity = format!("{name}.{} -> {}", pair.status, pair.clear);
            cite(&entity, &pair.sources)?;
        }
        for roles in [
            &file.inputs.clocks,
            &file.inputs.resets,
            &file.inputs.powers,
            &file.inputs.conditions,
        ] {
            let distinct = roles.iter().collect::<BTreeSet<_>>();
            if distinct.len() != roles.len() || roles.iter().any(|role| !names::valid(role)) {
                return Err(Error::new(
                    &name,
                    "a role of its inputs is no identifier or is named twice",
                ));
            }
        }
        // Every word, by offset, and what of it no division or `undivided`
        // has taken yet.
        let mut left = BTreeMap::new();
        for element in &block.elements {
            left.insert(element.offset, Left::Word);
        }
        let mut types = BTreeSet::new();
        let mut served = BTreeSet::new();
        let mut reached = Vec::new();
        for division in &file.divisions {
            let entity = format!("{name}.{}", division.name);
            let upper = division
                .name
                .starts_with(|character: char| character.is_ascii_uppercase());
            if !upper
                || !division
                    .name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
                || !types.insert(division.name.as_str())
            {
                return Err(Error::new(
                    &entity,
                    "the division's name is no UpperCamelCase type or is taken",
                ));
            }
            if division.description.trim().is_empty() {
                return Err(Error::new(&entity, "the division needs a description"));
            }
            cite(&entity, &division.sources)?;
            if division.interrupt.len() > 1 && !division.shared {
                return Err(Error::new(
                    &entity,
                    "serves several outputs and is not shared: each has a handler",
                ));
            }
            for output in &division.interrupt {
                if !block
                    .file
                    .interrupt_outputs
                    .iter()
                    .any(|known| known.name == *output)
                {
                    return Err(Error::new(
                        &entity,
                        format!("serves {output}, no interrupt output of the type"),
                    ));
                }
                if !served.insert(output.as_str()) {
                    return Err(Error::new(
                        &entity,
                        format!("serves {output}, which another division serves"),
                    ));
                }
            }
            let words = take(
                &block,
                &mut left,
                &entity,
                &division.registers,
                &division.triggers,
            )?;
            if division.shared {
                check_shared(&block, &entity, &words, division.copy)?;
            }
            if division.copy && file.hart_local {
                return Err(Error::new(
                    &entity,
                    "a hart's own copy of the words has one value, not copies",
                ));
            }
            if division.copy && !division.shared {
                return Err(Error::new(&entity, "only a shared division is copied"));
            }
            reached.push(words);
        }
        observe(&block, &file.divisions, &mut reached)?;
        if let Some(undivided) = &file.undivided {
            let entity = format!("{name}.undivided");
            if undivided.reason.trim().is_empty() {
                return Err(Error::new(&entity, "it needs its reason"));
            }
            take(
                &block,
                &mut left,
                &entity,
                &undivided.registers,
                &undivided.triggers,
            )?;
        }
        for (offset, rest) in &left {
            let word = block
                .elements
                .iter()
                .find(|element| element.offset == *offset)
                .map_or("", |element| element.name.as_str());
            let entity = format!("{name}.{word}");
            match rest {
                Left::Word => {
                    return Err(Error::new(
                        &entity,
                        "no division holds the word and `undivided` does not name it",
                    ));
                }
                Left::Fields(fields) => {
                    if let Some(field) = fields.first() {
                        return Err(Error::new(
                            &format!("{entity}.{field}"),
                            "no division holds the trigger and `undivided` does not name it",
                        ));
                    }
                }
            }
        }
        let joined = join(&name, &reached)?;
        let mut forms = Forms {
            snapshots: std::mem::take(&mut file.snapshots),
            sequences: std::mem::take(&mut file.sequences),
            narrowings: std::mem::take(&mut file.narrowings),
            zero_based_field_writes: std::mem::take(&mut file.zero_based_field_writes),
        };
        for snapshot in &mut forms.snapshots {
            snapshot.clear = block
                .clear_of(&snapshot.status)
                .map_err(|reason| Error::new(&snapshot.name, reason))?
                .to_owned();
        }
        let holders = hold(&block, &forms, &file.images, &reached, &cite)?;
        for image in &file.images {
            let shared = holders
                .get(&image.name)
                .and_then(|position| file.divisions.get(*position))
                .is_some_and(|division| division.shared);
            if !file.hart_local || !shared {
                return Err(Error::new(
                    &image.name,
                    "a stored image is a shared division's, of a block that each hart has its own of",
                ));
            }
        }
        record_words(&block, &file.record_words, &reached, &cite)?;
        // A shared division reads, strobes, stores one field whole and
        // acknowledges a sample: another form writes a word others write.
        let writes = forms
            .zero_based_field_writes
            .iter()
            .map(|write| &write.name);
        for form in forms
            .sequences
            .iter()
            .map(|sequence| &sequence.name)
            .chain(writes)
        {
            if holders
                .get(form)
                .and_then(|position| file.divisions.get(*position))
                .is_some_and(|division| division.shared)
            {
                return Err(Error::new(
                    form,
                    "it writes a word of a shared division, whose one form is a sample with \
                     its acknowledgement",
                ));
            }
        }
        Ok(Self {
            block,
            file,
            reached,
            joined,
            forms,
            layouts,
            holders,
            sources,
        })
    }

    /// The division at `position` as the render takes an owner.
    fn owner(&self, position: usize) -> Option<Owner<'_>> {
        let division = self.file.divisions.get(position)?;
        Some(Owner {
            entity: format!("{}.{}", self.name(), division.name),
            name: &division.name,
            of: self.name(),
            description: Some(&division.description),
            sources: &division.sources,
            held: if division.shared {
                Held::Shared {
                    hart_proof: self.file.hart_local,
                    copy: division.copy,
                }
            } else {
                Held::Owned
            },
            hart_local: self.file.hart_local,
            words: self.reached.get(position)?,
            division: self.joined.contains(&position).then(|| self.joined_name()),
            place: None,
            // A snapshot's clear word is written only by its acknowledgement.
            acknowledged: self
                .held(position, &self.forms.snapshots, |snapshot| &snapshot.name)
                .filter_map(|snapshot| self.offset(&snapshot.clear))
                .collect(),
        })
    }

    /// The forms of `forms` that the division at `position` has.
    fn held<'u, F>(
        &'u self,
        position: usize,
        forms: &'u [F],
        name: impl Fn(&F) -> &String + 'u,
    ) -> impl Iterator<Item = &'u F> {
        forms
            .iter()
            .filter(move |form| self.holders.get(name(form)) == Some(&position))
    }

    /// The offset of the element `name`.
    fn offset(&self, name: &str) -> Option<Offset> {
        self.block
            .elements
            .iter()
            .find(|element| element.name == name)
            .map(|element| element.offset)
    }

    /// The unit's Rust: the registers of its type, what it asks of its
    /// instance, and its divisions over `oer-portable-machine-mmio`, each generic
    /// over the instance's place.
    ///
    /// # Errors
    ///
    /// A register or a division the render cannot give.
    pub fn render(&self) -> Result<String, Error> {
        let mut narrowings = Vec::new();
        for narrowing in &self.forms.narrowings {
            let (key, field) = narrowing
                .field
                .rsplit_once('.')
                .filter(|(key, _)| self.block.templates.contains_key(*key))
                .ok_or_else(|| Error::new(&narrowing.name, "it names no field of the type"))?;
            narrowings.push((key, field, narrowing));
        }
        let mut plan = TypePlan::new(
            &self.block,
            Addressed::Instance,
            &layouts::carried(&self.layouts, "super::layouts"),
            &narrowings,
        )?;
        for record in &self.file.record_words {
            let template = plan
                .templates
                .iter_mut()
                .find(|template| template.key == record.register)
                .ok_or_else(|| Error::new(&record.register, "it is no register of the type"))?;
            template.record = true;
        }
        let offset_of = |entity: &str, name: &str| {
            self.offset(name)
                .ok_or_else(|| Error::new(entity, format!("{name} is no register of the type")))
        };
        let mut output = String::new();
        let end = self
            .block
            .elements
            .iter()
            .filter_map(crate::mmio::Element::end)
            .max()
            .unwrap_or(Offset::new(0));
        line(
            &mut output,
            format_args!(
                "/// The bytes from the block's base to the end of its last register.\n\
                 pub const SIZE: usize = 0x{end:x};\n"
            ),
        );
        render_type(&mut output, &plan)?;
        if !self.outputs().is_empty() {
            render_outputs(&mut output, self);
        }
        render_roles(&mut output, self);
        for (position, division) in self.file.divisions.iter().enumerate() {
            let Some(owner) = self.owner(position) else {
                continue;
            };
            owner::render_owner(&mut output, &plan, &owner)?;
            let (hart, hart_use) = owner.hart();
            // One output names the owner's `InterruptSource`; several, only its
            // `InterruptSources`, so that it never stands where one is expected.
            let implements = match division.interrupt.as_slice() {
                [] => None,
                [output] => Some(format!(
                    "InterruptSource for {}<{hart_use}oer_portable_machine_mmio::At<I>> {{\n\
                     const SOURCE: oer_portable_machine_mmio::SourceNumber = I::{output};\n}}\n",
                    division.name
                )),
                outputs => Some(format!(
                    "InterruptSources for {}<{hart_use}oer_portable_machine_mmio::At<I>> {{\n\
                     const SOURCES: &'static [oer_portable_machine_mmio::SourceNumber] = &[{}];\n}}\n",
                    division.name,
                    outputs
                        .iter()
                        .map(|output| format!("I::{output}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            };
            if let Some(implements) = implements {
                line(
                    &mut output,
                    format_args!("impl<{hart}I: Outputs> oer_portable_machine_mmio::{implements}"),
                );
            }
            let mut body = String::new();
            owner::render_accessors(&mut body, &plan, &owner)?;
            if self.file.hart_local && division.shared {
                forms::render_proven_images(
                    &mut body,
                    &mut output,
                    &plan,
                    Proven {
                        entity: &owner.entity,
                        of: owner.of,
                        owned: &owner.words.owned,
                        proof: HART_PROOF,
                    },
                    self.held(position, &self.file.images, |image| &image.name),
                )?;
            }
            let site = Site {
                plan: &plan,
                owner: &owner,
                offset_of: &offset_of,
            };
            let forms = &self.forms;
            for sequence in self.held(position, &forms.sequences, |sequence| &sequence.name) {
                forms::render_sequence(&mut body, &site, sequence)?;
            }
            for write in self.held(position, &forms.zero_based_field_writes, |write| {
                &write.name
            }) {
                forms::render_zero_based_write(&mut body, &site, write)?;
            }
            for snapshot in self.held(position, &forms.snapshots, |snapshot| &snapshot.name) {
                forms::render_snapshot(&mut body, &mut output, &site, snapshot)?;
            }
            owner::render_impl(&mut output, &owner, &body);
        }
        if !self.joined.is_empty() {
            owner::render_division(
                &mut output,
                &Division {
                    name: self.joined_name(),
                    stem: self.stem(),
                    of: self.name(),
                    place: None,
                    members: self
                        .joined
                        .iter()
                        .filter_map(|position| self.owner(*position))
                        .collect(),
                },
            );
        }
        output.push_str(&layouts::render(&self.layouts, Reach::Instance)?);
        Ok(output)
    }
}

/// Give each form but a narrowing the one division that holds every word it
/// names; each has a method's name, its own, and cites a source.
fn hold(
    block: &BlockType,
    forms: &Forms,
    images: &[StoredImage],
    reached: &[Reached],
    cite: &impl Fn(&str, &[String]) -> Result<(), Error>,
) -> Result<BTreeMap<String, usize>, Error> {
    let mut names = BTreeSet::new();
    let mut begin = |name: &str, sources: &[String]| {
        if !names::method(name) || !names.insert(name.to_owned()) {
            return Err(Error::new(
                name,
                "the form's name is no lower_snake_case method or is taken",
            ));
        }
        cite(name, sources)
    };
    let mut holders = BTreeMap::new();
    let mut place = |name: &str, registers: &[&str]| {
        let mut holder = None;
        for register in registers {
            let mut elements = block
                .elements
                .iter()
                .filter(|element| element.name == *register || element.key == *register)
                .peekable();
            if elements.peek().is_none() {
                return Err(Error::new(
                    name,
                    format!("{register} is no register of the type"),
                ));
            }
            for element in elements {
                let held = reached.iter().position(|words| {
                    words.owned.contains(&element.offset)
                        || words.triggers.contains_key(&element.offset)
                });
                let Some(held) = held else {
                    return Err(Error::new(
                        name,
                        format!("no division holds {}", element.name),
                    ));
                };
                if holder.replace(held).is_some_and(|first| first != held) {
                    return Err(Error::new(name, "its words are held by several divisions"));
                }
            }
        }
        let holder = holder.ok_or_else(|| Error::new(name, "it names no register"))?;
        holders.insert(name.to_owned(), holder);
        Ok(())
    };
    for sequence in &forms.sequences {
        begin(&sequence.name, &sequence.sources)?;
        let registers = sequence
            .steps
            .iter()
            .map(|step| step.register.as_str())
            .collect::<Vec<_>>();
        place(&sequence.name, &registers)?;
    }
    for snapshot in &forms.snapshots {
        begin(&snapshot.name, &snapshot.sources)?;
        place(&snapshot.name, &[&snapshot.status, &snapshot.clear])?;
    }
    for image in images {
        begin(&image.name, &image.sources)?;
        place(&image.name, &[&image.register])?;
    }
    for write in &forms.zero_based_field_writes {
        begin(&write.name, &write.sources)?;
        cite(&write.name, &write.whole_word_bits.sources)?;
        let registers = write
            .fields
            .iter()
            .map(|field| {
                field
                    .rsplit_once('.')
                    .map_or(field.as_str(), |(register, _)| register)
            })
            .collect::<Vec<_>>();
        place(&write.name, &registers)?;
    }
    for narrowing in &forms.narrowings {
        begin(&narrowing.name, &narrowing.sources)?;
    }
    Ok(holders)
}

/// Each record word is a 32-bit register that some division holds, named once and with its reason,
/// whose read has no side effect and whose every field has a value to observe.
fn record_words(
    block: &BlockType,
    records: &[RecordWord],
    reached: &[Reached],
    cite: &impl Fn(&str, &[String]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    for record in records {
        let entity = record.register.as_str();
        let refused = |reason: &str| Err(Error::new(entity, reason));
        if !names.insert(entity) {
            return refused("the record word is named twice");
        }
        if record.reason.trim().is_empty() {
            return refused("a record word names its reason");
        }
        cite(entity, &record.sources)?;
        let Some(register) = block.templates.get(entity) else {
            return refused("it is no register of the type");
        };
        let held = block
            .elements
            .iter()
            .filter(|element| element.key == entity)
            .all(|element| {
                reached
                    .iter()
                    .any(|words| words.owned.contains(&element.offset))
            });
        if !held {
            return refused("no division reads the record word");
        }
        if register.read_side_effect.is_some() || register.fifo.is_some() {
            return refused("a record word reads without a side effect");
        }
        if register.fields.is_empty()
            || !register.fields.iter().all(|field| field.class.observable())
        {
            return refused("a record word has a value to observe in every field");
        }
    }
    Ok(())
}

/// The trait of what the type asks of its instance.
fn render_outputs(output: &mut String, unit: &Unit) {
    line(
        output,
        format_args!(
            "/// What `{}` asks of its instance: the interrupt source each of its\n\
             /// outputs is bound to. An instance that binds none of them serves no\n\
             /// division of an interrupt handler.\n\
             pub trait Outputs: oer_portable_machine_mmio::Instance {{",
            unit.name()
        ),
    );
    for bound in unit.outputs() {
        line(
            output,
            format_args!("/// The source of the output `{}`.", bound.name),
        );
        if let Some(description) = &bound.description {
            output.push_str("///\n");
            push_doc(output, &clean(description), "");
        }
        line(
            output,
            format_args!(
                "///\n/// SOURCE: {}.\nconst {}: oer_portable_machine_mmio::SourceNumber;",
                bound.sources.join(", "),
                bound.name
            ),
        );
    }
    output.push_str("}\n\n");
}

/// A type for each reset, clock, power and condition the type asks its instance for: the role by which the chip says whose line
/// holds the instance (`oer_portable_machine_mmio::Resets`), and which value shows its clock running,
/// its power on or its condition there (`oer_portable_machine_mmio::StandsOn`).
fn render_roles(output: &mut String, unit: &Unit) {
    let inputs = unit.inputs();
    let name = unit.name();
    for (module, kind, roles, doc) in [
        (
            "resets",
            "reset",
            &inputs.resets,
            format!(
                "/// The resets `{name}` asks its instance for, a type each: an operation of the\n\
                 /// block that pulses one takes the line of its own instance\n\
                 /// (`oer_portable_machine_mmio::ResetBy`)."
            ),
        ),
        (
            "clocks",
            "clock",
            &inputs.clocks,
            format!(
                "/// The clocks `{name}` asks its instance for, a type each: the clock's owner gives a\n\
                 /// value as long as it runs, and says of which instance it is the proof\n\
                 /// (`oer_portable_machine_mmio::StandsOn`)."
            ),
        ),
        (
            "powers",
            "power",
            &inputs.powers,
            format!(
                "/// The powers of its memories `{name}` asks its instance for, a type each: the switch's\n\
                 /// owner gives a value as long as it is on, and says of which instance it is the proof\n\
                 /// (`oer_portable_machine_mmio::StandsOn`)."
            ),
        ),
        (
            "conditions",
            "condition",
            &inputs.conditions,
            format!(
                "/// What the registers of `{name}` stand on that no one bit switches, a type each: whoever\n\
                 /// sets it up gives a value as long as it is there, and says of which instance it is the\n\
                 /// proof (`oer_portable_machine_mmio::StandsOn`)."
            ),
        ),
    ] {
        if roles.is_empty() {
            continue;
        }
        line(output, format_args!("{doc}\npub mod {module} {{"));
        for role in roles {
            line(
                output,
                format_args!(
                    "/// The {kind} `{role}`.\n///\n/// SOURCE: {}.\npub enum {} {{}}",
                    inputs.sources.join(", "),
                    names::camel(role)
                ),
            );
        }
        output.push_str("}\n\n");
    }
}

/// Take the named registers and trigger fields out of `left`: each named
/// word is a register of the type nobody took before.
fn take(
    block: &BlockType,
    left: &mut BTreeMap<Offset, Left>,
    entity: &str,
    registers: &[String],
    triggers: &[TriggerFields],
) -> Result<Reached, Error> {
    if registers.is_empty() && triggers.is_empty() {
        return Err(Error::new(entity, "it names no word"));
    }
    let mut reached = Reached::default();
    for name in registers {
        let mut elements = block
            .elements
            .iter()
            .filter(|element| element.key == *name || element.name == *name)
            .peekable();
        if elements.peek().is_none() {
            return Err(Error::new(
                entity,
                format!("{name} is no register of the type"),
            ));
        }
        for element in elements {
            match left.remove(&element.offset) {
                Some(Left::Word) => {
                    reached.owned.insert(element.offset);
                    if bytes(element.width) == 1 {
                        reached.bytes.insert(element.offset);
                    }
                }
                Some(Left::Fields(_)) | None => {
                    return Err(Error::new(
                        entity,
                        format!("{} is named twice", element.name),
                    ));
                }
            }
        }
    }
    for split in triggers {
        let name = &split.register;
        let register = block
            .elements
            .iter()
            .find(|element| element.name == *name)
            .and_then(|element| Some((element.offset, block.templates.get(&element.key)?)));
        let Some((offset, register)) = register else {
            return Err(Error::new(
                entity,
                format!("{name} is no register of the type"),
            ));
        };
        let strobes = register.fields.iter().all(|field| {
            field.class == FieldClass::WriteTrigger
                && parse_bits(&field.bits).is_ok_and(|(_, width)| width == ONE_BIT)
        });
        if !strobes || register.fields.is_empty() {
            return Err(Error::new(
                entity,
                format!("{name} is no word of one-bit write triggers, which alone is split"),
            ));
        }
        if split.fields.is_empty() {
            return Err(Error::new(entity, format!("it names no field of {name}")));
        }
        let Some(rest) = left.get_mut(&offset) else {
            return Err(Error::new(entity, format!("{name} is named twice")));
        };
        if matches!(rest, Left::Word) {
            *rest = Left::Fields(
                register
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .collect(),
            );
        }
        let Left::Fields(rest) = rest else {
            continue;
        };
        for field in &split.fields {
            if !register.fields.iter().any(|known| known.name == *field) {
                return Err(Error::new(entity, format!("{name} has no field {field}")));
            }
            if !rest.remove(field) {
                return Err(Error::new(entity, format!("{name}.{field} is named twice")));
            }
        }
        reached
            .triggers
            .entry(offset)
            .or_default()
            .extend(split.fields.iter().cloned());
    }
    Ok(reached)
}

/// Give each division the bytes that it observes: whole registers of a shared division, whose holders all store them,
/// so that one more who reads them takes nothing from anybody.
fn observe(
    block: &BlockType,
    divisions: &[DivisionEntry],
    reached: &mut [Reached],
) -> Result<(), Error> {
    for (position, division) in divisions.iter().enumerate() {
        for name in &division.observes {
            let fail = |why: &str| {
                let entity = format!("{}.{}", block.name(), division.name);
                Error::new(&entity, format!("{name} {why}"))
            };
            let observed = block
                .elements
                .iter()
                .filter(|element| element.key == *name)
                .map(|element| element.offset)
                .collect::<BTreeSet<_>>();
            if observed.is_empty() {
                return Err(fail("is no register of the type"));
            }
            let shared = divisions.iter().zip(reached.iter()).any(|(holder, words)| {
                holder.shared
                    && observed.is_subset(&words.owned)
                    && observed.is_subset(&words.bytes)
            });
            if !shared || division.shared {
                return Err(fail(
                    "is observed, which is for the bytes of a shared division, by one that is not",
                ));
            }
            if let Some(words) = reached.get_mut(position) {
                words.observed_shared.extend(observed);
            }
        }
    }
    Ok(())
}

/// The words of a shared division: whole ones, each a register every context
/// may reach at once. Where its owner is copied, each word it writes only
/// clears interrupts: a copy's other store would change what another holder
/// relies on.
fn check_shared(block: &BlockType, entity: &str, words: &Reached, copy: bool) -> Result<(), Error> {
    if !words.triggers.is_empty() {
        return Err(Error::new(
            entity,
            "a shared division holds whole words and splits none",
        ));
    }
    for element in &block.elements {
        let command = block
            .file
            .commands
            .iter()
            .any(|command| command.register == element.key);
        if words.owned.contains(&element.offset)
            && (command
                || !block
                    .templates
                    .get(&element.key)
                    .is_some_and(Register::shares))
        {
            return Err(Error::new(
                entity,
                format!(
                    "{} is no side-effect-free read, strobe, clear by ones or one field stored whole, so no \
                     shared division holds it",
                    element.name
                ),
            ));
        }
        let written = block
            .templates
            .get(&element.key)
            .is_some_and(|register| register.fields.iter().any(|field| field.class.written()));
        if copy && written && words.owned.contains(&element.offset) && !block.clears(&element.key) {
            return Err(Error::new(
                entity,
                format!(
                    "{} is no clear word of an interrupt pair and holds other fields than \
                     write-one-to-clear ones, so no copied division writes it",
                    element.name
                ),
            ));
        }
    }
    Ok(())
}

/// The divisions that split a word of triggers with another: one block
/// divides into them. A unit has one such set.
fn join(name: &str, reached: &[Reached]) -> Result<Vec<usize>, Error> {
    let splits = |position: usize| {
        reached.get(position).is_some_and(|words| {
            words.triggers.keys().any(|offset| {
                reached
                    .iter()
                    .enumerate()
                    .any(|(other, words)| other != position && words.triggers.contains_key(offset))
            })
        })
    };
    let joined = (0..reached.len())
        .filter(|position| splits(*position))
        .collect::<Vec<_>>();
    // The set is one when its members reach each other by the words they
    // split.
    let mut words = BTreeSet::new();
    let mut found = BTreeSet::new();
    if let Some(first) = joined.first() {
        found.insert(*first);
    }
    while let Some(next) = joined.iter().copied().find(|position| {
        reached.get(*position).is_some_and(|reached| {
            if found.contains(position) {
                reached
                    .triggers
                    .keys()
                    .any(|offset| !words.contains(offset))
            } else {
                reached.triggers.keys().any(|offset| words.contains(offset))
            }
        })
    }) {
        found.insert(next);
        if let Some(reached) = reached.get(next) {
            words.extend(reached.triggers.keys().copied());
        }
    }
    if found.len() != joined.len() {
        return Err(Error::new(
            name,
            "two sets of divisions split two words; one block divides into one set",
        ));
    }
    if joined.len() > PARTS {
        return Err(Error::new(
            name,
            format!(
                "{} divisions split each other's words; one block divides into at most {PARTS}",
                joined.len()
            ),
        ));
    }
    Ok(joined)
}

/// A unit's block crate's recipe: the unit at `directory` read from the
/// host's file system, its module written to `out/registers.rs`; the directory
/// of its facts, for the recipe to track.
///
/// # Errors
///
/// The unit does not load or render, or the module is not written.
pub fn render_into(directory: &Path, out: &Path) -> Result<[PathBuf; 1], Error> {
    let unit = Unit::load(&oer_host_os_files::Host, directory)?;
    let path = out.join("registers.rs");
    std::fs::write(&path, unit.render()?)
        .map_err(|error| Error::new(&path.display().to_string(), error))?;
    Ok([directory.join("facts")])
}
