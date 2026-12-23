//! The policy items a field accessor cannot express, rendered on the owner
//! of the part the policy gives them to:
//!
//! - a fixed image marked `whole-word` (the vendor's store of a whole word,
//!   undeclared and read-only bits included), and each step of a fixed
//!   sequence, one method per image; the HAL orders the steps;
//! - a fixed image acknowledging write-one-to-clear events with its proof:
//!   the enable word it masks first (`masks`) or the event the caller
//!   consumed (`consumed-event`);
//! - a fixed configuration of a readable hardware-updated word that has no
//!   generic modify accessor, preserving undeclared and read-only lanes;
//! - an interrupt snapshot: a status word sampled into an affine token and
//!   acknowledged, exactly as sampled, in its clear word;
//! - a write from zero storing sourced `whole-word-bits` beside its fields;
//! - a field-or-modify of a pointer field: the vendor's OR of a typed
//!   reference's image into a fresh read;
//! - a partition image read: on each part of the partition, a read-only
//!   diagnostic image of the part's readable, side-effect-free words, raw.
//! - a sourced zero publication to a read-observed word, without a load.
//!
//! Every other write is a sequence of field accessors and belongs to the
//! HAL: the policy keeps no record of it. A fixed image of none of the forms
//! above renders nothing and is refused; the loader refuses the other
//! kinds' such records, or their types cannot write them.

use std::fmt::Write as _;

use oer_build_registers_shape::{
    Error,
    mmio::{
        FieldClass, bits,
        forms::{self, Site, doc},
        render::{TypePlan, without},
    },
    names::{self, push_doc},
};

use super::owners::Owner;
use crate::chip_policy::ChipPolicy;

