//! The access forms of a word that no field accessor expresses, stated beside
//! the words: by a chip's policy, which names a register `INSTANCE.REGISTER`,
//! and by a unit's facts, which name it `REGISTER`.
//!
//! - [`InterruptSnapshot`]: a status word sampled into an affine token and
//!   acknowledged, exactly as sampled, in its clear word;
//! - [`FixedRegisterSequence`]: the vendor's stores of whole words, one method
//!   a step, whose order is the caller's;
//! - [`ZeroBasedFieldWrite`]: a write from zero of a word's fields beside the
//!   vendor's fixed ones, which no field accessor stores.
//!
//! What each may reach, the classes, the constraints and the one owner of its
//! words, is checked with a chip's policy (`oer-build-registers-model`), the
//! forms of a unit at each instance the chip has of it. The render here refuses
//! only what it cannot give.

use oer_portable_values_address_space::Offset;
use serde::Deserialize;
use std::collections::BTreeSet;

use super::{
    BlockType, FieldClass, ONE_BIT, bits,
    owner::{Held, Owner},
    render::{FieldPlan, Template, TypePlan, render_retain, without},
};
use crate::{
    Error, line,
    names::{self, push_doc},
};

/// A status word sampled into an affine token and acknowledged, exactly
/// as sampled, in its clear word.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct InterruptSnapshot {
    pub name: String,
    /// One element.
    pub status: String,
    /// The status fields the snapshot samples,
    /// when not every field its clear word acknowledges.
    #[serde(default)]
    pub events: Vec<String>,
    /// Not written in the file: the clear element the
    /// status register's type pairs with it (`[[interrupt-pairs]]`), or
    /// `status` itself when it holds only write-one-to-clear fields. The
    /// loader resolves it.
    #[serde(skip)]
    pub clear: String,
    /// The event the caller consumed elsewhere, whose one selected field of
    /// `consumed-fields` the acknowledgement writes beside the sample.
    #[serde(default)]
    pub consumed_event: Option<String>,
    /// One-bit fields of the clear word, one of
    /// which the caller selects.
    #[serde(default)]
    pub consumed_fields: Vec<String>,
    pub sources: Vec<String>,
}

/// An ordered transaction of fixed whole-register images.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct FixedRegisterSequence {
    pub name: String,
    pub steps: Vec<SequenceStep>,
    pub sources: Vec<String>,
}

/// One step of a fixed sequence.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct SequenceStep {
    /// One element, or with `first` and `count` a template (`REGISTER%s`)
    /// whose elements the step writes.
    pub register: String,
    pub value: u32,
    /// The first element of a template step.
    #[serde(default)]
    pub first: Option<u32>,
    /// The number of elements of a template step, from `first`.
    #[serde(default)]
    pub count: Option<u32>,
}

/// A write from zero of `fields` of one register beside the vendor's fixed
/// ones, which no field accessor stores.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct ZeroBasedFieldWrite {
    pub name: String,
    /// The fields, all of one register, each `REGISTER.FIELD`.
    pub fields: Vec<String>,
    /// Ones the source stores beside the fields: bits of `read-only`
    /// fields or of no field.
    pub whole_word_bits: WholeWordBits,
    pub sources: Vec<String>,
}

/// The fixed ones a write from zero stores outside its fields, with the
/// sources that show the store.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct WholeWordBits {
    pub value: u32,
    pub sources: Vec<String>,
}

impl BlockType {
    /// Whether a write of the register `key` clears interrupts and does
    /// nothing else: it is the clear word of an `[[interrupt-pairs]]`, or
    /// holds write-one-to-clear fields alone.
    pub fn clears(&self, key: &str) -> bool {
        self.file
            .interrupt_pairs
            .iter()
            .any(|pair| pair.clear == key)
            || self.templates.get(key).is_some_and(|register| {
                !register.fields.is_empty()
                    && register
                        .fields
                        .iter()
                        .all(|field| field.class == FieldClass::WriteOneToClear)
            })
    }

