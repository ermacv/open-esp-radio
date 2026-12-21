//! The shape every space of 8-bit registers by index renders in, whatever
//! carries it: a module per register with its byte's `ADDRESS`, each
//! field's width, greatest image and constant, and each field's named
//! values as its dictionary. The transport's renderer (`analog`,
//! `command_port`) gives each register's address expression.

use std::{collections::BTreeMap, fmt::Write as _};

use super::{Error, names};
use oer_portable_bounded::{Index, Length};

use crate::chip_model::{BlockType, ChipModel, Location, Register, Value, bits, parse_bits};

/// The registers of `instance`, of type `block`, each a module in
/// `output` named in `modules`. `address` answers a register's address
/// expression from its template and location, or nothing for a location
/// that is not its transport's; the register is then skipped.
pub(super) fn render_registers(
    output: &mut String,
    model: &ChipModel,
    (instance, block): (&str, &BlockType),
    modules: &mut BTreeMap<String, String>,
    mut address: impl FnMut(&Register, Location) -> Result<Option<String>, Error>,
) -> Result<(), Error> {
    let prefix = names::block_prefix(block);
    for register in model
        .registers()
        .iter()
        .filter(|register| register.instance == instance)
    {
        let entity = register.identity.as_str();
        let template = block
            .templates
            .get(&register.key)
            .ok_or_else(|| Error::new(entity, "its template is not in its type"))?;
        let Some(address) = address(template, register.location)? else {
            continue;
        };
        let register_module = names::ident(&names::snake(names::strip(&register.key, &prefix)));
        if let Some(other) = modules.insert(register_module.clone(), entity.to_owned()) {
            return Err(Error::new(
                entity,
                format!("its module `{register_module}` is also {other}'s"),
            ));
        }
        let _ = writeln!(
            output,
            "/// `{}`.\npub mod {register_module} {{\nuse super::super::{{Address, Field}};\n\n\
             /// The register's byte.\n///\n/// SOURCE: {}.\n\
             pub const ADDRESS: Address = {address};\n",
            register.key,
            register.review.sources.join(", "),
        );
        let mut field_names = BTreeMap::from([("ADDRESS".to_owned(), entity.to_owned())]);
        for field in &register.fields {
            let field_constant = constant(names::strip(&field.name, &prefix));
            let maximum = u32::MAX >> (32 - bits(field.width));
            let _ = writeln!(
                output,
                "/// Width of `{}`.\npub const {field_constant}_WIDTH: u32 = {};\n/// Greatest field image.\npub const {field_constant}_MAX: u8 = {maximum};",
                field.name,
                bits(field.width)
            );
            let doc = format!("SOURCE: {}.", field.review.sources.join(", "));
            if field.values.is_empty() {
                push_field(
                    output,
                    &mut field_names,
                    &format!("{entity}.{}", field.name),
                    &field_constant,
                    &doc,
                    (&address, (field.low, field.width)),
                    None,
                )?;
            } else {
                let dictionary = names::camel(&field_constant);
                render_dictionary(
                    output,
                    (&field.identity, &field.name),
                    &field.values,
                    &field.review.sources,
                    (&dictionary, bits(field.width)),
                )?;
                push_field(
                    output,
                    &mut field_names,
                    &format!("{entity}.{}", field.name),
                    &field_constant,
                    &doc,
                    (&address, (field.low, field.width)),
                    Some(&dictionary),
                )?;
            }
        }
        for view in &template.views {
            let (low, width) =
                parse_bits(&view.bits).map_err(|error| Error::new(entity, format!("{error:?}")))?;
            push_field(
                output,
                &mut field_names,
                &format!("{entity}.{}", view.name),
                &constant(names::strip(&view.name, &prefix)),
                &format!(
                    "A subrange of `{}`; SOURCE: {}.",
                    view.field,
                    view.sources.join(", ")
                ),
                (&address, (low, width)),
                None,
            )?;
        }
        output.push_str("}\n\n");
    }
    Ok(())
}

