//! One block type: its register templates, the accessors each field's class
//! gives, the register modules of the type module and the accessor methods
//! of an owner that reaches a template's words.

use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::{Index, Length};
use std::collections::{BTreeMap, BTreeSet};

use super::{
    BlockType, Definitions, Dictionary, Field, FieldClass, FlagSet, Integer, ONE_BIT, Register,
    bits, parse_bits,
    source::{Arithmetic, DMA_REGION, StoredWhole, VendorNarrowing},
};
use crate::{
    Error,
    bits::ones,
    line,
    names::{self, push_doc},
    text,
};

/// The width of a whole word.
const WORD: Length<32> = Length::constant::<32>();

/// What a bit of a command register is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Started by writing one; the hardware clears it when done.
    Command,
    /// Written with each start, by the start's argument.
    Qualifier,
    /// A self-clearing bit no start sets: read, zero in every start.
    Held,
}

/// The named values of a field.
pub struct Values {
    pub name: String,
    pub variants: Vec<(String, u32, Option<String>)>,
    /// Every value of the field's width is named.
    pub complete: bool,
    /// The values are a dictionary of the type's, shared by its fields:
    /// the enum is the type module's, not the field's.
    pub shared: bool,
    /// The dictionary is the chip's: the enum is the root's `dictionaries`.
    pub chip: bool,
}

/// The type a field's writer takes.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Setter {
    /// `bool`, `u8`, `u16`, `u32` or `oer_portable_values_bounded::bits::U32<WIDTH>`.
    Native,
    /// The field's value enumeration: its only writable values.
    Enum,
    /// The field's bounded type: a write range narrower than its width.
    Range,
    /// A typed address of the field's placement: `oer_portable_memory_dma::DmaRef` of its
    /// target layout, or the window's `DmaWindowAddress`.
    Pointer,
    /// The flag set the field holds.
    Flags,
}

/// A layout range a field carries.
#[derive(Clone, Debug)]
pub struct Carried {
    /// The accessors' stem after the field's: the range's name.
    pub stem: String,
    /// The range's Rust type, by its name in `module`.
    pub ty: String,
    /// The module of the layouts as a register's module sees it.
    pub module: &'static str,
    /// The bits the range's fields reach, unshifted.
    pub reach: u32,
    /// The range's word type: narrower than the register's `u32`, its value
    /// is widened before it is cut and narrowed when it is read.
    pub word: &'static str,
}

/// Which memory the addresses of a type lie in.
#[derive(Clone, Copy)]
pub enum Addressed<'r> {
    /// A chip's: the RAM regions its pointers name, which give a pointer's
    /// high field its prefix.
    Chip(&'r [Region<'r>]),
    /// Its instance's (`Addresses` of `oer-portable-machine-mmio`).
    Instance,
}

/// The one value of a high field: the high bits of its pointers' memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prefix {
    /// A chip's region's.
    Fixed(u32),
    /// The instance's memory's.
    Instance,
}

impl Prefix {
    /// Its value, where the type knows it.
    const fn known(self) -> Option<u32> {
        match self {
            Self::Fixed(prefix) => Some(prefix),
            Self::Instance => None,
        }
    }
}

/// What the hardware reads in an address field (`pointer` facts): the
/// layout it points to, the member offset and the encoding.
pub struct PointerPlan {
    /// The memory it names is its instance's.
    pub of_instance: bool,
    /// The target layout's Rust type, if the pointer has one.
    pub target: Option<String>,
    pub member_offset: u32,
    pub shift: Index<32>,
}

/// What a read-modify-write or a command start writes into a field it does
/// not set itself.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Replay {
    /// The value read: writing it back changes nothing.
    Keep,
    /// Zero: no action (a trigger, a write-one-to-clear or set-only lane).
    Zero,
    /// Neither is safe: the write lane is unreadable, the hardware also
    /// writes it, or its class is unknown.
    Refuse,
}

pub struct FieldPlan<'m> {
    pub field: &'m Field,
    /// The snake-case stem: the model's name without the block prefix.
    pub stem: String,
    indexed_stem: Option<String>,
    pub low: Index<32>,
    pub width: Length<32>,
    pub class: FieldClass,
    pub role: Option<Role>,
    /// The hardware reads the field as an address: a typed setter.
    pub pointer: Option<PointerPlan>,
    /// The field supplies the fixed high bits of a pointer's address: its
    /// one value is the placement's prefix.
    pub prefix: Option<Prefix>,
    /// A doorbell: set by its trigger alone, written back as read.
    pub doorbell: bool,
    /// The one permitted value is zero: zero in every write, no accessor.
    pub zero: bool,
    pub values: Option<Values>,
    /// A write range narrower than the field's width.
    pub range: Option<(u32, u32)>,
    pub setter: Setter,
    /// The layout ranges the field carries.
    pub carries: Vec<Carried>,
    /// The policy's vendor narrowings of the field, each a setter of its
    /// own on the writer.
    pub narrowings: Vec<&'m VendorNarrowing>,
}

impl FieldPlan<'_> {
    pub fn mask(&self) -> u32 {
        self.ones().wrapping_shl(self.low.to_u32())
    }

    fn ones(&self) -> u32 {
        ones(bits(self.width))
    }

    fn family_stem(&self) -> String {
        self.indexed_stem
            .clone()
            .unwrap_or_else(|| self.stem.clone())
    }
    fn family_first(&self) -> bool {
        self.field.family.as_ref().is_none_or(|f| f.index == 0)
    }

    /// The values whose type its register's module has: no dictionary's, and a family's once, with its
    /// first lane.
    fn own_values(&self) -> Option<&Values> {
        let values = self.values.as_ref().filter(|values| !values.shared);
        values.filter(|_| self.family_first())
    }

    pub fn method(&self) -> String {
        names::ident(&self.family_stem())
    }

    /// A reader returns the field.
    pub fn getter(&self) -> bool {
        self.class.readable() && !self.zero
    }

    /// A writer of the whole register (`W`) sets the field.
    pub fn setter(&self) -> bool {
        matches!(self.class, FieldClass::Plain | FieldClass::WriteOnly)
            && !self.zero
            && self.role.is_none()
            && self.prefix.is_none()
    }

    /// A data port's whole-word store sets the field: a `plain` or
    /// `write-only` field, or the `hardware-written` field the hardware also
    /// fills, which no other writer sets.
    pub fn port_setter(&self) -> bool {
        matches!(
            self.class,
            FieldClass::Plain | FieldClass::WriteOnly | FieldClass::HardwareWritten
        ) && !self.zero
            && self.role.is_none()
            && self.prefix.is_none()
    }

    /// Zero is a value a write may give the field: no write range above
    /// it, no value list without it, and no address it would forge.
    pub fn zero_admitted(&self) -> bool {
        self.pointer.is_none()
            && self.prefix.is_none_or(|prefix| prefix.known() == Some(0))
            && self.range.is_none_or(|(min, _)| min == 0)
            && !(self.field.write_values_only
                && self
                    .values
                    .as_ref()
                    .is_some_and(|values| values.variants.iter().all(|(_, value, _)| *value != 0)))
    }

    /// What a write of the word that does not set this field gives it.
    pub fn replay(&self) -> Replay {
        match self.class {
            FieldClass::Plain | FieldClass::ReadOnly | FieldClass::DebugOnly => Replay::Keep,
            FieldClass::SelfClearing if self.doorbell => Replay::Keep,
            FieldClass::WriteTrigger | FieldClass::WriteOneToClear | FieldClass::SetOnly
                if self.zero_admitted() =>
            {
                Replay::Zero
            }
            _ => Replay::Refuse,
        }
    }

    pub fn native(&self) -> String {
        match bits(self.width) {
            1 => "bool".to_owned(),
            8 => "u8".to_owned(),
            16 => "u16".to_owned(),
            32 => "u32".to_owned(),
            width => format!("oer_portable_values_bounded::bits::U32<{width}>"),
        }
    }

    fn native_bits(&self, var: &str) -> String {
        match bits(self.width) {
            32 => var.to_owned(),
            1 | 8 | 16 => format!("u32::from({var})"),
            _ => format!("{var}.get()"),
        }
    }

    /// The parameter type a writer takes, as seen from the type module
    /// (`module` is the register module's name) or from the register module.
    pub fn write_type(&self, module: Option<&str>) -> String {
        let qualify = |name: &str| match module {
            Some(module) => format!("{module}::{name}"),
            None => name.to_owned(),
        };
        // A unit's registers lie beside its layouts, a chip's one module below.
        let of_instance = self
            .pointer
            .as_ref()
            .is_some_and(|pointer| pointer.of_instance);
        let layouts = match (of_instance, module) {
            (true, Some(_)) => "layouts",
            (true, None) | (false, Some(_)) => "super::layouts",
            (false, None) => "super::super::layouts",
        };
        match (self.setter, &self.values, &self.pointer) {
            (Setter::Pointer, _, Some(pointer)) => match &pointer.target {
                Some(target) if pointer.of_instance => {
                    format!("oer_portable_memory_dma::DmaRef<{layouts}::{target}<M>>")
                }
                None if pointer.of_instance => {
                    "oer_portable_memory_dma::DmaWindowAddress<M>".to_owned()
                }
                Some(target) => format!("oer_portable_memory_dma::DmaRef<{layouts}::{target}>"),
                None => format!("{layouts}::DmaWindowAddress"),
            },
            (Setter::Enum, Some(_), _) => self.value_type(module),
            (Setter::Flags, ..) => self.flags_type(module),
            (Setter::Range, ..) => qualify(&self.range_name()),
            _ => self.native(),
        }
    }

    /// The field's value enum, as seen from the type module (`module` is the
    /// register module's name) or from the register module: a dictionary
    /// of the type's lives in the type module's `dictionaries`.
    pub fn value_type(&self, module: Option<&str>) -> String {
        let Some(values) = &self.values else {
            return self.native();
        };
        match (values.shared, module) {
            (true, Some(_)) if values.chip => format!("super::dictionaries::{}", values.name),
            (true, None) if values.chip => format!("super::super::dictionaries::{}", values.name),
            (true, Some(_)) => format!("dictionaries::{}", values.name),
            (true, None) => format!("super::dictionaries::{}", values.name),
            (false, Some(module)) => format!("{module}::{}", values.name),
            (false, None) => values.name.clone(),
        }
    }

    /// The flag set the field holds, the type's or the chip's, as seen from the type module
    /// or from the register module.
    pub fn flags_type(&self, module: Option<&str>) -> String {
        let name = self
            .field
            .flags
            .as_ref()
            .map(|flags| names::camel(&flags.name))
            .unwrap_or_default();
        match module {
            Some(_) if self.field.chip_flags => format!("super::dictionaries::{name}"),
            None if self.field.chip_flags => format!("super::super::dictionaries::{name}"),
            Some(_) => format!("dictionaries::{name}"),
            None => format!("super::dictionaries::{name}"),
        }
    }

    /// The field's bits of the writer's argument `var`, unshifted.
    pub fn write_bits_of(&self, var: &str) -> String {
        match (self.setter, &self.pointer) {
            (Setter::Pointer, Some(_)) => format!("{}.get()", self.number_of(var)),
            (Setter::Enum, _) => format!("{var}.bits().get()"),
            (Setter::Flags, _) => format!("{var}.field_bits()"),
            (Setter::Range, _) => format!("{var}.get()"),
            _ => self.native_bits(var),
        }
    }

    /// The writer's argument `var` as the number of the field's width:
    /// its typed value, or its raw bits cut to the width by geometry.
    fn number_of(&self, var: &str) -> String {
        let width = bits(self.width);
        let cut = |raw: String| format!("{BITS}U32::<{width}>::field::<0>({raw})");
        match (self.setter, &self.pointer) {
            (Setter::Pointer, Some(pointer)) => format!(
                "{BITS}U32::<{width}>::field::<{}>({})",
                pointer.shift.to_u32(),
                Self::address_of(pointer, var)
            ),
            (Setter::Enum, _) => format!("{var}.bits()"),
            (Setter::Flags, _) => cut(format!("{var}.field_bits()")),
            (Setter::Range, _) => cut(format!("{var}.get()")),
            _ => match width {
                1 => cut(format!("u32::from({var})")),
                8 | 16 => format!("{BITS}U32::<{width}>::from({var})"),
                _ => var.to_owned(),
            },
        }
    }

    /// The address the pointer argument `var` names, its member offset
    /// added: the word the field's bits are cut from.
    fn address_of(pointer: &PointerPlan, var: &str) -> String {
        let address = match pointer.target {
            Some(_) => format!("{var}.address().get()"),
            None => format!("{var}.get()"),
        };
        if pointer.member_offset == 0 {
            address
        } else {
            format!("{address}.wrapping_add(0x{:x})", pointer.member_offset)
        }
    }

    /// `word` with the writer's argument `var` placed in the field, every
    /// other bit kept.
    pub fn placed_of(&self, var: &str, word: &str) -> String {
        if bits(self.width) == 32 {
            return self.positioned_of(var);
        }
        format!(
            "{}.place::<{}>({word})",
            self.number_of(var),
            self.low.to_u32()
        )
    }

    /// The writer's `value` in its register position.
    pub fn positioned(&self) -> String {
        self.positioned_of("value")
    }

    /// The writer's argument `var` in its register position, every other
    /// bit zero.
    pub fn positioned_of(&self, var: &str) -> String {
        // A field of the whole word is the word: its raw value, no cut.
        if bits(self.width) == 32 {
            return match (self.setter, &self.pointer) {
                (Setter::Pointer, Some(pointer)) if pointer.shift.get() == 0 => {
                    Self::address_of(pointer, var)
                }
                (Setter::Enum, _) => format!("{var}.bits().get()"),
                (Setter::Flags, _) => format!("{var}.field_bits()"),
                (Setter::Range, _) => format!("{var}.get()"),
                (Setter::Pointer, _) => format!("{}.get()", self.number_of(var)),
                _ => var.to_owned(),
            };
        }
        format!("{}.place::<{}>(0)", self.number_of(var), self.low.to_u32())
    }

    fn range_name(&self) -> String {
        format!("{}Range", names::camel(&self.stem))
    }

    /// The field's value in `bits`, the register image, as its reader type:
    /// cut by its start and width into the number of its width.
    pub fn read_expression(&self, bits: &str) -> String {
        if self.width == ONE_BIT {
            return format!(
                "oer_portable_values_bounded::bits::U32::<1>::field::<{}>({bits}).get() != 0",
                self.low.to_u32()
            );
        }
        match super::bits(self.width) {
            32 => bits.to_owned(),
            8 => format!(
                "{BITS}U8::<8>::field_u32::<{}>({bits}).get()",
                self.low.to_u32()
            ),
            16 => format!(
                "{BITS}U16::<16>::field_u32::<{}>({bits}).get()",
                self.low.to_u32()
            ),
            _ => format!(
                "oer_portable_values_bounded::bits::U32::<{}>::field::<{}>({bits})",
                super::bits(self.width),
                self.low.to_u32()
            ),
        }
    }
}