    /// The clear element of the status element `status`: the one its
    /// register's `[[interrupt-pairs]]` names, at the same index, or `status`
    /// itself when it holds only write-one-to-clear fields.
    ///
    /// # Errors
    ///
    /// Why there is none.
    pub fn clear_of(&self, status: &str) -> Result<&str, String> {
        let element = self
            .elements
            .iter()
            .find(|element| element.name == status)
            .ok_or_else(|| format!("{status} is no register element"))?;
        let of = |key: &str| {
            let key = key.to_owned();
            self.elements
                .iter()
                .filter(move |element| element.key == key)
        };
        if let Some(pair) = self
            .file
            .interrupt_pairs
            .iter()
            .find(|pair| pair.status == element.key)
        {
            return of(&element.key)
                .position(|other| other.name == element.name)
                .and_then(|position| of(&pair.clear).nth(position))
                .map(|clear| clear.name.as_str())
                .ok_or_else(|| format!("{status} has no element of {} at its index", pair.clear));
        }
        let own = self.templates.get(&element.key).is_some_and(|register| {
            !register.fields.is_empty()
                && register
                    .fields
                    .iter()
                    .all(|field| field.class == FieldClass::WriteOneToClear)
        });
        if own {
            return Ok(&element.name);
        }
        Err(format!(
            "{status} has no interrupt pair in its type and holds other fields than write-one-to-clear ones"
        ))
    }
}

/// Where a form is rendered: its owner, over the plan of its words' type, and
/// what offset a register's name has there.
pub struct Site<'s, 't, 'm> {
    pub plan: &'t TypePlan<'m>,
    pub owner: &'s Owner<'s>,
    /// The offset of an element from its block's base, by the name the file
    /// gives it; the first argument is what an error names.
    pub offset_of: &'s dyn Fn(&str, &str) -> Result<Offset, Error>,
}

impl<'t, 'm> Site<'_, 't, 'm> {
    /// The element named `name`.
    ///
    /// # Errors
    ///
    /// No element of the type has the name.
    pub fn target(&self, entity: &str, name: &str) -> Result<Target<'t, 'm>, Error> {
        let offset = (self.offset_of)(entity, name)?;
        let (template, _) = self
            .plan
            .element(offset)
            .ok_or_else(|| Error::new(entity, format!("{name} is no element of its type")))?;
        Ok(Target { template, offset })
    }
}

/// One element of a type a form reaches.
pub struct Target<'t, 'm> {
    pub template: &'t Template<'m>,
    pub offset: Offset,
}

impl Target<'_, '_> {
    /// The expression that reads the word as `owner` does.
    ///
    /// # Errors
    ///
    /// The owner neither holds nor observes the word.
    pub fn read(&self, entity: &str, owner: &Owner<'_>) -> Result<String, Error> {
        if owner.words.owned.contains(&self.offset) || owner.words.observed.contains(&self.offset) {
            Ok(format!("self.0.read::<0x{:x}>()", self.offset))
        } else {
            Err(Error::new(
                entity,
                format!("{} reads no word at 0x{:x}", owner.name, self.offset),
            ))
        }
    }

    /// The expression that writes `value`, which sets no bit outside `bits`.
    ///
    /// # Errors
    ///
    /// The owner writes nothing, or not these bits of the word.
    pub fn write(
        &self,
        entity: &str,
        owner: &Owner<'_>,
        value: &str,
        bits: u32,
    ) -> Result<String, Error> {
        if matches!(owner.held, Held::Read { .. }) {
            return Err(Error::new(entity, "a read-only part writes nothing"));
        }
        if owner.words.owned.contains(&self.offset) {
            let store = if owner.shared() {
                "write_shared"
            } else {
                "write"
            };
            return Ok(format!("self.0.{store}::<0x{:x}>({value})", self.offset));
        }
        let mask = owner.words.trigger_mask(self.template, self.offset);
        if mask != 0 && bits & !mask == 0 {
            return Ok(if owner.division.is_some() {
                format!("self.0.write_trigger::<0x{:x}>({value})", self.offset)
            } else {
                format!("self.0.write::<0x{:x}>({value})", self.offset)
            });
        }
        Err(Error::new(
            entity,
            format!(
                "{} writes no word at 0x{:x} with these bits",
                owner.name, self.offset
            ),
        ))
    }
}

/// The documentation of a form's method: what it does, to which register, by
/// what source.
pub fn doc(body: &mut String, summary: &str, register: &str, sources: &[String]) {
    line(
        body,
        format_args!(
            "/// {summary} (`{register}`).\n///\n/// SOURCE: {}.",
            sources.join(", ")
        ),
    );
}