/// The stores of a shared part with a hart's proof: its fixed images, the
/// only stores it has, each of a whole byte of an array it holds, through
/// `&self`, taking the proof of the hart whose copy of the words the owner
/// is (`proof<H>`). The part has no read and no other store.
fn render_proven_images(
    body: &mut String,
    output: &mut String,
    plan: &TypePlan<'_>,
    owner: &Owner<'_>,
    policy: &ChipPolicy,
    proof: &str,
) -> Result<(), Error> {
    let file = policy.file();
    let entity = format!("{}.{}", owner.partition, owner.name());
    let mut rendered = 0;
    for image in file
        .fixed_register_images
        .iter()
        .filter(|image| policy.owner(&image.name) == Some(owner.id))
    {
        let name = image.name.as_str();
        let key = image
            .register
            .split_once('.')
            .map_or(image.register.as_str(), |(_, key)| key);
        let template = plan
            .templates
            .iter()
            .find(|template| template.key == key)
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
            .all(|element| owner.words.owned.contains(&element.offset))
        {
            return Err(Error::new(
                name,
                format!(
                    "{} holds only some elements of {}",
                    owner.name(),
                    image.register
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
            &image.register,
            &image.sources,
        );
        let _ = writeln!(
            output,
            "pub const {constant}: u32 = 0x{:02x};\n",
            image.value
        );
        doc(
            body,
            &format!(
                "Store the whole byte `0x{:02x}`, undeclared bits included, in element `index`, on hart `H`'s copy",
                image.value
            ),
            &image.register,
            &image.sources,
        );
        let _ = writeln!(
            body,
            "#[inline(always)]\npub fn {}(&self, index: oer_portable_values_bounded::Index<{count}>, _hart: &{proof}<H>) {{\n\
             self.0.write_byte_shared_indexed::<0x{offset:x}, 0x{stride:x}, {count}>(index, {constant});\n}}\n",
            names::ident(name)
        );
        rendered += 1;
    }
    if rendered == 0 {
        return Err(Error::new(
            &entity,
            "a shared part with a hart's proof stores through its fixed images and has none",
        ));
    }
    Ok(())
}

pub(super) fn render(
    body: &mut String,
    output: &mut String,
    site: &Site<'_, '_, '_>,
    owner: &Owner<'_>,
    policy: &ChipPolicy,
) -> Result<(), Error> {
    let file = policy.file();
    let mine = |name: &str| policy.owner(name) == Some(owner.id);
    if let Some(proof) = &owner.part.hart_proof {
        return render_proven_images(body, output, site.plan, owner, policy, proof);
    }
    for zero in file
        .zero_register_writes
        .iter()
        .filter(|zero| mine(&zero.name))
    {
        forms::render_zero(body, site, zero)?;
    }
    for image in file
        .fixed_register_images
        .iter()
        .filter(|image| mine(&image.name))
    {
        let entity = image.name.as_str();
        let target = site.target(entity, &image.register)?;
        let configuration = !image.whole_word
            && image.masks.is_none()
            && image.consumed_event.is_none()
            && target.template.readable()
            && !target.template.modifiable()
            && target.template.fields.iter().any(|field| {
                matches!(
                    field.class,
                    FieldClass::HardwareWritten | FieldClass::SelfClearing
                )
            });
        // Any other image is a write of the word's fields, which the
        // generic accessors express: the policy keeps no record that
        // renders nothing.
        if !(configuration
            || image.whole_word
            || image.masks.is_some()
            || image.consumed_event.is_some())
        {
            return Err(Error::new(
                entity,
                "a fixed image of fields the word's accessors write renders nothing",
            ));
        }
        if target
            .template
            .fields
            .iter()
            .any(|field| field.pointer.is_some() && field.mask() & image.value != 0)
        {
            return Err(Error::new(entity, "a fixed image sets an address field"));
        }
        let declared = target
            .template
            .fields
            .iter()
            .fold(0, |bits, field| bits | field.mask());
        let preserve_w1c_reserved = !image.whole_word
            && declared != u32::MAX
            && !target.template.fields.is_empty()
            && target
                .template
                .fields
                .iter()
                .all(|field| field.class == FieldClass::WriteOneToClear);
        let constant = format!("{}_IMAGE", names::snake(entity).to_ascii_uppercase());
        doc(
            output,
            "The fixed policy image, before preservation of other lanes",
            &image.register,
            &image.sources,
        );
        let _ = writeln!(
            output,
            "pub const {constant}: u32 = 0x{:08x};\n",
            image.value
        );
        let value = if preserve_w1c_reserved {
            // The fixed W1C set does not come from a status sample. Read
            // only to preserve undeclared bits, as affine ack does.
            let read = target.read(entity, site.owner)?;
            format!("{} | {constant}", without(&read, declared))
        } else if configuration {
            let mask = target
                .template
                .fields
                .iter()
                .filter(|field| {
                    !matches!(
                        field.class,
                        FieldClass::ReadOnly | FieldClass::DebugOnly | FieldClass::Unknown
                    )
                })
                .fold(0, |mask, field| mask | field.mask());
            let read = target.read(entity, site.owner)?;
            format!("{} | {constant}", without(&read, mask))
        } else {
            constant
        };
        let write = target.write(entity, site.owner, &value, image.value)?;
        // A masks proof disables the acknowledged sources first, whether or
        // not the image is a whole word.
        let mut masking = String::new();
        if let Some(masks) = &image.masks {
            let enable = site.target(entity, masks)?;
            if !enable.template.modifiable() {
                return Err(Error::new(
                    entity,
                    format!("its enable word {masks} is not read and written back"),
                ));
            }
            let zero = enable.template.write_zero() | image.value;
            if zero == u32::MAX {
                let cleared = enable.write(entity, site.owner, "0", u32::MAX)?;
                let _ = writeln!(masking, "{cleared};");
            } else {
                let read = enable.read(entity, site.owner)?;
                let cleared = enable.write(entity, site.owner, &without("bits", zero), u32::MAX)?;
                let _ = writeln!(masking, "let bits = {read};\n{cleared};");
            }
        }
        let summary = match (image.whole_word, &image.masks) {
            (true, None) => format!(
                "Write the vendor's whole-word image `0x{:08x}`, undeclared bits included",
                image.value
            ),
            (true, Some(masks)) => format!(
                "Mask the sources of `0x{:08x}` in `{masks}`, keeping every other bit, then write the vendor's whole-word image, undeclared bits included",
                image.value
            ),
            (false, Some(masks)) => format!(
                "Mask the sources of `0x{:08x}` in `{masks}`, keeping every other bit, then acknowledge them",
                image.value
            ),
            (false, None) if configuration => format!(
                "Apply the fixed configuration `0x{:08x}`, preserving undeclared and read-only bits",
                image.value
            ),
            (false, None) => format!("Acknowledge the consumed events `0x{:08x}`", image.value),
        };
        doc(body, &summary, &image.register, &image.sources);
        if let Some(reason) = &image.consumed_event {
            body.push_str("///\n/// The caller consumed these events:\n");
            push_doc(body, reason, "");
        }
        let _ = writeln!(
            body,
            "#[inline]\npub fn {}(&mut self) {{\n{masking}{write};\n}}\n",
            names::ident(&image.name)
        );
    }
    for modify in file
        .field_or_modifies
        .iter()
        .filter(|modify| mine(&modify.name))
    {
        render_pointer_or(body, site, modify)?;
    }
    for sequence in file
        .fixed_register_sequences
        .iter()
        .filter(|sequence| mine(&sequence.name))
    {
        forms::render_sequence(body, site, sequence)?;
    }
    for snapshot in file
        .interrupt_snapshots
        .iter()
        .filter(|snapshot| mine(&snapshot.name))
    {
        forms::render_snapshot(body, output, site, snapshot)?;
    }
    for read in file
        .partition_image_reads
        .iter()
        .filter(|read| read.partition == owner.partition)
    {
        render_partition_image(body, site.plan, owner, read);
    }
    for write in file
        .zero_based_field_writes
        .iter()
        .filter(|write| mine(&write.name))
    {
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
                .ok_or_else(|| {
                    Error::new(entity, format!("{reference} is no field a write sets"))
                })?;
            let parameter = field.method();
            let _ = write!(
                parameters,
                ", {parameter}: {}",
                field.write_type(Some(&target.template.module()))
            );
            let _ = write!(image, " | {}", field.positioned_of(&parameter));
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
        let _ = writeln!(
            body,
            "#[inline]\npub fn {}(&mut self{parameters}) {{\n{call};\n}}\n",
            names::ident(&write.name)
        );
    }
    Ok(())
}

/// The part's share of a partition image read: each word the part holds
/// whose read has a value and changes nothing, ascending by offset, read
/// whole (undeclared and reserved lanes included) as a diagnostic of the
/// hardware, with no field decoding. A word the part only observes is its
/// owner's.
fn render_partition_image(
    body: &mut String,
    plan: &TypePlan<'_>,
    owner: &Owner<'_>,
    read: &crate::chip_policy::PartitionImageRead,
) {
    let offsets = owner
        .words
        .owned
        .iter()
        .copied()
        .filter(|offset| {
            plan.element(*offset)
                .is_some_and(|(template, _)| template.readable())
        })
        .collect::<Vec<_>>();
    let constant = names::ident(&read.name).to_uppercase();
    let list = offsets
        .iter()
        .map(|offset| format!("0x{offset:x}"))
        .collect::<Vec<_>>()
        .join(", ");
    let arms = offsets
        .iter()
        .enumerate()
        .map(|(index, offset)| format!("{index} => Some(self.0.read::<0x{offset:x}>()),\n"))
        .collect::<String>();
    // A part with no readable word answers `None` for every index.
    let (index, lookup) = if offsets.is_empty() {
        ("_index", "None".to_owned())
    } else {
        ("index", format!("match index {{\n{arms}_ => None,\n}}"))
    };
    let sources = read.sources.join(", ");
    let _ = writeln!(
        body,
        "/// The block offsets of the part's words in the `{name}` diagnostic\n\
         /// image, ascending.\n\
         pub const {constant}_OFFSETS: [u32; {len}] = [{list}];\n\n\
         /// Read word `index` of the part's `{name}` diagnostic image: the\n\
         /// readable words without a read side effect, at\n\
         /// [`Self::{constant}_OFFSETS`], whole and undecoded; `None` past\n\
         /// its end.\n///\n/// SOURCE: {sources}.\n\
         pub fn {method}(&self, {index}: usize) -> Option<u32> {{\n{lookup}\n}}\n",
        name = read.name,
        len = offsets.len(),
        method = names::ident(&read.name),
    );
}

/// A field-or-modify of one pointer field from input bit zero, with
/// neither domain nor value (the policy proves it takes a typed
/// reference's image): the vendor's OR of that image into a fresh read,
/// which a field accessor, replacing the field, cannot express.
fn render_pointer_or(
    body: &mut String,
    site: &Site<'_, '_, '_>,
    modify: &crate::chip_policy::FieldOrModify,
) -> Result<(), Error> {
    let entity = modify.name.as_str();
    let Some((register, name)) = modify.field.rsplit_once('.') else {
        return Err(Error::new(entity, "it names no field"));
    };
    let target = site.target(entity, register)?;
    let field = target
        .template
        .fields
        .iter()
        .find(|field| field.field.name == name)
        .filter(|field| field.pointer.is_some() && field.setter())
        .ok_or_else(|| {
            Error::new(
                entity,
                format!("{} is no pointer field a write sets", modify.field),
            )
        })?;
    if !target.template.modifiable() {
        return Err(Error::new(
            entity,
            format!("{register} is not read and written back"),
        ));
    }
    let read = target.read(entity, site.owner)?;
    let zero = target.template.write_zero();
    let kept = if zero == 0 {
        read
    } else {
        without(&read, zero)
    };
    let write = target.write(
        entity,
        site.owner,
        &format!("{kept} | {}", field.positioned()),
        field.mask(),
    )?;
    doc(
        body,
        &format!(
            "OR the image of `value` into `{}` of a fresh read; every other bit keeps\n/// the value read, every write-trigger field is zero",
            field.field.name
        ),
        register,
        &modify.sources,
    );
    if field.write_type(Some(&target.template.module())) == "bool" {
        return Err(Error::new(
            &modify.name,
            "an OR of one bit has no `bool` argument: it needs the pair and the value form",
        ));
    }
    let _ = writeln!(
        body,
        "#[inline]\npub fn {}(&mut self, value: {}) {{\n{write};\n}}\n",
        names::ident(&modify.name),
        field.write_type(Some(&target.template.module()))
    );
    Ok(())
}
