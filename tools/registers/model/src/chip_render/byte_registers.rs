//! A chip's byte registers in the shape's render
//! (`oer_tools_registers_shape::byte_registers`): each register of one
//! instance, its address expression the transport's.

use std::collections::BTreeMap;

use oer_tools_registers_shape::byte_registers::{self as shape, View};

use super::{Error, names};

use crate::chip_model::{BlockType, ChipModel, Location, Register, parse_bits};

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
    let mut registers = Vec::new();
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
        let mut views = Vec::with_capacity(template.views.len());
        for view in &template.views {
            let (low, width) =
                parse_bits(&view.bits).map_err(|error| Error::new(entity, format!("{error:?}")))?;
            views.push(View {
                name: view.name.clone(),
                field: view.field.clone(),
                low,
                width,
                sources: view.sources.clone(),
            });
        }
        registers.push(shape::Register {
            key: register.key.clone(),
            identity: register.identity.clone(),
            address,
            sources: register.review.sources.clone(),
            fields: register
                .fields
                .iter()
                .map(|field| shape::Field {
                    identity: field.identity.clone(),
                    name: field.name.clone(),
                    low: field.low,
                    width: field.width,
                    values: field
                        .values
                        .iter()
                        .map(|value| shape::Value {
                            name: value.name.clone(),
                            value: value.value,
                            sources: value.sources.clone(),
                            description: value.description.clone(),
                        })
                        .collect(),
                    sources: field.review.sources.clone(),
                    description: None,
                })
                .collect(),
            views,
        });
    }
    shape::render_registers(output, &names::block_prefix(block), &registers, modules)
        .map_err(|error| Error::new(&error.entity, error.reason))
}