/// One element of a template: a register, a `dim` element or a group
/// element's register.
pub struct Elem {
    /// The model's element name below the instance (`CH4_EVENT`, `T1.CONFIG`).
    pub name: String,
    /// The snake-case stem of a per-element accessor.
    pub stem: String,
    /// From the block's base.
    pub offset: Offset,
}

/// One register template of a type and the accessors its fields' classes
/// give.
pub struct Template<'m> {
    pub key: String,
    /// The register module's snake-case stem.
    pub stem: String,
    pub register: &'m Register,
    pub width: Length<32>,
    pub elements: Vec<Elem>,
    /// `(offset, stride, count)` when the elements are one evenly spaced
    /// array, indexed by `oer_portable_values_bounded::Index<count>`.
    pub array: Option<(Offset, Offset, u64)>,
    pub fields: Vec<FieldPlan<'m>>,
    pub fifo: bool,
    pub port: bool,
    pub command: bool,
    pub reserved: u32,
    /// The reset value of the reserved bits: a write from zero stores it.
    pub reserved_reset: u32,
    /// The policy names it a record word: its read value gives the word.
    pub record: bool,
}

impl Template<'_> {
    pub fn module(&self) -> String {
        names::ident(&self.stem)
    }

    pub fn templated(&self) -> bool {
        self.key.contains("%s")
    }

    fn has(&self, class: FieldClass) -> bool {
        self.fields.iter().any(|field| field.class == class)
    }

    fn mask_of(&self, keep: impl Fn(&FieldPlan<'_>) -> bool) -> u32 {
        self.fields
            .iter()
            .filter(|field| keep(field))
            .fold(0, |mask, field| mask | field.mask())
    }

    pub fn declared(&self) -> u32 {
        self.mask_of(|_| true)
    }

    /// The fields a whole store gives a value: every one but those that are
    /// only read, which it keeps as read.
    pub fn stored(&self) -> u32 {
        self.mask_of(|field| field.class != FieldClass::ReadOnly)
    }

    pub fn triggers(&self) -> u32 {
        self.mask_of(|field| field.class == FieldClass::WriteTrigger)
    }

    fn commands(&self) -> u32 {
        self.mask_of(|field| field.role == Some(Role::Command))
    }

    fn busy(&self) -> u32 {
        self.mask_of(|field| field.role.is_some())
    }

    fn zeros(&self) -> u32 {
        self.mask_of(|field| field.zero)
    }

    /// The bits every write but a field's own writes zero to: triggers,
    /// command bits and zero-only fields.
    pub fn write_zero(&self) -> u32 {
        self.triggers() | self.busy() | self.zeros()
    }

    /// A read changes nothing and the register has an API at all.
    pub fn api(&self) -> bool {
        self.register.read_side_effect.is_none() && !self.has(FieldClass::ReadClears)
    }

    /// A read has a value and changes nothing.
    pub fn readable(&self) -> bool {
        self.api() && !self.fifo && self.fields.iter().any(FieldPlan::getter)
    }

    /// Only write-one-to-clear fields: sampled and acknowledged.
    pub fn w1c(&self) -> bool {
        !self.fields.is_empty()
            && self
                .fields
                .iter()
                .all(|field| field.class == FieldClass::WriteOneToClear)
    }

    /// Writing back what was read replays nothing: no command, port,
    /// unreadable write lane or bit the hardware sets or clears but a
    /// doorbell, which the vendor writes back as read.
    pub fn modifiable(&self) -> bool {
        self.readable()
            && !self.command
            && !self.port
            && !self.fields.iter().any(|field| {
                matches!(
                    field.class,
                    FieldClass::WriteOnly
                        | FieldClass::WriteOneToClear
                        | FieldClass::SetOnly
                        | FieldClass::HardwareWritten
                        | FieldClass::ReadObserved
                ) || (field.class == FieldClass::SelfClearing && !field.doorbell)
            })
    }

    /// A `W` has something to set: a field's value or a high field's prefix.
    pub fn has_setters(&self) -> bool {
        self.fields
            .iter()
            .any(|field| field.setter() || field.prefix.is_some())
    }

    /// Written from zero through `W`: a register with no readable field, or
    /// a readable one whose write-only lanes no read-modify-write can
    /// replay and whose other fields a write from zero may leave zero
    /// (plain, read-only, trigger and write-one-to-clear ones). A word with
    /// an `unknown` or `debug-only` lane has no writer from zero.
    pub fn written_from_zero(&self) -> bool {
        let unwritable = self
            .fields
            .iter()
            .any(|field| matches!(field.class, FieldClass::Unknown | FieldClass::DebugOnly));
        let lanes = self.fields.iter().all(|field| {
            matches!(
                field.class,
                FieldClass::Plain
                    | FieldClass::WriteOnly
                    | FieldClass::ReadOnly
                    | FieldClass::WriteTrigger
                    | FieldClass::WriteOneToClear
            )
        });
        let write_only = self
            .fields
            .iter()
            .any(|field| field.class == FieldClass::WriteOnly);
        self.api()
            && !self.fifo
            && !self.port
            && !self.command
            && !unwritable
            && self.has_setters()
            && (!self.readable() || (write_only && lanes && !self.modifiable()))
    }

    /// The fields a write from zero takes as arguments: setters whose zero
    /// no write may give them.
    pub fn required(&self) -> Vec<&FieldPlan<'_>> {
        self.fields
            .iter()
            .filter(|field| field.setter() && !field.zero_admitted())
            .collect()
    }

    /// The image a write from zero starts from: the reserved bits at their
    /// reset value and each high field's prefix.
    pub fn zero_image(&self) -> u32 {
        self.fields
            .iter()
            .filter_map(|field| Some(field.prefix?.known()? << field.low.to_u32()))
            .fold(self.reserved_reset, |image, bits| image | bits)
    }

    /// Its writer names the instance's memory: a field takes an address in it,
    /// or its high bits. An address the hardware alone writes is read as its
    /// bits and names no memory.
    pub fn of_instance(&self) -> bool {
        self.fields.iter().any(|field| {
            field.prefix == Some(Prefix::Instance)
                || (field.class != FieldClass::ReadOnly
                    && field
                        .pointer
                        .as_ref()
                        .is_some_and(|pointer| pointer.of_instance))
        })
    }

    /// The write-trigger fields a write may set: not zero-only.
    pub fn settable_triggers(&self) -> impl Iterator<Item = &FieldPlan<'_>> {
        self.fields
            .iter()
            .filter(|field| field.class == FieldClass::WriteTrigger && !field.zero)
    }

    /// A word whose every writable field is a write trigger, at least two of
    /// them settable: one write may set several together (`T`).
    pub fn trigger_set(&self) -> bool {
        self.api()
            && !self.fifo
            && !self.port
            && !self.command
            && self.settable_triggers().count() >= 2
            && self
                .fields
                .iter()
                .all(|field| matches!(field.class, FieldClass::WriteTrigger | FieldClass::ReadOnly))
    }

    /// The bits of the doorbells.
    pub fn doorbells(&self) -> u32 {
        self.mask_of(|field| field.doorbell)
    }

    /// Changed through `W` by a read-modify-write.
    pub fn modified(&self) -> bool {
        self.modifiable() && self.has_setters()
    }

    /// A readable mixed word's trigger may keep ordinary fields and zero
    /// every write-one-to-clear/trigger lane without replaying an action.
    fn mixed_trigger(&self) -> bool {
        self.readable()
            && !self.command
            && !self.port
            && self.has(FieldClass::WriteOneToClear)
            && self.replayed().1.is_empty()
    }

    /// Each write-trigger field's explicit trigger: in a register written
    /// from zero, one whose read-modify-write replays nothing, or a mixed
    /// word whose write-one-to-clear lanes can all be zeroed.
    fn triggered(&self) -> bool {
        self.api()
            && !self.fifo
            && !self.port
            && (!self.readable() || self.modifiable() || self.mixed_trigger())
    }

    fn has_w(&self) -> bool {
        self.modified() || self.written_from_zero()
    }

    /// The bits a write that sets none of them gives zero, and the fields
    /// whose value it can neither keep nor zero: a read-modify-write's or a
    /// command start's view of the word.
    pub fn replayed(&self) -> (u32, Vec<&FieldPlan<'_>>) {
        let mut zero = self.write_zero();
        let mut refused = Vec::new();
        for field in &self.fields {
            if field.role.is_some() {
                continue;
            }
            match field.replay() {
                Replay::Keep => {}
                Replay::Zero => zero |= field.mask(),
                Replay::Refuse => refused.push(field),
            }
        }
        (zero, refused)
    }

    /// The narrow (8- or 16-bit) word an owner cannot reach yet.
    pub fn narrow(&self) -> bool {
        bits(self.width) != 32
    }
}

/// One block type of the chip and its register templates.
pub struct TypePlan<'m> {
    pub name: &'m str,
    pub module: String,
    pub block: &'m BlockType,
    pub templates: Vec<Template<'m>>,
}