/// A sequence's methods: one a step, or one over an element range.
///
/// # Errors
///
/// A name that is no element, a word the owner does not write, an image of an
/// address, or a range that is no part of one evenly spaced array.
pub fn render_sequence(
    body: &mut String,
    site: &Site<'_, '_, '_>,
    sequence: &FixedRegisterSequence,
) -> Result<(), Error> {
    for step in &sequence.steps {
        let entity = sequence.name.as_str();
        if step.first.is_some() || step.count.is_some() {
            render_element_range(body, site, sequence, step)?;
            continue;
        }
        let target = site.target(entity, &step.register)?;
        if target
            .template
            .fields
            .iter()
            .any(|field| field.pointer.is_some() && field.mask() & step.value != 0)
        {
            return Err(Error::new(entity, "a fixed image sets an address field"));
        }
        let write = target.write(
            entity,
            site.owner,
            &format!("0x{:08x}", step.value),
            step.value,
        )?;
        let element = step.register.rsplit('.').next().unwrap_or_default();
        doc(
            body,
            &format!(
                "Write the vendor's whole-word image `0x{:08x}`, undeclared bits included: one step of `{}`, which the block's code orders",
                step.value, sequence.name
            ),
            &step.register,
            &sequence.sources,
        );
        line(
            body,
            format_args!(
                "#[inline]\npub fn {}(&mut self) {{\n{write};\n}}\n",
                names::ident(&format!("{}_{}", sequence.name, names::snake(element)))
            ),
        );
    }
    Ok(())
}

/// One accessor named after `sequence` that writes `step`'s whole-word
/// image to elements `first..first + count` of its template, in ascending
/// order, through an indexed word array of exactly those elements.
fn render_element_range(
    body: &mut String,
    site: &Site<'_, '_, '_>,
    sequence: &FixedRegisterSequence,
    step: &SequenceStep,
) -> Result<(), Error> {
    let entity = sequence.name.as_str();
    let (Some(first), Some(count)) = (step.first, step.count) else {
        return Err(Error::new(entity, "an element range names first and count"));
    };
    let end = first
        .checked_add(count)
        .ok_or_else(|| Error::new(entity, "the element range overflows"))?;
    let mut array = None;
    for index in first..end {
        let identity = step.register.replacen("%s", &index.to_string(), 1);
        let target = site.target(entity, &identity)?;
        if target
            .template
            .fields
            .iter()
            .any(|field| field.pointer.is_some() && field.mask() & step.value != 0)
        {
            return Err(Error::new(entity, "a fixed image sets an address field"));
        }
        // Every element is one this owner writes.
        target.write(entity, site.owner, "0", step.value)?;
        let (offset, stride, elements) = target
            .template
            .array
            .ok_or_else(|| Error::new(entity, "an element range needs one evenly spaced array"))?;
        // The element's place in its array: its distance from the first in
        // whole strides.
        let position = target
            .offset
            .checked_sub(offset)
            .filter(|from| from.get().checked_rem(stride.get()) == Some(0))
            .and_then(|from| from.get().checked_div(stride.get()));
        if position != Some(index) {
            return Err(Error::new(
                entity,
                format!("{identity} is not element {index} of its array"),
            ));
        }
        array = Some((offset, stride, elements));
    }
    let Some((offset, stride, _)) = array else {
        return Err(Error::new(entity, "an element range selects no element"));
    };
    // The write names only the selected elements, from element `first`: the
    // owner needs to hold exactly those words, not the whole array.
    let base = stride
        .checked_mul(first)
        .and_then(|from| offset.checked_add(from))
        .ok_or_else(|| Error::new(entity, "the element range overflows its block"))?;
    doc(
        body,
        &format!(
            "Write the vendor's whole-word image `0x{:08x}`, undeclared bits included, to elements {first} through {} of the array, in ascending order (`{}`)",
            step.value,
            end.saturating_sub(1),
            sequence.name
        ),
        &step.register,
        &sequence.sources,
    );
    line(
        body,
        format_args!(
            "#[inline]\npub fn {}(&mut self) {{\nfor element in 0..{count} {{\nif let Ok(index) = oer_portable_values_bounded::Index::<{count}>::new(element) {{\nself.0.write_indexed::<0x{base:x}, 0x{stride:x}, {count}>(index, 0x{:08x});\n}}\n}}\n}}\n",
            names::ident(entity),
            step.value
        ),
    );
    Ok(())
}