/// An upper snake constant name of a model name; one starting with a
/// digit takes a leading `_`.
fn constant(name: &str) -> String {
    let constant = names::snake(name).to_ascii_uppercase();
    if constant.starts_with(|character: char| character.is_ascii_digit()) {
        format!("_{constant}")
    } else {
        constant
    }
}

/// A field's constant: its bits of its byte, and when the field has named
/// values, the field typed with their `dictionary`, which the PAC refuses
/// to build when the dictionary is not the field's width.
fn push_field(
    output: &mut String,
    seen: &mut BTreeMap<String, String>,
    entity: &str,
    name: &str,
    doc: &str,
    (address, (low, width)): (&str, (Index<32>, Length<32>)),
    dictionary: Option<&str>,
) -> Result<(), Error> {
    if let Some(other) = seen.insert(name.to_owned(), entity.to_owned()) {
        return Err(Error::new(
            entity,
            format!("its constant `{name}` is also {other}'s"),
        ));
    }
    let new = format!(
        "<Field>::new({address}, {}, {low})",
        low.to_u32() + bits(width) - 1,
        low = low.to_u32(),
    );
    match dictionary {
        None => {
            let _ = writeln!(
                output,
                "/// {doc}\npub const {name}: Field = match {new} {{\n\
                 Some(field) => field,\nNone => panic!(\"the model's field lies in its byte\"),\n}};"
            );
        }
        Some(dictionary) => {
            let _ = writeln!(
                output,
                "/// {doc} Its values are [`{dictionary}`]'s.\npub const {name}: Field<{dictionary}> = match {new} {{\n\
                 Some(field) => match field.typed() {{\nSome(field) => field,\n\
                 None => panic!(\"the dictionary is the field's width\"),\n}},\n\
                 None => panic!(\"the model's field lies in its byte\"),\n}};"
            );
        }
    }
    Ok(())
}

/// A field's named values as their dictionary: an enum of the values, its
/// width, and each value's code built in a const block, which refuses to
/// build a code wider than the field. No `u8` image stands beside it.
/// A value without sources of its own cites the field's.
fn render_dictionary(
    output: &mut String,
    (identity, name): (&str, &str),
    values: &[Value],
    field_sources: &[String],
    (dictionary, width): (&str, u32),
) -> Result<(), Error> {
    let _ = writeln!(
        output,
        "/// The named values of `{name}`.\n#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\npub enum {dictionary} {{"
    );
    let mut variants = BTreeMap::new();
    for value in values {
        let variant = names::camel(&value.name);
        if !names::valid(&variant)
            || variant.starts_with(|character: char| character.is_ascii_digit())
        {
            return Err(Error::new(
                identity,
                format!("its value `{}` names no Rust variant", value.name),
            ));
        }
        if variants.insert(variant.clone(), value).is_some() {
            return Err(Error::new(
                identity,
                format!("two of its values are the variant `{variant}`"),
            ));
        }
        let sources = if value.sources.is_empty() {
            field_sources
        } else {
            &value.sources
        };
        if let Some(description) = &value.description {
            names::push_doc(output, description, "");
            output.push_str("///\n");
        }
        let _ = writeln!(
            output,
            "/// Code {}. SOURCE: {}.\n{variant},",
            value.value,
            sources.join(", ")
        );
    }
    let _ = writeln!(
        output,
        "}}\n\nimpl oer_chips_family_registers_byte_registers::Dictionary for {dictionary} {{\n\
         const WIDTH: u8 = {width};\n}}\n\nimpl {dictionary} {{\n\
         /// The value's code, which fits its field.\n\
         pub const fn code(self) -> oer_chips_family_registers_byte_registers::Code<Self> {{\nmatch self {{"
    );
    for (variant, value) in &variants {
        let _ = writeln!(
            output,
            "Self::{variant} => const {{\nmatch oer_chips_family_registers_byte_registers::Code::new({}) {{\n\
             Some(code) => code,\nNone => panic!(\"the model's value fits its field\"),\n}}\n}},",
            value.value
        );
    }
    output.push_str("}\n}\n}\n\n");
    Ok(())
}

#[cfg(test)]
mod tests;