impl<'m> TypePlan<'m> {
    /// Plan the type `block`; `addressed` is the memory its pointers' addresses
    /// lie in, and `ranges` the layouts'
    /// ranges its fields carry, by the name a field gives them.
    ///
    /// # Errors
    ///
    /// A region or a range a field names and `addressed` or `ranges` lacks, a name
    /// the render cannot give, or a register of the instance's memory that is
    /// changed otherwise than through its `W`.
    pub fn new(
        block: &'m BlockType,
        addressed: Addressed<'_>,
        ranges: &BTreeMap<String, Carried>,
        narrowings: &[(&str, &str, &'m VendorNarrowing)],
    ) -> Result<Self, Error> {
        let name = block.name();
        let prefix = name_prefix(block);
        // The fixed value of each high field: its pointers' placement
        // prefix (the model's loader checked they agree).
        let mut prefixes = BTreeMap::new();
        for (key, register) in &block.templates {
            for field in &register.fields {
                let Some(pointer) = &field.pointer else {
                    continue;
                };
                let Some(high) = &pointer.encoding.high_field else {
                    continue;
                };
                let Addressed::Chip(regions) = addressed else {
                    prefixes.insert(high.clone(), Prefix::Instance);
                    continue;
                };
                let region = regions
                    .iter()
                    .find(|region| region.name == pointer.placement)
                    .ok_or_else(|| {
                        Error::new(
                            &format!("{name}.{key}.{}", field.name),
                            "its placement is no RAM region of the root",
                        )
                    })?;
                let value = u32::try_from(region.base >> bits(pointer.encoding.width))
                    .map_err(|_| Error::new(high, "its prefix exceeds 32 bits"))?;
                prefixes.insert(high.clone(), Prefix::Fixed(value));
            }
        }
        let mut commands = BTreeMap::new();
        for command in &block.file.commands {
            for (fields, role) in [
                (&command.commands, Role::Command),
                (&command.qualifiers, Role::Qualifier),
                (&command.held, Role::Held),
            ] {
                for field in fields {
                    commands.insert((command.register.as_str(), field.as_str()), role);
                }
            }
        }
        // A template whose stem without `%s` is a single register's keeps
        // its index place as `_n`: `STATUS%s` beside `STATUS` is `status_n`.
        let singles = block
            .templates
            .keys()
            .filter(|key| !key.contains("%s"))
            .map(|key| key_stem(key, &prefix))
            .collect::<BTreeSet<_>>();
        let mut templates = Vec::new();
        for (key, register) in &block.templates {
            let entity = format!("{name}.{key}");
            let mut stem = key_stem(key, &prefix);
            if key.contains("%s") && singles.contains(&stem) {
                stem = key_stem(&key.replace("%s", "_N"), &prefix);
            }
            if !names::valid(&stem) {
                return Err(Error::new(
                    &entity,
                    format!("its name stem {stem:?} is no identifier"),
                ));
            }
            let mut elements = block
                .elements
                .iter()
                .filter(|element| element.key == *key)
                .map(|element| Elem {
                    name: element.name.clone(),
                    stem: key_stem(&element.name, &prefix),
                    offset: element.offset,
                })
                .collect::<Vec<_>>();
            elements.sort_by_key(|element| element.offset);
            let width = block
                .elements
                .iter()
                .find(|element| element.key == *key)
                .map_or(WORD, |element| element.width);
            let array = if let Some(dim) = register.dim
                && !key.contains('.')
            {
                // The type file's numbers, one step inside.
                Some((
                    Offset::new(register.offset),
                    Offset::new(dim.stride),
                    u64::from(dim.count),
                ))
            } else if key.contains("%s") {
                arithmetic(&elements)
            } else {
                None
            };
            let mut fields = Vec::new();
            for field in &register.fields {
                let mut plan = field_plan(
                    &entity,
                    field,
                    &prefix,
                    commands.get(&(key.as_str(), field.name.as_str())).copied(),
                    addressed,
                )?;
                plan.prefix = prefixes.get(&format!("{key}.{}", field.name)).copied();
                plan.narrowings = narrowings
                    .iter()
                    .filter(|(register, name, _)| *register == key.as_str() && *name == field.name)
                    .map(|(_, _, narrowing)| *narrowing)
                    .collect();
                if !plan.narrowings.is_empty()
                    && (!plan.setter()
                        || plan.setter != Setter::Native
                        || plan.field.family.is_some())
                {
                    return Err(Error::new(
                        &format!("{entity}.{}", field.name),
                        "a vendor narrowing is on a field written by its own native setter",
                    ));
                }
                if plan.prefix.is_some() && (field.window.is_some() || !plan.narrowings.is_empty())
                {
                    return Err(Error::new(
                        &format!("{entity}.{}", field.name),
                        "a window or a vendor narrowing is on a field written by its own native setter",
                    ));
                }
                plan.carries = field
                    .carries
                    .iter()
                    .map(|range| {
                        ranges.get(range).cloned().ok_or_else(|| {
                            Error::new(
                                &format!("{entity}.{}", field.name),
                                format!("it carries {range}, a range no layout given holds"),
                            )
                        })
                    })
                    .collect::<Result<_, _>>()?;
                plan.doorbell = block
                    .file
                    .doorbells
                    .iter()
                    .any(|doorbell| doorbell.register == *key && doorbell.field == field.name);
                fields.push(plan);
            }
            let reserved = register
                .reserved
                .as_ref()
                .map_or(0, |reserved| reserved.mask);
            let reserved_reset = register.reset.map_or(0, |reset| {
                reset.value & reset.mask.unwrap_or(u32::MAX) & reserved
            });
            let template = Template {
                key: key.clone(),
                stem,
                register,
                width,
                elements,
                array,
                fields,
                fifo: register.fifo.is_some(),
                port: register.data_port.is_some(),
                command: block
                    .file
                    .commands
                    .iter()
                    .any(|command| command.register == *key),
                reserved,
                reserved_reset,
                record: false,
            };
            if template.of_instance() && (!template.modified() || register.stored_whole.is_some()) {
                return Err(Error::new(
                    &entity,
                    "a register that holds an address of its instance's memory is read, changed and written back alone",
                ));
            }
            // Its store names every field, so each must take a value.
            if template.register.store_without_read.is_some()
                && let Some(field) = template.fields.iter().find(|field| !field.setter())
            {
                return Err(Error::new(
                    &format!("{entity}.{}", field.field.name),
                    "a store without a read gives every field its value, and this one's is fixed",
                ));
            }
            templates.push(template);
        }
        templates.sort_by_key(|template| {
            (
                template
                    .elements
                    .first()
                    .map_or(Offset::new(u32::MAX), |element| element.offset),
                template.key.clone(),
            )
        });
        for (key, field, narrowing) in narrowings {
            let matched = templates.iter().any(|template| {
                template.key == *key && template.fields.iter().any(|plan| plan.field.name == *field)
            });
            if !matched {
                return Err(Error::new(
                    &narrowing.name,
                    format!("{key}.{field} is no field of {name}"),
                ));
            }
        }
        let plan = Self {
            name,
            module: names::ident(&names::snake(name)),
            block,
            templates,
        };
        plan.check_names()?;
        Ok(plan)
    }

    /// No two register modules, accessor stems or field methods of one
    /// register collide after the prefix is cut.
    fn check_names(&self) -> Result<(), Error> {
        let mut modules = BTreeMap::new();
        for template in &self.templates {
            if let Some(other) = modules.insert(template.stem.clone(), &template.key) {
                return Err(Error::new(
                    &format!("{}.{}", self.name, template.key),
                    format!("its module `{}` is also {other}'s", template.stem),
                ));
            }
            // Every method a field gives the register's images, by name:
            // getters, `_variant` getters, setters and `retain_` methods.
            let mut methods: BTreeMap<String, &str> = BTreeMap::new();
            for field in template.fields.iter().filter(|field| field.family_first()) {
                let mut names = vec![field.method()];
                if field.values.as_ref().is_some_and(|values| !values.complete) {
                    names.push(format!("{}_variant", field.family_stem()));
                }
                if field.setter() {
                    names.push(format!("set_{}", field.family_stem()));
                }
                if field.prefix.is_some() {
                    names.push(format!("set_{}_prefix", field.stem));
                }
                if field.setter() && field.field.window.is_some() {
                    names.push(format!("set_{}_window", field.stem));
                }
                for narrowing in &field.narrowings {
                    names.push(narrowing.name.clone());
                }
                if template.w1c() {
                    names.push(format!("retain_{}", field.stem));
                }
                for method in names {
                    if let Some(other) = methods.insert(method.clone(), &field.field.name) {
                        return Err(Error::new(
                            &format!("{}.{}.{}", self.name, template.key, field.field.name),
                            format!("its method `{method}` is also {other}'s"),
                        ));
                    }
                }
            }
        }
        // A per-element stem names the element's own accessors; it may not
        // be another template's module stem.
        for template in &self.templates {
            for element in &template.elements {
                if element.stem != template.stem
                    && let Some(other) = modules.get(&element.stem)
                {
                    return Err(Error::new(
                        &format!("{}.{}", self.name, element.name),
                        format!("its accessor stem `{}` is {other}'s module", element.stem),
                    ));
                }
            }
        }
        Ok(())
    }

    /// The template and element at `offset` from the block's base.
    pub fn element(&self, offset: Offset) -> Option<(&Template<'m>, &Elem)> {
        self.templates.iter().find_map(|template| {
            template
                .elements
                .iter()
                .find(|element| element.offset == offset)
                .map(|element| (template, element))
        })
    }
}

/// `CH%s_EVENT` → `ch_event`, `T1.CONFIG` → `t1_config`: each segment of
/// a key or element name without the block prefix, in snake case.
fn key_stem(key: &str, prefix: &str) -> String {
    let joined = key
        .split('.')
        .map(|part| names::strip(part, prefix))
        .collect::<Vec<_>>()
        .join("_");
    names::snake(&joined)
}

fn arithmetic(elements: &[Elem]) -> Option<(Offset, Offset, u64)> {
    let [first, second, ..] = elements else {
        return None;
    };
    let stride = second.offset.checked_sub(first.offset)?;
    let even = elements
        .windows(2)
        .all(|pair| matches!(pair, [a, b] if b.offset.checked_sub(a.offset) == Some(stride)));
    (even && stride > Offset::new(0)).then_some((first.offset, stride, elements.len() as u64))
}

fn field_plan<'m>(
    register: &str,
    field: &'m Field,
    prefix: &str,
    role: Option<Role>,
    addressed: Addressed<'_>,
) -> Result<FieldPlan<'m>, Error> {
    let entity = format!("{register}.{}", field.name);
    let (low, width) =
        parse_bits(&field.bits).map_err(|error| Error::new(&entity, format!("{error:?}")))?;
    let stem = names::snake(names::strip(&field.name, prefix));
    if !names::valid(&stem) {
        return Err(Error::new(
            &entity,
            format!("its stem {stem:?} is no identifier"),
        ));
    }
    let ones = ones(bits(width));
    let range = field
        .write_range
        .map(|range| (range.min, range.max))
        .filter(|(min, max)| *min != 0 || *max != ones);
    let zero = range == Some((0, 0));
    if let Some((min, max)) = range
        && (min > max || max > ones)
    {
        return Err(Error::new(
            &entity,
            "its write range lies outside the field",
        ));
    }
    // The lanes of a family are one field: one name, one type of its values.
    let indexed_stem = field
        .family
        .as_ref()
        .map(|family| names::snake(names::strip(&family.name, prefix)));
    let values = if field.values.is_empty() {
        None
    } else {
        let (variants, complete) = named(
            &entity,
            bits(width),
            field
                .values
                .iter()
                .map(|value| (value.name.as_str(), value.value, &value.description)),
        )?;
        let own = indexed_stem.as_deref().unwrap_or(&stem);
        Some(Values {
            name: names::camel(field.dictionary.as_deref().unwrap_or(own)),
            variants,
            complete,
            shared: field.dictionary.is_some(),
            chip: field.chip_dictionary,
        })
    };
    // A narrower write range wins over a complete enumeration: the
    // enumeration still reads the field.
    let only_values = values.is_some()
        && range.is_none()
        && (field.write_values_only || values.as_ref().is_some_and(|v| v.complete));
    if field
        .pointer
        .as_ref()
        .is_some_and(|pointer| pointer.placement != DMA_REGION)
    {
        return Err(Error::new(
            &entity,
            "a pointer outside the DMA window has no typed address",
        ));
    }
    let pointer = field.pointer.as_ref().map(|pointer| PointerPlan {
        of_instance: matches!(addressed, Addressed::Instance),
        target: pointer.points_to.as_deref().map(names::layout),
        member_offset: pointer.member_offset,
        shift: pointer.encoding.shift,
    });
    let setter = if pointer.is_some() {
        Setter::Pointer
    } else if field.flags.is_some() {
        Setter::Flags
    } else if only_values {
        Setter::Enum
    } else if range.is_some() && !zero {
        Setter::Range
    } else {
        Setter::Native
    };
    if role.is_some() && (width != ONE_BIT || field.class != FieldClass::SelfClearing) {
        return Err(Error::new(
            &entity,
            "a command register's bit is one self-clearing bit",
        ));
    }
    let plain =
        matches!(field.class, FieldClass::Plain | FieldClass::WriteOnly) && !zero && role.is_none();
    if field.window.is_some() && (!plain || setter != Setter::Native) {
        return Err(Error::new(
            &entity,
            "a window is on a field written by its own native setter",
        ));
    }
    Ok(FieldPlan {
        field,
        indexed_stem,
        stem,
        low,
        width,
        class: field.class,
        role,
        pointer,
        prefix: None,
        doorbell: false,
        zero,
        values,
        range,
        setter,
        carries: Vec::new(),
        narrowings: Vec::new(),
    })
}

/// A check at the build that the memory `M` lies under one value of the address
/// bits from `below` up, which a field or its high field holds for all of it.
fn one_prefix(below: u32) -> String {
    format!(
        "const {{ if M::RANGE.start >> {below} != (M::RANGE.end - 1) >> {below} {{ panic!(\"the memory crosses the address's fixed high bits\") }} }};\n"
    )
}

/// A snapshot's choice of what it acknowledges for one field: `drop_x()`
/// leaves the field unacknowledged, `retain_x_if(keep)` keeps it when the
/// caller's value says so. Keeping it unconditionally changes nothing, so
/// no such method is generated.
pub fn render_retain(output: &mut String, field: &FieldPlan<'_>) {
    line(
        output,
        format_args!(
            "/// The snapshot without `{0}`: it is then not acknowledged.\n\
         pub const fn drop_{1}(self) -> Self {{ Self({2}) }}\n\n\
         /// The snapshot without `{0}` unless `keep`: it is then not acknowledged.\n\
         pub const fn retain_{1}_if(self, keep: bool) -> Self {{\n\
         if keep {{ self }} else {{ Self({2}) }}\n}}\n",
            field.field.name,
            field.stem,
            without("self.0", field.mask())
        ),
    );
}

/// What a type's module holds of the type itself: its geometry, its
/// dictionaries and its register modules.
///
/// # Errors
///
/// A dictionary the render cannot give.
pub fn render_type(output: &mut String, plan: &TypePlan<'_>) -> Result<(), Error> {
    for value in &plan.block.file.geometry {
        if let Some(description) = &value.description {
            push_doc(output, description, "");
        }
        line(
            output,
            format_args!(
                "/// Hardware geometry. SOURCE: {}.\npub const {}: u32 = {};",
                value.sources.join(", "),
                value.name,
                value.value
            ),
        );
    }
    render_dictionaries(output, plan.block)?;
    for template in &plan.templates {
        render_register_module(output, template);
    }
    Ok(())
}