/// The write from zero of a word's fields beside the vendor's fixed ones.
///
/// # Errors
///
/// A field no write sets, or a word its owner does not write.
pub fn render_zero_based_write(
    body: &mut String,
    site: &Site<'_, '_, '_>,
    write: &ZeroBasedFieldWrite,
) -> Result<(), Error> {
    let entity = write.name.as_str();
    let bits = &write.whole_word_bits;
    let Some((register, _)) = write
        .fields
        .first()
        .and_then(|field| field.rsplit_once('.'))
    else {
        return Err(Error::new(entity, "it names no field"));
    };
    let target = site.target(entity, register)?;
    let mut parameters = String::new();
    let mut image = format!("0x{:08x}", bits.value | target.template.reserved_reset);
    let mut mask = bits.value;
    for reference in &write.fields {
        let name = reference.rsplit('.').next().unwrap_or_default();
        let field = target
            .template
            .fields
            .iter()
            .find(|field| field.field.name == name)
            .filter(|field| field.setter())
            .ok_or_else(|| Error::new(entity, format!("{reference} is no field a write sets")))?;
        let parameter = field.method();
        parameters.push_str(&format!(
            ", {parameter}: {}",
            field.write_type(Some(&target.template.module()))
        ));
        image.push_str(" | ");
        image.push_str(&field.positioned_of(&parameter));
        mask |= field.mask();
    }
    let call = target.write(entity, site.owner, &image, mask)?;
    doc(
        body,
        &format!(
            "Write the fields from zero beside the vendor's fixed ones `0x{:08x}` (SOURCE: {})",
            bits.value,
            bits.sources.join(", ")
        ),
        register,
        &write.sources,
    );
    body.push_str(&format!(
        "#[inline]\npub fn {}(&mut self{parameters}) {{\n{call};\n}}\n\n",
        names::ident(&write.name)
    ));
    Ok(())
}

