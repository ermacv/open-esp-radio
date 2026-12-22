//! The shape every space of 8-bit registers by index renders in, whatever
//! carries it: a module per register with its byte's `ADDRESS`, each
//! field's width, greatest image and constant, and each field's named
//! values as its dictionary. The transport's renderer gives each
//! register's address expression.

use std::collections::BTreeMap;

use oer_portable_values_bounded::{Index, Length};
use serde::Deserialize;

use crate::{Error, bits::count as bits, names};

/// One named value of a field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Value {
    pub name: String,
    pub value: u32,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// One field of a byte register.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Field {
    /// The field's whole name, for errors: `INSTANCE.REGISTER.FIELD`.
    pub identity: String,
    pub name: String,
    pub low: Index<32>,
    pub width: Length<32>,
    pub values: Vec<Value>,
    pub sources: Vec<String>,
    /// What the field's documentation says before its sources.
    pub description: Option<String>,
}

/// A named subrange of a field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct View {
    pub name: String,
    pub field: String,
    pub low: Index<32>,
    pub width: Length<32>,
    pub sources: Vec<String>,
}

/// One byte register: its key in its type, its whole name, the Rust
/// expression of its address, its sources, fields and views.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Register {
    pub key: String,
    pub identity: String,
    pub address: String,
    pub sources: Vec<String>,
    pub fields: Vec<Field>,
    pub views: Vec<View>,
}

/// `registers`, each a module in `output` named in `modules`, their names
/// without `prefix`. The module that holds them defines `Address` and
/// `Field` (`oer_portable_values_byte_registers`'s index and field).
///
/// # Errors
///
/// Two registers or constants share a name, or a dictionary names no Rust
/// variant.
pub fn render_registers(
    output: &mut String,
    prefix: &str,
    registers: &[Register],
    modules: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    for register in registers {
        let entity = register.identity.as_str();
        let address = register.address.as_str();
        let register_module = names::ident(&names::snake(names::strip(&register.key, prefix)));
        if let Some(other) = modules.insert(register_module.clone(), entity.to_owned()) {
            return Err(Error::new(
                entity,
                format!("its module `{register_module}` is also {other}'s"),
            ));
        }
        crate::line(
            output,
            format_args!(
                "/// `{}`.\npub mod {register_module} {{\nuse super::super::{{Address, Field}};\n\n\
             /// The register's byte.\n///\n/// SOURCE: {}.\n\
             pub const ADDRESS: Address = {address};\n",
                register.key,
                register.sources.join(", "),
            ),
        );
        let mut field_names = BTreeMap::from([("ADDRESS".to_owned(), entity.to_owned())]);
        for field in &register.fields {
            let field_constant = constant(names::strip(&field.name, prefix));
            let maximum = u32::MAX
                .checked_shr(32_u32.saturating_sub(bits(field.width)))
                .unwrap_or(0);
            crate::line(
                output,
                format_args!(
                    "/// Width of `{}`.\npub const {field_constant}_WIDTH: u32 = {};\n/// Greatest field image.\npub const {field_constant}_MAX: u8 = {maximum};",
                    field.name,
                    bits(field.width)
                ),
            );
            let doc = format!("SOURCE: {}.", field.sources.join(", "));
            if let Some(description) = &field.description {
                names::push_doc(output, description, "");
                output.push_str("///\n");
            }
            if field.values.is_empty() {
                push_field(
                    output,
                    &mut field_names,
                    &format!("{entity}.{}", field.name),
                    &field_constant,
                    &doc,
                    (address, (field.low, field.width)),
                    None,
                )?;
            } else {
                let dictionary = names::camel(&field_constant);
                render_dictionary(
                    output,
                    (&field.identity, &field.name),
                    &field.values,
                    &field.sources,
                    (&dictionary, bits(field.width)),
                )?;
                push_field(
                    output,
                    &mut field_names,
                    &format!("{entity}.{}", field.name),
                    &field_constant,
                    &doc,
                    (address, (field.low, field.width)),
                    Some(&dictionary),
                )?;
            }
        }
        for view in &register.views {
            push_field(
                output,
                &mut field_names,
                &format!("{entity}.{}", view.name),
                &constant(names::strip(&view.name, prefix)),
                &format!(
                    "A subrange of `{}`; SOURCE: {}.",
                    view.field,
                    view.sources.join(", ")
                ),
                (address, (view.low, view.width)),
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
        low.to_u32().saturating_add(bits(width)).saturating_sub(1),
        low = low.to_u32(),
    );
    match dictionary {
        None => {
            crate::line(
                output,
                format_args!(
                    "/// {doc}\npub const {name}: Field = match {new} {{\n\
                 Some(field) => field,\nNone => panic!(\"the model's field lies in its byte\"),\n}};"
                ),
            );
        }
        Some(dictionary) => {
            crate::line(
                output,
                format_args!(
                    "/// {doc} Its values are [`{dictionary}`]'s.\npub const {name}: Field<{dictionary}> = match {new} {{\n\
                 Some(field) => match field.typed() {{\nSome(field) => field,\n\
                 None => panic!(\"the dictionary is the field's width\"),\n}},\n\
                 None => panic!(\"the model's field lies in its byte\"),\n}};"
                ),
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
    crate::line(
        output,
        format_args!(
            "/// The named values of `{name}`.\n#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\npub enum {dictionary} {{"
        ),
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
        crate::line(
            output,
            format_args!(
                "/// Code {}. SOURCE: {}.\n{variant},",
                value.value,
                sources.join(", ")
            ),
        );
    }
    crate::line(
        output,
        format_args!(
            "}}\n\nimpl oer_portable_values_byte_registers::Dictionary for {dictionary} {{\n\
         const WIDTH: u8 = {width};\n}}\n\nimpl {dictionary} {{\n\
         /// The value's code, which fits its field.\n\
         pub const fn code(self) -> oer_portable_values_byte_registers::Code<Self> {{\nmatch self {{"
        ),
    );
    for (variant, value) in &variants {
        crate::line(
            output,
            format_args!(
                "Self::{variant} => const {{\nmatch oer_portable_values_byte_registers::Code::new({}) {{\n\
             Some(code) => code,\nNone => panic!(\"the model's value fits its field\"),\n}}\n}},",
                value.value
            ),
        );
    }
    output.push_str("}\n}\n}\n\n");
    Ok(())
}

#[cfg(test)]
mod tests;
