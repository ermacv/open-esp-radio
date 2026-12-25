//! The named codes of a layout's fields: one enum a field, as a register's field has, in the
//! module of its layout and its unit (`rx_header::rate::Rate`).

use super::{LayoutField, LayoutUnit, MemoryLayout, Result, sources_line};
use crate::{
    Error,
    bits::storage,
    mmio::render::{Values, named, render_values},
    names,
};

/// The codes of one field.
pub(super) struct Codes<'f> {
    values: Values,
    /// The enum, from the module of the layouts.
    path: String,
    unit: &'f LayoutUnit,
    field: &'f LayoutField,
}

/// The codes of `field`, if it names any.
pub(super) fn of<'f>(
    layout: &MemoryLayout,
    unit: &'f LayoutUnit,
    field: &'f LayoutField,
) -> Result<Option<Codes<'f>>> {
    if field.values.is_empty() {
        return Ok(None);
    }
    let entity = format!("{}.{}.{}", layout.name, unit.name, field.name);
    let (variants, complete) = named(
        &entity,
        field.width,
        field
            .values
            .iter()
            .map(|value| (value.name.as_str(), value.value, &value.description)),
    )
    .map_err(|error| Error::new("layouts", error))?;
    let name = names::camel(&field.name);
    Ok(Some(Codes {
        path: format!("{}::{}::{name}", module(&layout.name), module(&unit.name)),
        values: Values {
            name,
            variants,
            complete,
            shared: false,
            chip: false,
        },
        unit,
        field,
    }))
}

fn module(name: &str) -> String {
    names::ident(&names::snake(name))
}

/// The enums of every field that names codes.
pub(super) fn render(output: &mut String, layouts: &[MemoryLayout]) -> Result<()> {
    for layout in layouts {
        let mut units = String::new();
        for unit in &layout.units {
            let mut enums = String::new();
            for field in &unit.fields {
                let Some(codes) = of(layout, unit, field)? else {
                    continue;
                };
                let entity = format!("{}.{}.{}", layout.name, unit.name, field.name);
                if let Some(line) = sources_line(&layout.review, &entity) {
                    crate::line(&mut enums, format_args!("/// {line}\n///"));
                }
                render_values(
                    &mut enums,
                    &format!("`{entity}`"),
                    &codes.values,
                    super::ones(field.width),
                    None,
                );
                codes.render_from(&mut enums);
            }
            if !enums.is_empty() {
                crate::line(
                    &mut units,
                    format_args!(
                        "/// The named codes of `{}.{}`.\npub mod {} {{\n{enums}}}\n",
                        layout.name,
                        unit.name,
                        module(&unit.name)
                    ),
                );
            }
        }
        if !units.is_empty() {
            crate::line(
                output,
                format_args!(
                    "/// The named codes of `{}`.\npub mod {} {{\n{units}}}\n",
                    layout.name,
                    module(&layout.name)
                ),
            );
        }
    }
    Ok(())
}

impl Codes<'_> {
    /// Whether every value of the field is named.
    pub(super) const fn complete(&self) -> bool {
        self.values.complete
    }

    /// The type a setter of the field's number takes, and a named code as it.
    fn number(&self) -> (String, String) {
        let code = "value.bits().get()";
        if self.field.width == 1 {
            return ("bool".to_owned(), format!("{code} != 0"));
        }
        let storage = storage(self.field.width);
        let width = storage.trim_start_matches('u');
        let bounded = format!(
            "oer_portable_values_bounded::bits::U{width}::<{}>",
            self.field.width
        );
        let cut = if storage == "u32" {
            "field"
        } else {
            "field_u32"
        };
        let number = format!("{bounded}::{cut}::<0>({code})");
        if self.field.width.to_string() == width {
            (storage.to_owned(), format!("{number}.get()"))
        } else {
            (bounded.replace("::<", "<"), number)
        }
    }

    /// The code of an open field that the CPU writes, as the number its setter
    /// takes.
    fn render_from(&self, output: &mut String) {
        if self.values.complete || !self.field.is_cpu_written() {
            return;
        }
        let (number, converted) = self.number();
        let name = &self.values.name;
        crate::line(
            output,
            format_args!(
                "/// A named code of the field, written as the field's number.\n\
                 impl From<{name}> for {number} {{\n\
                 #[inline]\nfn from(value: {name}) -> Self {{\n{converted}\n}}\n}}\n"
            ),
        );
    }

    /// The field read as its code: the code where every value has a name, and
    /// otherwise the code if it is one, beside the number.
    pub(super) fn render_getter(&self, output: &mut String, stem: &str) {
        let path = &self.path;
        let word = if self.unit.bits() == 32 {
            "self.0"
        } else {
            "self.0 as u32"
        };
        if self.values.complete {
            crate::line(
                output,
                format_args!(
                    "    pub const fn {stem}(self) -> {path} {{\n\
                     {path}::from_field(oer_portable_values_bounded::bits::U32::<{}>::field::<{}>({word}).get())\n}}\n",
                    self.field.width, self.field.low
                ),
            );
        } else {
            crate::line(
                output,
                format_args!(
                    "///\n/// As its named code, if it is one.\n    pub const fn {stem}_variant(self) -> Option<{path}> {{\n\
                     {path}::from_bits(oer_portable_values_bounded::bits::U32::<{}>::field::<{}>({word}))\n}}\n",
                    self.field.width, self.field.low
                ),
            );
        }
    }

    /// The setter of a field whose every value has a name.
    pub(super) fn render_builder(&self, output: &mut String, stem: &str, of: &str) {
        let unit = self.unit.bits();
        let cut = if unit == 32 { "field" } else { "field_u32" };
        crate::line(
            output,
            format_args!(
                "    /// This value with `{}` set to `value`.\n\
                 pub const fn with_{stem}(self, value: {}) -> Self {{\n\
                 {of}(oer_portable_values_bounded::bits::U{unit}::<{}>::{cut}::<0>(value.bits().get()).place::<{}>(self.0))\n}}\n",
                self.field.name, self.path, self.field.width, self.field.low
            ),
        );
    }
}