/// The snapshot's sample and its acknowledgement as methods in `body`, and
/// its token and its consumed events as types in `output`.
///
/// # Errors
///
/// A name that is no element or no field, a word the owner does not reach,
/// a clear lane that admits no zero, or a shared part's clear word whose
/// undeclared bits keep what is read.
pub fn render_snapshot(
    body: &mut String,
    output: &mut String,
    site: &Site<'_, '_, '_>,
    snapshot: &InterruptSnapshot,
) -> Result<(), Error> {
    let entity = snapshot.name.as_str();
    let status = site.target(entity, &snapshot.status)?;
    let clear = site.target(entity, &snapshot.clear)?;
    let readable = status
        .template
        .fields
        .iter()
        .filter(|field| field.getter())
        .fold(0, |mask, field| mask | field.mask());
    let events = clear
        .template
        .fields
        .iter()
        .filter(|field| {
            matches!(
                field.class,
                FieldClass::WriteOneToClear | FieldClass::WriteTrigger
            ) && field.mask() & !readable == 0
        })
        .fold(0, |mask, field| mask | field.mask());
    // A snapshot naming its events samples those alone.
    let events = if snapshot.events.is_empty() {
        events
    } else {
        events
            & status
                .template
                .fields
                .iter()
                .filter(|field| {
                    snapshot.events.iter().any(|reference| {
                        reference.rsplit('.').next() == Some(field.field.name.as_str())
                    })
                })
                .fold(0, |mask, field| mask | field.mask())
    };
    let consumed = snapshot
        .consumed_fields
        .iter()
        .map(|reference| {
            let name = reference.rsplit('.').next().unwrap_or_default();
            clear
                .template
                .fields
                .iter()
                .find(|field| field.field.name == name && field.width == ONE_BIT)
                .ok_or_else(|| {
                    Error::new(
                        entity,
                        format!("{reference} is no one-bit field of its clear word"),
                    )
                })
        })
        .collect::<Result<Vec<&FieldPlan<'_>>, Error>>()?;
    let consumed_mask = consumed.iter().fold(0, |mask, field| mask | field.mask());
    let camel = names::camel(&snapshot.name);
    let token = format!("{camel}Snapshot");
    line(
        output,
        format_args!(
            "/// One sample of the `{}` events `{}` acknowledges, to acknowledge once.\n\
         ///\n/// SOURCE: {}.\n\
         #[must_use = \"a sampled event set must be acknowledged\"]\n\
         #[derive(Debug, Eq, PartialEq)]\n\
         pub struct {token}(u32);\n\n\
         impl {token} {{\n\
         /// The bits the snapshot keeps: the events the clear word acknowledges.\n\
         pub const EVENTS: u32 = 0x{events:08x};\n\n\
         /// Whether no event was sampled.\n\
         pub const fn is_clear(&self) -> bool {{\nself.0 == 0\n}}\n\n\
         /// The sampled event bits: a value of the sample, which grants nothing.\n\
         pub const fn bits(&self) -> u32 {{\nself.0\n}}\n",
            snapshot.status,
            snapshot.clear,
            snapshot.sources.join(", ")
        ),
    );
    for field in status
        .template
        .fields
        .iter()
        .filter(|field| field.getter() && field.mask() & !events == 0)
    {
        line(
            output,
            format_args!(
                "/// The `{}` field.\n#[inline]\npub const fn {}(&self) -> {} {{\n{}\n}}\n",
                field.field.name,
                field.method(),
                field.native(),
                field.read_expression("self.0")
            ),
        );
        render_retain(output, field);
    }
    output.push_str("}\n\n");
    let mut consumed_parameter = String::new();
    let mut consumed_bits = String::new();
    if !consumed.is_empty() {
        let kind = format!("{camel}Consumed");
        line(
            output,
            format_args!("/// The consumed event an acknowledgement of [`{token}`] also writes."),
        );
        if let Some(reason) = &snapshot.consumed_event {
            output.push_str("///\n");
            push_doc(output, reason, "");
        }
        line(
            output,
            format_args!("#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum {kind} {{"),
        );
        for field in &consumed {
            line(
                output,
                format_args!(
                    "/// `{}`.\n{} = 0x{:08x},",
                    field.field.name,
                    names::camel(&field.stem),
                    field.mask()
                ),
            );
        }
        line(
            output,
            format_args!(
                "}}\n\nimpl {kind} {{\n/// The field's bit.\n#[inline]\npub const fn bits(self) -> u32 {{\nself as u32\n}}\n}}\n"
            ),
        );
        consumed_parameter = format!(", consumed: Option<{kind}>");
        consumed_bits =
            " | match consumed {\nSome(consumed) => consumed.bits(),\nNone => 0,\n}".to_owned();
    }
    let read = status.read(entity, site.owner)?;
    // Every clear lane the acknowledgement leaves takes zero.
    if let Some(field) = clear
        .template
        .fields
        .iter()
        .find(|field| field.mask() & (events | consumed_mask) == 0 && !field.zero_admitted())
    {
        return Err(Error::new(
            entity,
            format!(
                "its acknowledgement writes zero to {}, which its write constraint forbids",
                field.field.name
            ),
        ));
    }
    // The bits of no field keep their value: read back from a clear word
    // whose every field reads, at their reset value otherwise.
    let replayable = clear.template.readable()
        && clear.template.declared() != u32::MAX
        && clear
            .template
            .fields
            .iter()
            .all(|field| field.class.readable());
    if replayable && site.owner.shared() {
        return Err(Error::new(
            entity,
            format!(
                "its acknowledgement keeps the undeclared bits of {} as read, and another \
                 context's store may fall between: no shared part has it",
                snapshot.clear
            ),
        ));
    }
    let (kept, keep) = if replayable {
        (
            format!(
                "let kept = {};\n",
                without(&clear.read(entity, site.owner)?, clear.template.declared())
            ),
            "kept | ".to_owned(),
        )
    } else if clear.template.zero_image() != 0 {
        (
            String::new(),
            format!("0x{:08x} | ", clear.template.zero_image()),
        )
    } else {
        (String::new(), String::new())
    };
    let write = clear.write(
        entity,
        site.owner,
        &format!("{keep}snapshot.0{consumed_bits}"),
        events | consumed_mask,
    )?;
    doc(
        body,
        &format!(
            "Sample `{}` once, keeping the events `{}` acknowledges",
            snapshot.status, snapshot.clear
        ),
        &snapshot.status,
        &snapshot.sources,
    );
    let method = names::snake(&snapshot.name);
    let reached = if site.owner.shared() { "" } else { "mut " };
    line(
        body,
        format_args!(
            "#[inline]\npub fn sample_{method}(&self) -> {token} {{\n{token}({read} & {token}::EVENTS)\n}}\n\n\
         /// Acknowledge exactly the sampled events{}: one to each such bit of\n\
         /// `{}`, zero to every other bit.\n\
         #[inline]\npub fn acknowledge_{method}(&{reached}self, snapshot: {token}{consumed_parameter}) {{\n{kept}{write};\n}}\n",
            if consumed.is_empty() {
                ""
            } else {
                " and the consumed one"
            },
            snapshot.clear
        ),
    );
    Ok(())
}