/// The register modules of one type: masks, offsets, value types and the
/// `R`, `W` and `Snapshot` images.
pub fn render_register_module(output: &mut String, template: &Template<'_>) {
    let module = template.module();
    line(output, format_args!("/// The `{}` register.", template.key));
    if let Some(description) = &template.register.description {
        output.push_str("///\n");
        push_doc(output, &clean(description), "");
    }
    line(
        output,
        format_args!(
            "pub mod {module} {{\n\
         /// The bits of the register's declared fields.\n\
         pub const FIELDS: u32 = 0x{:08x};\n\
         /// The register's width in bits.\n\
         pub const WIDTH: u32 = {};\n",
            template.declared(),
            bits(template.width)
        ),
    );
    match (template.array, template.elements.as_slice()) {
        (Some((offset, stride, count)), _) => {
            line(
                output,
                format_args!(
                    "/// The first element's byte offset in its block.\n\
                 pub const OFFSET: usize = 0x{offset:x};\n\
                 /// The byte distance between two elements.\n\
                 pub const STRIDE: usize = 0x{stride:x};\n\
                 /// The element count.\n\
                 pub const COUNT: usize = {count};\n"
                ),
            );
        }
        (None, [element]) => {
            line(
                output,
                format_args!(
                    "/// The register's byte offset in its block.\n\
                 pub const OFFSET: usize = 0x{:x};\n",
                    element.offset
                ),
            );
        }
        (None, _) => {}
    }
    for (mask, name, doc) in [
        (
            template.reserved,
            "RESERVED",
            "The reserved bits: never a field, kept by every read-modify-write and\n/// stored at their reset value by a write from zero.",
        ),
        (
            template.triggers(),
            "TRIGGERS",
            "The bits of the write-trigger fields: zero in every write but a\n/// field's explicit trigger.",
        ),
        (
            template.commands(),
            "COMMANDS",
            "The bits of the commands: each set only by its start.",
        ),
        (
            template.busy(),
            "BUSY",
            "The self-clearing bits: a start refuses while any reads one.",
        ),
        (
            template.doorbells(),
            "DOORBELLS",
            "The doorbells: each set only by its trigger, written back as read.",
        ),
        (
            template.zeros(),
            "ZERO",
            "The bits of the fields whose one permitted value is zero.",
        ),
    ] {
        if mask != 0 {
            line(
                output,
                format_args!("/// {doc}\npub const {name}: u32 = 0x{mask:08x};\n"),
            );
        }
    }
    for field in &template.fields {
        let constant = field.stem.to_ascii_uppercase();
        line(
            output,
            format_args!(
                "/// Width of `{}` in bits.\npub const {constant}_WIDTH: u32 = {};\n\
             /// Lowest bit of `{}` in the register's word.\npub const {constant}_START: u32 = {};\n\
             /// Greatest unsigned image of `{}`.\npub const {constant}_MAX: u32 = 0x{:x};\n\
             /// Positioned bits of `{}`.\npub const {constant}_MASK: u32 = 0x{:x};\n",
                field.field.name,
                bits(field.width),
                field.field.name,
                field.low.to_u32(),
                field.field.name,
                field.ones(),
                field.field.name,
                field.mask()
            ),
        );
        if let Some(values) = field.own_values() {
            let family = field.field.family.as_ref();
            let name = family.map_or(&field.field.name, |family| &family.name);
            render_values(
                output,
                &format!("the `{name}` field"),
                values,
                field.ones(),
                // A family's value has a place in each lane.
                family.is_none().then_some(field.low),
            );
        }
        if field.setter == Setter::Range
            && let Some((min, max)) = field.range
        {
            render_range(output, field, min, max);
        }
        render_open_from(output, field);
    }
    if template.readable() {
        output.push_str(
            "/// One observation of the register.\n\
             #[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
             pub struct R(pub(super) u32);\n\nimpl R {\n",
        );
        for field in template.fields.iter().filter(|field| field.getter()) {
            render_getter(output, field, "self");
            render_carried_getters(output, field);
        }
        if template.record {
            output.push_str(
                "/// The whole word as the hardware has it, for a diagnostic record\n\
                 /// and nothing else: it decides nothing.\n\
                 #[inline]\npub const fn record_word(self) -> u32 {\nself.0\n}\n",
            );
        }
        output.push_str("}\n\n");
    }
    if template.w1c() && template.readable() {
        output.push_str(
            "/// One sample of the register's asserted fields, to acknowledge once.\n\
             #[must_use = \"a sampled write-one-to-clear set must be acknowledged\"]\n\
             #[derive(Debug, Eq, PartialEq)]\n\
             pub struct Snapshot(pub(super) u32);\n\nimpl Snapshot {\n\
             /// Whether no declared field was asserted.\n\
             pub const fn is_clear(&self) -> bool {\nself.0 == 0\n}\n\n",
        );
        for field in &template.fields {
            render_getter(output, field, "&self");
            render_retain(output, field);
        }
        output.push_str("}\n\n");
    }
    if template.has_w() {
        output.push_str(if template.modified() {
            "/// The register's value while it is changed.\n"
        } else {
            "/// The value written to the register.\n"
        });
        output.push_str(if template.of_instance() {
            "/// `M` is the memory of the instance.\n\
             pub struct W<M>(pub(super) u32, pub(super) core::marker::PhantomData<fn() -> M>);\n\n\
             impl<M: oer_portable_memory_dma::DmaWindow> W<M> {\n"
        } else {
            "pub struct W(pub(super) u32);\n\nimpl W {\n"
        });
        if template.modified() {
            for field in template.fields.iter().filter(|field| field.getter()) {
                render_getter(output, field, "&self");
            }
        }
        for field in &template.fields {
            match field.prefix {
                None => {}
                Some(Prefix::Fixed(prefix)) => line(
                    output,
                    format_args!(
                        "/// Set `{}` to the fixed high address bits of its pointers'\n\
                     /// placement, `0x{prefix:x}`: its one value.\n\
                     #[inline]\npub fn set_{}_prefix(&mut self) -> &mut Self {{\n\
                     self.0 = {BITS}U32::<{}>::constant::<0x{prefix:x}>().place::<{}>(self.0);\nself\n}}\n",
                        field.field.name,
                        field.stem,
                        bits(field.width),
                        field.low.to_u32(),
                    ),
                ),
                Some(Prefix::Instance) => {
                    let width = bits(field.width);
                    let below = u32::BITS.saturating_sub(width);
                    line(
                        output,
                        format_args!(
                            "/// Set `{}` to the high address bits of the instance's memory: its\n\
                         /// one value.\n\
                         #[inline]\npub fn set_{}_prefix(&mut self) -> &mut Self {{\n\
                         {}\
                         self.0 = {BITS}U32::<{width}>::field::<{below}>(M::RANGE.start).place::<{}>(self.0);\nself\n}}\n",
                            field.field.name,
                            field.stem,
                            one_prefix(below),
                            field.low.to_u32(),
                        ),
                    );
                }
            }
        }
        for field in template.fields.iter().filter(|field| field.setter()) {
            if !field.family_first() {
                continue;
            }
            // A family's lanes are fields of one 32-bit word, so its index is
            // below 32 and its low byte is the whole index: the shift widens
            // that byte, losing nothing.
            if let Some(family) = &field.field.family {
                let bits = field.write_bits_of("value");
                let stem = field.family_stem();
                let ones = field.ones();
                if field.write_type(None) == "bool" {
                    line(
                        output,
                        format_args!(
                            "/// Set one indexed field to one, preserving every other lane.\n#[inline]\npub fn set_{stem}(&mut self, index: oer_portable_values_bounded::Index<{count}>) -> &mut Self {{\nlet shift = {low}u32.wrapping_add(index.to_u32().wrapping_mul({stride}u32));\nself.0 |= 1u32.wrapping_shl(shift);\nself\n}}\n\n\
                         /// Clear one indexed field to zero, preserving every other lane.\n#[inline]\npub fn clear_{stem}(&mut self, index: oer_portable_values_bounded::Index<{count}>) -> &mut Self {{\nlet shift = {low}u32.wrapping_add(index.to_u32().wrapping_mul({stride}u32));\nself.0 &= !1u32.wrapping_shl(shift);\nself\n}}\n\n\
                         /// Write one indexed field with a value the caller holds, preserving every other lane.\n#[inline]\npub fn assign_{stem}(&mut self, index: oer_portable_values_bounded::Index<{count}>, value: bool) -> &mut Self {{\nlet shift = {low}u32.wrapping_add(index.to_u32().wrapping_mul({stride}u32));\nlet mask = 1u32.wrapping_shl(shift);\nself.0 = (self.0 & !mask) | ({bits}).wrapping_shl(shift);\nself\n}}",
                            count = family.count,
                            low = field.low.to_u32(),
                            stride = family.stride.cast_unsigned(),
                        ),
                    );
                    continue;
                }
                line(
                    output,
                    format_args!(
                        "/// Set one indexed field, preserving every other lane.\n#[inline]\npub fn set_{stem}(&mut self, index: oer_portable_values_bounded::Index<{}>, value: {}) -> &mut Self {{\nlet shift = {}u32.wrapping_add(index.to_u32().wrapping_mul({}u32));\nlet mask = {ones}u32.wrapping_shl(shift);\nself.0 = (self.0 & !mask) | ({bits}).wrapping_shl(shift);\nself\n}}",
                        family.count,
                        field.write_type(None),
                        field.low.to_u32(),
                        family.stride.cast_unsigned()
                    ),
                );
                continue;
            }
            let assignment = format!("self.0 = {};", field.placed_of("value", "self.0"));
            if field.write_type(None) == "bool" {
                render_bit_setters(output, field);
            } else {
                // The bits above what the field holds are fixed elsewhere.
                let checked = match &field.pointer {
                    Some(pointer) if pointer.of_instance => {
                        match bits(field.width).saturating_add(pointer.shift.to_u32()) {
                            held if held < u32::BITS => one_prefix(held),
                            _ => String::new(),
                        }
                    }
                    _ => String::new(),
                };
                line(
                    output,
                    format_args!(
                        "/// Set `{}`.\n#[inline]\npub fn set_{}(&mut self, value: {}) -> &mut Self {{\n{checked}{assignment}\nself\n}}\n",
                        field.field.name,
                        field.stem,
                        field.write_type(None),
                    ),
                );
            }
            for Carried {
                stem,
                ty,
                module,
                word,
                ..
            } in &field.carries
            {
                let word = if *word != "u32" {
                    "u32::from(value.0)"
                } else {
                    "value.0"
                };
                let placed = format!(
                    "{BITS}U32::<{}>::field::<0>({word}).place::<{}>(self.0)",
                    bits(field.width),
                    field.low.to_u32()
                );
                line(
                    output,
                    format_args!(
                        "/// Set `{}` to a `{ty}` word cut to the field's width: the\n\
                     /// word's bits above it are not written, and every other lane is kept.\n\
                     #[inline]\npub fn set_{}_{stem}(&mut self, value: {module}::{ty}) -> &mut Self {{\n\
                     self.0 = {placed};\nself\n}}\n",
                        field.field.name, field.stem,
                    ),
                );
            }
            if let Some(window) = &field.field.window {
                render_narrowed(
                    output,
                    field,
                    &format!("set_{}_window", field.stem),
                    (window.quantity, window.from, Arithmetic::LowBits),
                    "The hardware takes no other bit of the quantity.",
                    &window.sources,
                );
            }
            for narrowing in &field.narrowings {
                render_narrowed(
                    output,
                    field,
                    &narrowing.name,
                    (narrowing.value, narrowing.from, narrowing.arithmetic),
                    &narrowing.description,
                    &narrowing.sources,
                );
            }
            // A pointer takes a typed reference or the zero image, the null
            // reference; never an integer.
            if field.setter == Setter::Pointer {
                line(
                    output,
                    format_args!(
                        "/// Set `{}` to the zero image: no address.\n#[inline]\npub fn clear_{}(&mut self) -> &mut Self {{\nself.0 = {};\nself\n}}\n",
                        field.field.name,
                        field.stem,
                        without("self.0", field.mask()),
                    ),
                );
            }
        }
        output.push_str("}\n\n");
    }
    if let Some(stored) = &template.register.stored_whole {
        render_whole(output, template, stored);
    }
    if let Some(store) = &template.register.store_without_read {
        render_whole_without_read(output, template, &store.sources);
    }
    if template.trigger_set() {
        output.push_str(
            "/// The write-trigger fields one write of the register sets together;\n\
             /// every other bit of the write is zero or its fixed value.\n\
             pub struct T(pub(super) u32);\n\nimpl T {\n",
        );
        for field in template.settable_triggers() {
            if field.width == ONE_BIT {
                line(
                    output,
                    format_args!(
                        "/// Set the write-trigger field `{}`.\n#[inline]\npub fn {}(&mut self) -> &mut Self {{\n\
                     self.0 = oer_portable_values_bounded::bits::U32::<1>::constant::<1>().place::<{}>(self.0);\nself\n}}\n",
                        field.field.name,
                        field.method(),
                        field.low.to_u32(),
                    ),
                );
            } else {
                line(
                    output,
                    format_args!(
                        "/// Set the write-trigger field `{}` to `value`.\n#[inline]\npub fn {}(&mut self, value: {}) -> &mut Self {{\nself.0 = {};\nself\n}}\n",
                        field.field.name,
                        field.method(),
                        field.write_type(None),
                        field.placed_of("value", "self.0"),
                    ),
                );
            }
        }
        output.push_str("}\n\n");
    }
    output.push_str("}\n\n");
}

/// The value of a word stored whole: a struct of every named field, so a
/// store that leaves one out does not compile.
fn render_whole(output: &mut String, template: &Template<'_>, stored: &StoredWhole) {
    let mut members = String::new();
    let mut image = String::from("kept");
    for field in template
        .fields
        .iter()
        .filter(|field| field.class != FieldClass::ReadOnly)
    {
        let member = field.method();
        line(
            &mut members,
            format_args!(
                "/// `{}`.\npub {member}: {},",
                field.field.name,
                field.write_type(None)
            ),
        );
        text(
            &mut image,
            format_args!(" | {}", field.positioned_of(&format!("self.{member}"))),
        );
    }
    output.push_str("/// Every field software writes of the register, which is stored whole:\n");
    push_doc(output, &clean(&stored.reason), "");
    line(
        output,
        format_args!(
            "///\n/// SOURCE: {}.\n\
             #[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
             pub struct Whole {{\n{members}}}\n\n\
             impl Whole {{\n\
             /// The fields in their places beside the bits `kept`.\n\
             #[inline]\npub(super) fn image(self, kept: u32) -> u32 {{\n{image}\n}}\n}}\n",
            stored.sources.join(", ")
        ),
    );
}

/// The value of a store that reads nothing: a struct of every field, so a
/// store that leaves one out does not compile. A bit without named values is
/// a number of one bit: several `bool`s side by side say nothing.
fn render_whole_without_read(output: &mut String, template: &Template<'_>, sources: &[String]) {
    let mut members = String::new();
    let mut image = Vec::new();
    for field in &template.fields {
        let member = field.method();
        let bit = bits(field.width) == 1 && field.setter == Setter::Native;
        let (ty, positioned) = if bit {
            (
                format!("{BITS}U32<1>"),
                format!("self.{member}.place::<{}>(0)", field.low.to_u32()),
            )
        } else {
            (
                field.write_type(None),
                field.positioned_of(&format!("self.{member}")),
            )
        };
        line(
            &mut members,
            format_args!("/// `{}`.\npub {member}: {ty},", field.field.name),
        );
        image.push(positioned);
    }
    // The address of an instance's memory names that memory.
    let (derive, memory, of) = if template.of_instance() {
        ("", "<M: oer_portable_memory_dma::DmaWindow>", "<M>")
    } else {
        ("#[derive(Clone, Copy, Debug, Eq, PartialEq)]\n", "", "")
    };
    line(
        output,
        format_args!(
            "/// Every field of the register, for its store that reads nothing.\n\
             ///\n/// SOURCE: {}.\n\
             {derive}pub struct Whole{memory} {{\n{members}}}\n\n\
             impl{memory} Whole{of} {{\n\
             /// The fields in their places.\n\
             #[inline]\npub(super) fn image(self) -> u32 {{\n{}\n}}\n}}\n",
            sources.join(", "),
            image.join(" | ")
        ),
    );
}

/// The store that reads nothing, beside the word's read-modify-write.
fn render_store_without_read(body: &mut String, template: &Template<'_>, stem: &str, call: Call) {
    if template.register.store_without_read.is_none() {
        return;
    }
    let module = template.module();
    let index = call.parameter();
    let (memory, of, reach) = if template.of_instance() {
        (
            "<M: oer_portable_memory_dma::DmaWindow>",
            "<M>",
            "\nwhere P: oer_portable_machine_mmio::Reaches<M>",
        )
    } else {
        ("", "", "")
    };
    line(
        body,
        format_args!(
            "/// Store `{}` without reading it: every field as given.\n\
             #[inline]\npub fn store_{stem}{memory}(&mut self{index}, fields: {module}::Whole{of}){reach} {{\n\
             self.0.{};\n}}\n",
            template.key,
            call.write("fields.image()")
        ),
    );
}

/// A writable one-bit field without named values: `set_x()` writes one,
/// `clear_x()` zero, `assign_x(value)` a value the caller holds from
/// elsewhere. A literal has the pair.
fn render_bit_setters(output: &mut String, field: &FieldPlan<'_>) {
    // The bit is placed by its geometry: `place` clears the field and ORs
    // the value in, every other lane kept.
    line(
        output,
        format_args!(
            "/// Set `{0}` to one.\n#[inline]\npub fn set_{1}(&mut self) -> &mut Self {{\n\
         self.0 = oer_portable_values_bounded::bits::U32::<1>::constant::<1>().place::<{2}>(self.0);\nself\n}}\n\n\
         /// Clear `{0}` to zero.\n#[inline]\npub fn clear_{1}(&mut self) -> &mut Self {{\n\
         self.0 = oer_portable_values_bounded::bits::U32::<1>::ZERO.place::<{2}>(self.0);\nself\n}}\n\n\
         /// Write `{0}` with a value the caller holds: one if `value`, zero otherwise.\n#[inline]\npub fn assign_{1}(&mut self, value: bool) -> &mut Self {{\n\
         let bit = if value {{ oer_portable_values_bounded::bits::U32::<1>::constant::<1>() }} else {{ oer_portable_values_bounded::bits::U32::<1>::ZERO }};\n\
         self.0 = bit.place::<{2}>(self.0);\nself\n}}\n",
            field.field.name,
            field.stem,
            field.low.to_u32(),
        ),
    );
}

/// A setter of a wider number: a window's quantity or a vendor's number,
/// whole, its arithmetic writing the field. The field's other lanes are
/// kept. The one way a value is fitted into a field outside the PAC, a fact
/// of the model or of the policy with its sources.
fn render_narrowed(
    output: &mut String,
    field: &FieldPlan<'_>,
    method: &str,
    (value, from, arithmetic): (Integer, u32, Arithmetic),
    why: &str,
    sources: &[String],
) {
    let ty = value.name();
    // The number (shifted to the field for the low bits, clamped for the
    // saturation) as an unsigned word of at most 32 bits.
    let (prelude, start, summary) = match arithmetic {
        Arithmetic::LowBits => (
            String::new(),
            from,
            format!(
                "bits {from}..{} of the `{ty}`",
                from.saturating_add(bits(field.width))
            ),
        ),
        Arithmetic::SymmetricSaturation => {
            let limit = ones(bits(field.width).saturating_sub(1));
            (
                format!(
                    "#[expect(\n    clippy::manual_clamp,\n    reason = \"`Ord::clamp` asserts its bounds at run time; this form has no panic path\"\n)]\nlet value = if value < -{limit}_{ty} {{\n-{limit}_{ty}\n}} else if value > {limit}_{ty} {{\n{limit}_{ty}\n}} else {{\nvalue\n}};\n"
                ),
                0,
                format!("the `{ty}` clamped to ±{limit}, in two's complement"),
            )
        }
    };
    // The field's bits of the number, cut by geometry: from a `u64` itself,
    // from any narrower number as its unsigned word.
    let width = bits(field.width);
    let number = match value {
        Integer::U64 => format!("{BITS}U32::<{width}>::field_u64::<{start}>(value)"),
        Integer::U8 | Integer::U16 => {
            format!("{BITS}U32::<{width}>::field::<{start}>(u32::from(value))")
        }
        Integer::U32 => format!("{BITS}U32::<{width}>::field::<{start}>(value)"),
        Integer::I32 => {
            format!("{BITS}U32::<{width}>::field::<{start}>(value.cast_unsigned())")
        }
        Integer::I8 | Integer::I16 => {
            format!("{BITS}U32::<{width}>::field::<{start}>(u32::from(value.cast_unsigned()))")
        }
    };
    // A field of the whole word takes the word; a narrower one is placed,
    // the word's other lanes kept.
    let assignment = if bits(field.width) == 32 {
        format!("self.0 = {number}.get();")
    } else {
        format!("self.0 = {number}.place::<{}>(self.0);", field.low.to_u32())
    };
    line(
        output,
        format_args!(
            "/// Set `{}` to {summary}: {}\n///\n/// SOURCE: {}.\n\
         #[inline]\npub fn {method}(&mut self, value: {ty}) -> &mut Self {{\n{prelude}\
         {assignment}\nself\n}}\n",
            field.field.name,
            clean(why),
            sources.join(", "),
        ),
    );
}

/// The field read as each layout range it carries.
fn render_carried_getters(output: &mut String, field: &FieldPlan<'_>) {
    for Carried {
        stem,
        ty,
        module,
        reach,
        word,
    } in &field.carries
    {
        // The field cut at its start up to the reach's highest bit, the
        // reach's gaps below it cleared, into the range's word.
        let top = u32::BITS.saturating_sub(reach.leading_zeros());
        let gaps = !reach & ones(top);
        let low = field.low.to_u32();
        let cut = format!("{BITS}U32::<{top}>::field::<{low}>(self.0)");
        let read = match (*word, gaps) {
            ("u32", 0) => format!("{cut}.get()"),
            ("u32", _) => without(&format!("{cut}.get()"), gaps),
            ("u16", 0) => format!("{BITS}U16::<{top}>::field_u32::<{low}>(self.0).get()"),
            (_, 0) => format!("{BITS}U8::<{top}>::field_u32::<{low}>(self.0).get()"),
            ("u16", _) => format!(
                "{BITS}U16::<{top}>::field_u32::<0>({}).get()",
                without(&format!("{cut}.get()"), gaps)
            ),
            _ => format!(
                "{BITS}U8::<{top}>::field_u32::<0>({}).get()",
                without(&format!("{cut}.get()"), gaps)
            ),
        };
        line(
            output,
            format_args!(
                "/// `{}` read as a `{ty}` word: only the bits the range's fields\n\
             /// reach, so a wider field's other bits stay out of it.\n#[inline]\n\
             pub const fn {}_{stem}(self) -> {module}::{ty} {{\n\
             {module}::{ty}({read})\n}}\n",
                field.field.name, field.stem,
            ),
        );
    }
}

fn render_getter(output: &mut String, field: &FieldPlan<'_>, receiver: &str) {
    if !field.family_first() {
        return;
    }
    if let Some(family) = &field.field.family {
        let lane = format!("{BITS}U32::<{}>::field::<0>(bits)", bits(field.width));
        let native = match bits(field.width) {
            1 => format!("{BITS}U32::<1>::field::<0>(bits).get() != 0"),
            8 => format!("{BITS}U8::<8>::field_u32::<0>(bits).get()"),
            16 => format!("{BITS}U16::<16>::field_u32::<0>(bits).get()"),
            32 => "bits".into(),
            _ => "oer_portable_values_bounded::bits::U32::field::<0>(bits)".to_string(),
        };
        let mut reader = |doc: &str, name: &str, returns: &str, expression: &str| {
            line(
                output,
                format_args!(
                    "/// {doc}\n#[inline]\npub const fn {name}({receiver}, index: oer_portable_values_bounded::Index<{}>) -> {returns} {{\nlet shift = {}u32.wrapping_add(index.to_u32().wrapping_mul({}u32));\nlet bits = self.0.wrapping_shr(shift);\n{expression}\n}}",
                    family.count,
                    field.low.to_u32(),
                    family.stride.cast_unsigned()
                ),
            );
        };
        // As a field alone: by its name where each value has one, else by its number, and by a name
        // if it has one.
        let method = field.method();
        let one = "Read one indexed field.";
        let named = field.value_type(None);
        match &field.values {
            Some(values) if values.complete => {
                let expression = format!("{named}::from_field({lane}.get())");
                reader(one, &method, &named, &expression);
            }
            Some(_) => {
                reader(one, &method, &field.native(), &native);
                reader(
                    "One indexed field as its declared value, if it is one.",
                    &format!("{}_variant", field.family_stem()),
                    &format!("Option<{named}>"),
                    &format!("{named}::from_bits({lane})"),
                );
            }
            None => reader(one, &method, &field.native(), &native),
        }
        return;
    }
    match &field.field.description {
        Some(description) => push_doc(output, &clean(description), ""),
        None => {
            line(
                output,
                format_args!("/// The `{}` field.", field.field.name),
            );
        }
    }
    let shifted = format!(
        "{BITS}U32::<{}>::field::<{}>(self.0).get()",
        bits(field.width),
        field.low.to_u32()
    );
    // A field holding a flag set reads as the set, every bit as read.
    if field.setter == Setter::Flags {
        line(
            output,
            format_args!(
                "#[inline]\npub const fn {}({receiver}) -> {} {{\n{}::from_field({shifted})\n}}\n",
                field.method(),
                field.flags_type(None),
                field.flags_type(None),
            ),
        );
        return;
    }
    // A field whose every value is named reads as its name; a field with a
    // few named values reads as its number, and as a name if it is one.
    match &field.values {
        Some(values) if values.complete => {
            line(
                output,
                format_args!(
                    "#[inline]\npub const fn {}({receiver}) -> {} {{\n{}::from_field({})\n}}\n",
                    field.method(),
                    field.value_type(None),
                    field.value_type(None),
                    shifted
                ),
            );
        }
        partial => {
            line(
                output,
                format_args!(
                    "#[inline]\npub const fn {}({receiver}) -> {} {{\n{}\n}}\n",
                    field.method(),
                    field.native(),
                    field.read_expression("self.0")
                ),
            );
            if partial.is_some() {
                let body = format!(
                    "{}::from_bits(oer_portable_values_bounded::bits::U32::<{}>::field::<{}>(self.0))",
                    field.value_type(None),
                    bits(field.width),
                    field.low.to_u32()
                );
                line(
                    output,
                    format_args!(
                        "/// The `{}` field as its declared value, if it is one.\n#[inline]\npub const fn {}_variant({receiver}) -> Option<{}> {{\n{body}\n}}\n",
                        field.field.name,
                        field.stem,
                        field.value_type(None),
                    ),
                );
            }
        }
    }
}

/// A value's variant, its number and what it says.
pub(crate) type Variant = (String, u32, Option<String>);

/// The variants of the named values of a field or of a dictionary, `width`
/// bits wide, and whether they are every value of that width.
///
/// # Errors
///
/// A value outside the width, or one that names no variant or another's.
pub(crate) fn named<'v>(
    entity: &str,
    width: u32,
    values: impl Iterator<Item = (&'v str, u32, &'v Option<String>)>,
) -> Result<(Vec<Variant>, bool), Error> {
    let mut seen = BTreeSet::new();
    let mut variants: Vec<Variant> = Vec::new();
    for (name, value, description) in values {
        let mut variant = names::camel(name);
        if variant.starts_with(|character: char| character.is_ascii_digit()) {
            variant.insert(0, 'V');
        }
        if value > ones(width) || !names::valid(&variant) {
            return Err(Error::new(
                entity,
                format!("value {name} lies outside the field or names no variant"),
            ));
        }
        if variants.iter().any(|(other, ..)| *other == variant) {
            return Err(Error::new(entity, "two values have one variant name"));
        }
        seen.insert(value);
        variants.push((variant, value, description.clone()));
    }
    let complete = width < 32 && seen.len() as u64 == 1_u64 << width;
    Ok((variants, complete))
}

/// The enum of `values`: a field's own (`low` its position) or a type's
/// dictionary (no position: its fields lie at several).
pub(crate) fn render_values(
    output: &mut String,
    label: &str,
    values: &Values,
    ones: u32,
    low: Option<Index<32>>,
) {
    let name = &values.name;
    let repr = if values
        .variants
        .iter()
        .any(|(_, value, _)| *value > i32::MAX.unsigned_abs())
    {
        "#[repr(u32)]\n"
    } else {
        ""
    };
    line(
        output,
        format_args!(
            "/// The declared values of {label}.\n\
         #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\n\
         {repr}pub enum {name} {{"
        ),
    );
    let mut unique = BTreeMap::new();
    for (variant, value, description) in &values.variants {
        if unique.insert(*value, variant).is_some() {
            continue;
        }
        if let Some(description) = description {
            push_doc(output, &clean(description), "");
        }
        line(output, format_args!("{variant} = 0x{value:x},"));
    }
    let width = u32::BITS.saturating_sub(ones.leading_zeros());
    line(
        output,
        format_args!(
            "}}\n\nimpl {name} {{\n/// The value as the number of its field's width.\n#[inline]\n\
         pub const fn bits(self) -> oer_portable_values_bounded::bits::U32<{width}> {{\n{}\n}}\n",
            constant_match(values, "self")
        ),
    );
    if let Some(low) = low.map(Index::to_u32) {
        let positioned = format!("self.bits().place::<{low}>(0)");
        line(
            output,
            format_args!(
                "/// The value positioned in its register.\n#[inline]\npub const fn register_bits(self) -> u32 {{ {positioned} }}\n"
            ),
        );
    }
    let mut canonical = BTreeMap::new();
    let mut variants = Vec::new();
    for (variant, value, description) in &values.variants {
        if let Some(first) = canonical.get(value) {
            if let Some(description) = description {
                push_doc(output, &clean(description), "");
            }
            line(
                output,
                format_args!(
                    "/// Context-specific name for the same field image.\n#[expect(non_upper_case_globals, reason = \"a context's name of the model's value\")]\npub const {variant}: Self = Self::{first};"
                ),
            );
        } else {
            canonical.insert(*value, variant);
            variants.push((variant, value, description));
        }
    }
    if values.complete
        && let Some((last, rest)) = variants.split_last()
    {
        let arms = rest
            .iter()
            .map(|(variant, value, _)| format!("0x{value:x} => Self::{variant},"))
            .collect::<String>();
        line(
            output,
            format_args!(
                "/// The value of the field in the low bits of `bits`; the field has\n\
             /// exactly the declared values.\n\
             #[inline]\npub const fn from_field(bits: u32) -> Self {{\n\
             match {BITS}U32::<{}>::field::<0>(bits).get() {{\n{arms}_ => Self::{},\n}}\n}}\n",
                ones.trailing_ones(),
                last.0
            ),
        );
    } else {
        let arms = variants
            .iter()
            .map(|(variant, value, _)| format!("0x{value:x} => Some(Self::{variant}),"))
            .collect::<String>();
        line(
            output,
            format_args!(
                "/// The declared value `bits`, if it is one.\n\
             #[inline]\npub const fn from_bits(bits: oer_portable_values_bounded::bits::U32<{width}>) -> Option<Self> {{\n\
             match bits.get() {{\n{arms}_ => None,\n}}\n}}\n"
            ),
        );
    }
    output.push_str("}\n\n");
}

/// The type's dictionaries, one enum each, and its flag sets, in its `dictionaries` module.
pub fn render_dictionaries(output: &mut String, block: &BlockType) -> Result<(), Error> {
    let dictionaries = &block.file.dictionaries;
    let flags = &block.file.flags;
    if dictionaries.is_empty() && flags.is_empty() {
        return Ok(());
    }
    output.push_str(
        "/// Value lists fields of one meaning share, each with its sources.\npub mod dictionaries {\n",
    );
    render_dictionary_enums(output, &block.file.header.name, dictionaries)?;
    render_flag_sets(output, flags);
    output.push_str("}\n\n");
    Ok(())
}

/// The chip's shared dictionaries and flag sets, in the root's
/// `dictionaries`: the fields of several types name them.
pub fn render_chip_definitions(
    output: &mut String,
    definitions: &Definitions,
) -> Result<(), Error> {
    if definitions.dictionaries.is_empty() && definitions.flags.is_empty() {
        return Ok(());
    }
    output.push_str(
        "/// The chip's value lists and flag sets that fields of several types\n/// share, each with its sources.\npub mod dictionaries {\n",
    );
    render_dictionary_enums(output, "chip", &definitions.dictionaries)?;
    render_flag_sets(output, &definitions.flags);
    output.push_str("}\n\n");
    Ok(())
}

/// One enum of the flags and one set per flag set, with their sources.
fn render_flag_sets(output: &mut String, sets: &[FlagSet]) {
    for flags in sets {
        let set = names::camel(&flags.name);
        let flag = names::camel(&flags.flag);
        push_doc(output, &clean(&flags.description), "");
        line(
            output,
            format_args!(
                "///\n/// One flag of [`{set}`].\n#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\npub enum {flag} {{"
            ),
        );
        for bit in &flags.bits {
            if let Some(description) = &bit.description {
                push_doc(output, &clean(description), "");
            }
            line(
                output,
                format_args!(
                    "/// SOURCE: {}.\n{},",
                    bit.sources.join(", "),
                    names::camel(&bit.name)
                ),
            );
        }
        output.push_str("}\n\n");
        line(
            output,
            format_args!(
                "impl {flag} {{\n/// The flag's bit in the set.\nconst fn mask(self) -> u32 {{\nmatch self {{"
            ),
        );
        for bit in &flags.bits {
            line(
                output,
                format_args!(
                    "Self::{} => 0x{:x},",
                    names::camel(&bit.name),
                    1_u32 << bit.bit.to_u32()
                ),
            );
        }
        output.push_str("}\n}\n}\n\n");
        push_doc(output, &clean(&flags.description), "");
        line(
            output,
            format_args!(
                "///\n/// A set of [`{flag}`]s: a union of flags is its only combination,\n/// and the bits no flag names are kept as read.\n///\n/// SOURCE: {}.\n#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\npub struct {set}(u32);\n\n\
             impl {set} {{\n/// No flag.\npub const EMPTY: Self = Self(0);\n\n\
             /// The set with `flag` too.\n#[must_use]\npub const fn with(self, flag: {flag}) -> Self {{\nSelf(self.0 | flag.mask())\n}}\n\n\
             /// The flags of either set.\n#[must_use]\npub const fn union(self, other: Self) -> Self {{\nSelf(self.0 | other.0)\n}}\n\n\
             /// Whether the set holds `flag`.\npub const fn contains(self, flag: {flag}) -> bool {{\nself.0 & flag.mask() != 0\n}}\n\n\
             /// The set a field's bits read as.\npub(crate) const fn from_field(bits: u32) -> Self {{\nSelf(bits)\n}}\n\n\
             /// The set's bits, for its field's setter.\npub(crate) const fn field_bits(self) -> u32 {{\nself.0\n}}\n}}\n",
                flags.sources.join(", ")
            ),
        );
    }
}

/// One enum per dictionary, with its sources and conversions.
fn render_dictionary_enums(
    output: &mut String,
    owner: &str,
    dictionaries: &[Dictionary],
) -> Result<(), Error> {
    for dictionary in dictionaries {
        let entity = format!("{owner}.{}", dictionary.name);
        let width = bits(dictionary.width);
        let (variants, complete) = named(
            &entity,
            width,
            dictionary
                .values
                .iter()
                .map(|value| (value.name.as_str(), value.value, &value.description)),
        )?;
        let values = Values {
            name: names::camel(&dictionary.name),
            variants,
            complete,
            shared: true,
            chip: false,
        };
        push_doc(output, &clean(&dictionary.description), "");
        line(
            output,
            format_args!("///\n/// SOURCE: {}.", dictionary.sources.join(", ")),
        );
        render_values(
            output,
            &format!("the `{}` dictionary", dictionary.name),
            &values,
            ones(width),
            None,
        );
        // An open dictionary's fields stay open for writing: their native
        // setters take a name through `From`, the value masked to its width.
        if !values.complete {
            let (target, body) = match width {
                8 => ("u8".to_owned(), "value.bits().to_u8()".to_owned()),
                16 => ("u16".to_owned(), "value.bits().to_u16()".to_owned()),
                32 => ("u32".to_owned(), "value.bits().get()".to_owned()),
                _ => (
                    format!("oer_portable_values_bounded::bits::U32<{width}>"),
                    constant_match(&values, "value"),
                ),
            };
            line(
                output,
                format_args!(
                    "impl From<{name}> for {target} {{\n#[inline]\nfn from(value: {name}) -> Self {{\n{body}\n}}\n}}\n",
                    name = values.name,
                ),
            );
        }
    }
    Ok(())
}

/// A field with named values that stays open for writing (its setter takes
/// the number or a bounded range) takes a name too: `From` of its enum into
/// the setter's type, with no truncation, when every name lies in the range.
fn render_open_from(output: &mut String, field: &FieldPlan<'_>) {
    let Some(values) = field.own_values() else {
        return;
    };
    if !field.setter() {
        return;
    }
    let name = &values.name;
    let (target, body) = match (field.setter, field.range) {
        (Setter::Native, _) => {
            let body = match bits(field.width) {
                1 => "value.bits().get() != 0".to_owned(),
                8 => "value.bits().to_u8()".to_owned(),
                16 => "value.bits().to_u16()".to_owned(),
                32 => "value.bits().get()".to_owned(),
                _ => constant_match(values, "value"),
            };
            (field.native(), body)
        }
        (Setter::Range, Some((min, max)))
            if values
                .variants
                .iter()
                .all(|(_, value, _)| *value >= min && *value <= max) =>
        {
            (field.range_name(), "Self(value.bits().get())".to_owned())
        }
        _ => return,
    };
    line(
        output,
        format_args!(
            "/// A named value of the `{}` field, written as the field's value.\n\
         impl From<{name}> for {target} {{\n\
         #[inline]\nfn from(value: {name}) -> Self {{\n{body}\n}}\n}}\n",
            field.field.name
        ),
    );
}

/// A named value as the number of its field's width: one checked constant
/// for each value the enum names, so the conversion keeps every bit.
fn constant_match(values: &Values, value: &str) -> String {
    let mut seen = BTreeSet::new();
    let arms = values
        .variants
        .iter()
        .filter(|(_, value, _)| seen.insert(*value))
        .map(|(variant, value, _)| {
            format!(
                "{}::{variant} => oer_portable_values_bounded::bits::U32::constant::<0x{value:x}>(),",
                values.name
            )
        })
        .collect::<String>();
    format!("match {value} {{\n{arms}\n}}")
}

fn render_range(output: &mut String, field: &FieldPlan<'_>, min: u32, max: u32) {
    let name = field.range_name();
    let check = if min == 0 {
        format!("value <= 0x{max:x}")
    } else {
        format!("value >= 0x{min:x} && value <= 0x{max:x}")
    };
    line(
        output,
        format_args!(
            "/// A value the `{0}` field may be written: `0x{min:x}..=0x{max:x}`.\n\
         #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\n\
         pub struct {name}(u32);\n\n\
         impl {name} {{\n\
         /// The least writable value.\n\
         pub const MIN: u32 = 0x{min:x};\n\
         /// The greatest writable value.\n\
         pub const MAX: u32 = 0x{max:x};\n\n\
         /// `value`, if the field may be written it.\n\
         #[inline]\npub const fn new(value: u32) -> Option<Self> {{\n\
         if {check} {{ Some(Self(value)) }} else {{ None }}\n}}\n\n\
         /// The constant `V`, checked at compile time.\n\
         #[inline]\npub const fn constant<const V: u32>() -> Self {{\n\
         const {{ if V < 0x{min:x} || V > 0x{max:x} {{ panic!(\"the value lies in the field's write range\") }} }};\n\
         Self(V)\n}}\n\n\
         /// The value.\n\
         #[inline]\npub const fn get(self) -> u32 {{\nself.0\n}}\n}}\n",
            field.field.name
        ),
    );
}

/// How an owner's method names a word: one element, or every element of
/// an array by an `oer_portable_values_bounded::Index`.
#[derive(Clone, Copy)]
pub enum Call {
    Fixed(Offset),
    Indexed {
        offset: Offset,
        stride: Offset,
        count: u64,
    },
    /// One byte register, by its own byte access.
    FixedByte(Offset),
    /// Every element of an array of byte registers.
    IndexedByte {
        offset: Offset,
        stride: Offset,
        count: u64,
    },
}

impl Call {
    fn parameter(self) -> String {
        match self {
            Self::Fixed(_) => String::new(),
            Self::Indexed { count, .. } | Self::IndexedByte { count, .. } => {
                format!(", index: oer_portable_values_bounded::Index<{count}>")
            }
            Self::FixedByte(_) => String::new(),
        }
    }

    pub fn read(self) -> String {
        match self {
            Self::Fixed(offset) => format!("read::<0x{offset:x}>()"),
            Self::Indexed {
                offset,
                stride,
                count,
            } => format!("read_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index)"),
            Self::FixedByte(offset) => format!("read_byte::<0x{offset:x}>()"),
            Self::IndexedByte {
                offset,
                stride,
                count,
            } => format!("read_byte_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index)"),
        }
    }

    pub fn write(self, value: &str) -> String {
        match self {
            Self::Fixed(offset) => format!("write::<0x{offset:x}>({value})"),
            Self::Indexed {
                offset,
                stride,
                count,
            } => format!("write_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index, {value})"),
            Self::FixedByte(offset) => format!("write_byte::<0x{offset:x}>({value})"),
            Self::IndexedByte {
                offset,
                stride,
                count,
            } => {
                format!("write_byte_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index, {value})")
            }
        }
    }

    /// The same word as a byte register's access, for a narrow template.
    pub fn of(self, template: &Template<'_>) -> Self {
        match (self, template.narrow()) {
            (Self::Fixed(offset), true) => Self::FixedByte(offset),
            (
                Self::Indexed {
                    offset,
                    stride,
                    count,
                },
                true,
            ) => Self::IndexedByte {
                offset,
                stride,
                count,
            },
            (call, _) => call,
        }
    }
}

/// What an owner may do with a word it reaches.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Mode {
    /// It holds the word: every accessor of the word's classes.
    Owned,
    /// It observes the word or gave up its writes: reads only.
    Read,
    /// It shares the word with every context through `&self`: reads,
    /// strobes and whole-word stores.
    Shared,
}

/// The accessor methods of one word or array an owner reaches. `stem`
/// names them; the register module is `template`'s.
pub fn render_methods(
    body: &mut String,
    template: &Template<'_>,
    stem: &str,
    call: Call,
    mode: Mode,
) -> Result<(), Error> {
    let call = call.of(template);
    let module = template.module();
    let index = call.parameter();
    let name = &template.key;
    if template.fifo {
        if mode == Mode::Owned {
            render_fifo(body, template, stem, call);
        }
        return Ok(());
    }
    if !template.api() {
        return Ok(());
    }
    if template.readable() {
        line(
            body,
            format_args!(
                "/// Read `{name}`.\n#[inline]\npub fn read_{stem}(&self{index}) -> {module}::R {{\n{module}::R(self.0.{})\n}}\n",
                call.read()
            ),
        );
        for field in template
            .fields
            .iter()
            .filter(|field| field.role == Some(Role::Command))
        {
            line(
                body,
                format_args!(
                    "/// Whether the command `{}` of `{name}` still runs: the hardware\n\
                 /// clears the field when the command is done.\n\
                 #[inline]\npub fn {stem}_{}_busy(&self{index}) -> bool {{\n\
                 {}\n}}\n",
                    field.field.name,
                    field.stem,
                    field.read_expression(&format!("self.0.{}", call.read())),
                ),
            );
        }
        for field in template.fields.iter().filter(|field| field.doorbell) {
            line(
                body,
                format_args!(
                    "/// Whether the doorbell `{}` of `{name}` still waits: the hardware\n\
                 /// clears it when it accepts the request.\n\
                 #[inline]\npub fn {stem}_{}_pending(&self{index}) -> bool {{\n\
                 {}\n}}\n",
                    field.field.name,
                    field.stem,
                    field.read_expression(&format!("self.0.{}", call.read())),
                ),
            );
        }
    }
    match mode {
        Mode::Read => Ok(()),
        Mode::Shared if template.register.store_without_read.is_some() => Err(Error::new(
            &template.key,
            "a shared word is stored through `&self`, by the rule of its part",
        )),
        Mode::Shared => render_shared(body, template, stem, call),
        Mode::Owned => render_owned(body, template, stem, call),
    }
}

/// The entity of a template's field, for an error.
fn entity(template: &Template<'_>, field: &FieldPlan<'_>) -> String {
    format!("{}.{}", template.key, field.field.name)
}

fn render_owned(
    body: &mut String,
    template: &Template<'_>,
    stem: &str,
    call: Call,
) -> Result<(), Error> {
    let module = template.module();
    let index = call.parameter();
    let name = &template.key;
    if template.w1c() && template.readable() {
        // Each unsampled lane takes zero: no field may forbid it.
        if let Some(field) = template.fields.iter().find(|field| !field.zero_admitted()) {
            return Err(Error::new(
                &entity(template, field),
                "an acknowledgement writes zero to it, which its write constraint forbids",
            ));
        }
        // The bits of no field keep the value read now; a word whose every
        // bit is a field has none to keep.
        let acknowledgement = if template.declared() == u32::MAX {
            format!("self.0.{};", call.write("snapshot.0"))
        } else {
            format!(
                "let kept = {};\nself.0.{};",
                without(&format!("self.0.{}", call.read()), template.declared()),
                call.write("kept | snapshot.0")
            )
        };
        line(
            body,
            format_args!(
                "/// Sample `{name}` once, keeping its declared fields, to acknowledge.\n\
             #[inline]\npub fn sample_{stem}(&self{index}) -> {module}::Snapshot {{\n\
             {module}::Snapshot({})\n}}\n\n\
             /// Acknowledge exactly the sampled set: one to each bit the snapshot\n\
             /// holds, zero to every other field; the bits of no field keep the\n\
             /// value read now.\n\
             #[inline]\npub fn acknowledge_{stem}(&mut self{index}, snapshot: {module}::Snapshot) {{\n\
             {acknowledgement}\n}}\n",
                only(&format!("self.0.{}", call.read()), template.declared()),
            ),
        );
        return Ok(());
    }
    if template.register.stored_whole.is_some() {
        let kept = without(&format!("self.0.{}", call.read()), template.stored());
        line(
            body,
            format_args!(
                "/// Store `{name}` whole: every field software writes as given, the others\n\
                 /// and the reserved bits as read.\n\
                 #[inline]\npub fn store_{stem}(&mut self{index}, fields: {module}::Whole) {{\n\
                 let kept = {kept};\n\
                 self.0.{};\n}}\n",
                call.write("fields.image(kept)")
            ),
        );
        return Ok(());
    }
    let zero = template.write_zero();
    let modify_read = if zero == 0 {
        format!("self.0.{}", call.read())
    } else {
        without(&format!("self.0.{}", call.read()), zero)
    };
    if template.command {
        render_command(body, template, stem, call)?;
        return Ok(());
    }
    if template.port {
        if let [field] = template.fields.as_slice()
            && field.port_setter()
        {
            if field.write_type(Some(&module)) == "bool" {
                return Err(Error::new(
                    &entity(template, field),
                    "a data word of one bit has no `bool` store: it needs the pair and the value form",
                ));
            }
            line(
                body,
                format_args!(
                    "/// Store the data word `{name}` whole: its one field `{}`, zero in every\n\
                 /// other bit; the hardware also writes it, so it is never modified.\n\
                 #[inline]\npub fn write_{stem}(&mut self{index}, value: {}) {{\n\
                 self.0.{};\n}}\n",
                    field.field.name,
                    field.write_type(Some(&module)),
                    call.write(&field.positioned())
                ),
            );
        }
        return Ok(());
    }
    let from_zero = template.written_from_zero();
    let required = template.required();
    if template.triggered() || from_zero {
        for field in template
            .fields
            .iter()
            .filter(|field| field.class == FieldClass::WriteTrigger && !field.zero)
        {
            let (parameter, bits) = if field.width == ONE_BIT {
                (String::new(), with_ones("0", field.mask()))
            } else {
                (
                    format!(", value: {}", field.write_type(Some(&module))),
                    field.positioned(),
                )
            };
            let image = if template.mixed_trigger() {
                let (zero, _) = template.replayed();
                format!(
                    "{} | {bits}",
                    without(&format!("self.0.{}", call.read()), zero)
                )
            } else if template.modifiable() {
                format!("{modify_read} | {bits}")
            } else if let Some(other) = required.first() {
                return Err(Error::new(
                    &entity(template, field),
                    format!(
                        "its trigger writes zero to {}, which no write may give it",
                        other.field.name
                    ),
                ));
            } else if template.zero_image() == 0 {
                unparenthesized(&bits)
            } else {
                format!("0x{:08x} | {bits}", template.zero_image())
            };
            line(
                body,
                format_args!(
                    "/// Write to the write-trigger field `{}` of `{name}`, starting its\n\
                 /// hardware action once; {}.\n\
                 #[inline]\npub fn trigger_{stem}_{}(&mut self{index}{parameter}) {{\n\
                 self.0.{};\n}}\n",
                    field.field.name,
                    if template.mixed_trigger() {
                        "ordinary fields and unassigned bits keep the value read, write-one-to-clear and other trigger lanes are zero"
                    } else if template.modifiable() {
                        "every other field keeps the value read, every other trigger is zero"
                    } else {
                        "every other bit is zero or its fixed value"
                    },
                    field.stem,
                    call.write(&image)
                ),
            );
        }
    }
    if template.trigger_set() && template.triggered() {
        let image = if template.zero_image() == 0 {
            "triggers.0".to_owned()
        } else {
            format!("0x{:08x} | triggers.0", template.zero_image())
        };
        line(
            body,
            format_args!(
                "/// Write to the write-trigger fields of `{name}` the change sets, in one\n\
             /// write, starting each one's hardware action once; every other bit is\n\
             /// zero or its fixed value.\n\
             #[inline]\npub fn trigger_{stem}(&mut self{index}, change: impl FnOnce(&mut {module}::T)) {{\n\
             let mut triggers = {module}::T(0);\n\
             change(&mut triggers);\n\
             self.0.{};\n}}\n",
                call.write(&image)
            ),
        );
    }
    if template.modifiable() {
        for field in template.fields.iter().filter(|field| field.doorbell) {
            line(
                body,
                format_args!(
                    "/// Ring the doorbell `{}` of `{name}`: one there, every other field\n\
                 /// keeps the value read, every trigger is zero. The hardware clears it\n\
                 /// when it accepts the request.\n\
                 #[inline]\npub fn trigger_{stem}_{}(&mut self{index}) {{\n\
                 self.0.{};\n}}\n",
                    field.field.name,
                    field.stem,
                    call.write(&with_ones(&modify_read, field.mask()))
                ),
            );
        }
    }
    render_store_without_read(body, template, stem, call);
    if template.modified() && template.of_instance() {
        line(
            body,
            format_args!(
                "/// Read `{name}`, change fields and write it back; every other bit keeps\n\
             /// the value read, every write-trigger field is zero. An address in it\n\
             /// lies in the memory `M` the placement reaches.\n\
             #[inline]\npub fn modify_{stem}<M>(&mut self{index}, change: impl FnOnce(&mut {module}::W<M>))\n\
             where P: oer_portable_machine_mmio::Reaches<M> {{\n\
             let mut value = {module}::W({modify_read}, core::marker::PhantomData);\n\
             change(&mut value);\n\
             self.0.{};\n}}\n",
                call.write("value.0")
            ),
        );
        return Ok(());
    }
    if template.modified() {
        line(
            body,
            format_args!(
                "/// Read `{name}`, change fields and write it back; every other bit keeps\n\
             /// the value read, every write-trigger field is zero.\n\
             #[inline]\npub fn modify_{stem}(&mut self{index}, change: impl FnOnce(&mut {module}::W)) {{\n\
             let mut value = {module}::W({modify_read});\n\
             change(&mut value);\n\
             self.0.{};\n}}\n",
                call.write("value.0")
            ),
        );
        return Ok(());
    }
    if from_zero {
        let mut parameters = String::new();
        let mut terms = Vec::new();
        if template.zero_image() != 0 || required.is_empty() {
            terms.push(format!("0x{:08x}", template.zero_image()));
        }
        for field in &required {
            let parameter = field.method();
            text(
                &mut parameters,
                format_args!(", {parameter}: {}", field.write_type(Some(&module))),
            );
            terms.push(field.positioned_of(&parameter));
        }
        let image = match terms.as_slice() {
            [single] => unparenthesized(single),
            _ => terms.join(" | "),
        };
        line(
            body,
            format_args!(
                "/// Write `{name}` from zero: {}the fields set, the reserved bits at\n\
             /// their reset value, every high field at its prefix, zero in every\n\
             /// other bit.\n\
             #[inline]\npub fn write_{stem}(&mut self{index}{parameters}, change: impl FnOnce(&mut {module}::W)) {{\n\
             let mut value = {module}::W({image});\n\
             change(&mut value);\n\
             self.0.{};\n}}\n",
                if required.is_empty() {
                    String::new()
                } else {
                    format!(
                        "the fields no write may leave zero ({}) as given, ",
                        required
                            .iter()
                            .map(|field| format!("`{}`", field.field.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
                call.write("value.0")
            ),
        );
    }
    Ok(())
}

/// A command register's starts: one write sets the command and each
/// qualifier as given; the other fields keep the value read, triggers,
/// write-one-to-clear and set-only lanes are zero; a lane neither is safe
/// for is refused.
fn render_command(
    body: &mut String,
    template: &Template<'_>,
    stem: &str,
    call: Call,
) -> Result<(), Error> {
    let index = call.parameter();
    let name = &template.key;
    let (zero, refused) = template.replayed();
    if let Some(field) = refused.first() {
        return Err(Error::new(
            &entity(template, field),
            format!(
                "a start of its command register can neither keep nor zero this {} field",
                field.class.label()
            ),
        ));
    }
    let qualifiers = template
        .fields
        .iter()
        .filter(|field| field.role == Some(Role::Qualifier))
        .collect::<Vec<_>>();
    let parameters = qualifiers
        .iter()
        .map(|field| format!(", {}: bool", field.method()))
        .collect::<String>();
    let qualified = qualifiers
        .iter()
        .map(|field| {
            format!(
                " | if {} {{ {} }} else {{ 0 }}",
                field.method(),
                with_ones("0", field.mask())
            )
        })
        .collect::<String>();
    for field in template
        .fields
        .iter()
        .filter(|field| field.role == Some(Role::Command))
    {
        line(
            body,
            format_args!(
                "/// Start the command `{}` of `{name}`: one write sets it and each\n\
             /// qualifier as given; every other field keeps the value read, every\n\
             /// other self-clearing bit, trigger and write-one-to-clear lane is\n\
             /// zero. It refuses, writing nothing, while any self-clearing bit of\n\
             /// the register reads one.\n\
             #[inline]\npub fn start_{stem}_{}(&mut self{index}{parameters}) -> Result<(), oer_portable_machine_mmio::CommandBusy> {{\n\
             let value = self.0.{};\n\
             let running = {busy};\n\
             if running != 0 {{\n\
             return Err(oer_portable_machine_mmio::CommandBusy {{ running }});\n}}\n\
             self.0.{};\nOk(())\n}}\n",
                field.field.name,
                field.stem,
                call.read(),
                call.write(&format!(
                    "{}{qualified}",
                    with_ones(&without("value", zero), field.mask())
                )),
                busy = only("value", template.busy()),
            ),
        );
    }
    Ok(())
}

/// A shared word's writes through `&self`: each strobe alone, or the one
/// field stored whole; neither reads the word back. An array's elements
/// each have their own.
fn render_shared(
    body: &mut String,
    template: &Template<'_>,
    stem: &str,
    call: Call,
) -> Result<(), Error> {
    let offsets = match call {
        Call::FixedByte(_) | Call::IndexedByte { .. } => {
            return Err(Error::new(
                &template.key,
                "a shared part reaches no byte register yet",
            ));
        }
        Call::Fixed(offset) => vec![(stem.to_owned(), offset)],
        Call::Indexed {
            offset,
            stride,
            count,
        } => (0..count)
            .map(|element| {
                let at = u32::try_from(element)
                    .ok()
                    .and_then(|element| stride.checked_mul(element))
                    .and_then(|repeat| offset.checked_add(repeat))
                    .ok_or_else(|| {
                        Error::new(&template.key, "an element lies past 32 bits of its block")
                    })?;
                let name = template
                    .elements
                    .iter()
                    .find(|candidate| candidate.offset == at)
                    .map_or_else(|| format!("{stem}_{element}"), |found| found.stem.clone());
                Ok((name, at))
            })
            .collect::<Result<Vec<_>, Error>>()?,
    };
    let name = &template.key;
    let module = template.module();
    for (stem, offset) in offsets {
        // In a word of write-one-to-clear fields alone each named bit clears
        // as a strobe does: a one there, zero in every other bit.
        for field in template.fields.iter().filter(|field| {
            !field.zero
                && (field.class == FieldClass::WriteTrigger
                    || (template.w1c() && field.width == ONE_BIT))
        }) {
            let kind = if field.class == FieldClass::WriteTrigger {
                "write-trigger"
            } else {
                "write-one-to-clear"
            };
            let (parameter, bits) = if field.width == ONE_BIT {
                (String::new(), with_ones("0", field.mask()))
            } else {
                (
                    format!(", value: {}", field.write_type(Some(&module))),
                    field.positioned(),
                )
            };
            line(
                body,
                format_args!(
                    "/// Strobe the {kind} field `{}` of `{name}` alone: its value\n\
                 /// there, zero in every other bit, nothing read back.\n\
                 #[inline]\npub fn trigger_{stem}_{}(&self{parameter}) {{\n\
                 self.0.write_shared::<0x{offset:x}>({bits});\n}}\n",
                    field.field.name, field.stem,
                ),
            );
        }
        if let [field] = template.fields.as_slice()
            && field.setter()
        {
            if !field.zero_admitted() && field.pointer.is_none() && field.range.is_none() {
                return Err(Error::new(
                    &entity(template, field),
                    "a shared store of its word has no admitted value type",
                ));
            }
            if field.write_type(Some(&module)) == "bool" {
                line(
                    body,
                    format_args!(
                        "/// Store `{name}` whole: its one field `{0}` one, zero in every other\n\
                     /// bit, nothing read back.\n\
                     #[inline]\npub fn store_set_{stem}(&self) {{\n\
                     self.0.write_shared::<0x{offset:x}>(0x{1:08x});\n}}\n\n\
                     /// Store `{name}` whole: zero in every bit, nothing read back.\n\
                     #[inline]\npub fn store_clear_{stem}(&self) {{\n\
                     self.0.write_shared::<0x{offset:x}>(0);\n}}\n\n\
                     /// Store `{name}` whole: its one field `{0}` one if `value`, zero in\n\
                     /// every other bit, nothing read back.\n\
                     #[inline]\npub fn store_assign_{stem}(&self, value: bool) {{\n\
                     self.0.write_shared::<0x{offset:x}>({2});\n}}\n",
                        field.field.name,
                        field.mask(),
                        field.positioned()
                    ),
                );
            } else {
                line(
                    body,
                    format_args!(
                        "/// Store `{name}` whole: its one field `{}`, zero in every other bit,\n\
                     /// nothing read back.\n\
                     #[inline]\npub fn store_{stem}(&self, value: {}) {{\n\
                     self.0.write_shared::<0x{offset:x}>({});\n}}\n",
                        field.field.name,
                        field.write_type(Some(&module)),
                        field.positioned()
                    ),
                );
            }
        }
    }
    Ok(())
}

fn render_fifo(body: &mut String, template: &Template<'_>, stem: &str, call: Call) {
    let module = template.module();
    let name = &template.key;
    let index = call.parameter();
    let [field] = template.fields.as_slice() else {
        return;
    };
    if field.getter() {
        let read = format!("self.0.{}", call.read());
        let element = match field.read_expression("value") {
            whole if whole == "value" => read,
            extracted => format!("let value = {read};\n{extracted}"),
        };
        line(
            body,
            format_args!(
                "/// Take the next element out of the FIFO port `{name}`.\n\
             #[inline]\npub fn pop_{stem}(&mut self{index}) -> {} {{\n{element}\n}}\n",
                field.native(),
            ),
        );
    }
    if field.setter() {
        line(
            body,
            format_args!(
                "/// Put one element into the FIFO port `{name}`; every other bit is zero.\n\
             #[inline]\npub fn push_{stem}(&mut self{index}, value: {}) {{\n\
             self.0.{};\n}}\n",
                field.write_type(Some(&module)),
                call.write(&field.positioned())
            ),
        );
    }
}

/// The trigger of each of an owner's fields of a word several owners
/// split by field: its bits alone, zero in every other.
pub fn render_split_triggers(
    body: &mut String,
    template: &Template<'_>,
    stem: &str,
    offset: Offset,
    fields: &BTreeSet<String>,
    divided: bool,
) {
    let name = &template.key;
    let module = template.module();
    for field in template
        .fields
        .iter()
        .filter(|field| fields.contains(&field.field.name) && !field.zero)
    {
        let (parameter, bits) = if field.width == ONE_BIT {
            (String::new(), with_ones("0", field.mask()))
        } else {
            (
                format!(", value: {}", field.write_type(Some(&module))),
                field.positioned(),
            )
        };
        let write = if divided {
            format!("write_trigger::<0x{offset:x}>({bits})")
        } else {
            format!("write::<0x{offset:x}>({bits})")
        };
        line(
            body,
            format_args!(
                "/// Write to the write-trigger field `{}` of the split word `{name}`,\n\
             /// starting its hardware action once; zero in every other bit, which\n\
             /// leaves the other holders' fields alone.\n\
             #[inline]\npub fn trigger_{stem}_{}(&mut self{parameter}) {{\n\
             self.0.{write};\n}}\n",
                field.field.name, field.stem,
            ),
        );
    }
}

/// `expression` without the parentheses around all of it, if it has them.
fn unparenthesized(expression: &str) -> String {
    let Some(inner) = expression
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
    else {
        return expression.to_owned();
    };
    let mut depth = 0_i32;
    for character in inner.chars() {
        depth = depth.saturating_add(match character {
            '(' => 1,
            ')' => -1,
            _ => 0,
        });
        if depth < 0 {
            return expression.to_owned();
        }
    }
    inner.to_owned()
}

/// The contiguous runs of set bits of `mask`, lowest first: each its low
/// bit and its width.
pub fn runs(mask: u32) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut rest = mask;
    while rest != 0 {
        let low = rest.trailing_zeros();
        let width = (rest >> low).trailing_ones();
        runs.push((low, width));
        rest &= !ones(width).wrapping_shl(low);
    }
    runs
}

/// `expression` without the bits of `mask`, as an expression: each run of
/// the mask cleared by its geometry.
pub fn without(expression: &str, mask: u32) -> String {
    if mask == u32::MAX {
        return "0".to_owned();
    }
    runs(mask)
        .into_iter()
        .fold(expression.to_owned(), |word, (low, width)| {
            format!("{BITS}U32::<{width}>::ZERO.place::<{low}>({word})")
        })
}

/// `expression` with every bit of `mask` set, as an expression: each run of
/// the mask placed as ones by its geometry.
pub fn with_ones(expression: &str, mask: u32) -> String {
    runs(mask)
        .into_iter()
        .fold(expression.to_owned(), |word, (low, width)| {
            format!("{BITS}U32::<{width}>::ONES.place::<{low}>({word})")
        })
}

/// The bits of `mask` alone of `expression`, every other bit zero.
pub fn only(expression: &str, mask: u32) -> String {
    without(expression, !mask)
}

/// Description text as doc lines: each line trimmed, blank ones dropped.
pub fn clean(description: &str) -> String {
    description
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The path of the bounded numbers every geometry the generator writes goes
/// through.
pub const BITS: &str = "oer_portable_values_bounded::bits::";

/// A RAM region a pointer names: its name and its first address.
#[derive(Clone, Copy, Debug)]
pub struct Region<'a> {
    pub name: &'a str,
    pub base: u64,
}

/// The vendor prefix of a block type's names: the prefix of its top-level
/// registers and groups.
pub fn name_prefix(block: &BlockType) -> String {
    names::prefix(
        block
            .file
            .registers
            .iter()
            .map(|register| register.name.as_str())
            .chain(block.file.groups.iter().map(|group| group.name.as_str())),
    )
}