/// A byte that a shared owner with a hart's proof stores whole, in any element of an array it holds.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct StoredImage {
    /// The name of its method.
    pub name: String,
    /// The array, by its template's name (`IP%s`).
    pub register: String,
    pub value: u32,
    pub sources: Vec<String>,
}

/// A shared owner of a hart's own copy of its words, as its stores are rendered.
#[derive(Clone, Copy)]
pub struct Proven<'a> {
    /// What an error names.
    pub entity: &'a str,
    /// Whose words it holds: an instance or a type.
    pub of: &'a str,
    /// The words it holds.
    pub owned: &'a BTreeSet<Offset>,
    /// The type of the proof that the code runs on a hart, generic over the hart.
    pub proof: &'a str,
}

/// The stores of `owner`: its `images`, the only ones it has, each of a whole byte of an array it holds, through
/// `&self`, taking the proof of the hart whose copy of the words the owner is (`proof<H>`). It has no read and no
/// other store.
///
/// # Errors
///
/// It has no image, or one that is no whole byte of an array it holds whole.
pub fn render_proven_images<'i>(
    body: &mut String,
    output: &mut String,
    plan: &TypePlan<'_>,
    owner: Proven<'_>,
    images: impl Iterator<Item = &'i StoredImage>,
) -> Result<(), Error> {
    let proof = owner.proof;
    let of = owner.of;
    let mut rendered = false;
    for image in images {
        let name = image.name.as_str();
        let template = plan
            .templates
            .iter()
            .find(|template| template.key == image.register)
            .ok_or_else(|| {
                Error::new(
                    name,
                    format!("{} is no register of the part's type", image.register),
                )
            })?;
        let (Some((offset, stride, count)), 8) = (template.array, bits(template.width)) else {
            return Err(Error::new(
                name,
                "a shared part with a hart's proof stores whole bytes of an array it holds",
            ));
        };
        if !template
            .elements
            .iter()
            .all(|element| owner.owned.contains(&element.offset))
        {
            return Err(Error::new(
                name,
                format!(
                    "{} holds only some elements of {}",
                    owner.entity, image.register
                ),
            ));
        }
        if image.value > 0xff {
            return Err(Error::new(name, "a byte's image is a byte"));
        }
        let constant = format!("{}_IMAGE", names::snake(name).to_ascii_uppercase());
        doc(
            output,
            "The stored byte image",
            &format!("{of}.{}", image.register),
            &image.sources,
        );
        line(
            output,
            format_args!("pub const {constant}: u32 = 0x{:02x};\n", image.value),
        );
        doc(
            body,
            &format!(
                "Store the whole byte `0x{:02x}`, undeclared bits included, in element `index`, on hart `H`'s copy",
                image.value
            ),
            &format!("{of}.{}", image.register),
            &image.sources,
        );
        line(
            body,
            format_args!(
                "#[inline(always)]\npub fn {}(&self, index: oer_portable_values_bounded::Index<{count}>, _hart: &{proof}<H>) {{\n\
                 self.0.write_byte_shared_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index, {constant});\n}}\n",
                names::ident(name)
            ),
        );
        rendered = true;
    }
    if rendered {
        Ok(())
    } else {
        Err(Error::new(
            owner.entity,
            "a shared part with a hart's proof stores through its fixed images and has none",
        ))
    }
}
