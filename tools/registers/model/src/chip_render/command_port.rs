//! The devices behind the memory controllers' command ports: each device's
//! byte registers by index in the shape every byte-register space shares
//! (`byte_registers`), and its type's dictionaries (its commands among
//! them). The values perform no hardware access; the device's driver does,
//! through its port.

use std::{collections::BTreeMap, fmt::Write as _};

use super::{Error, block::render_dictionaries, byte_registers, names};

use crate::chip_model::{ChipModel, Location, Space};

/// The `command_port` module, or nothing when the root has no device
/// behind a command port.
pub(super) fn render(model: &ChipModel) -> Result<String, Error> {
    let ports = model.command_ports();
    if ports.is_empty() {
        return Ok(String::new());
    }
    let mut output = String::from(
        "/// The devices behind the memory controllers' command ports: each\n\
         /// device's register indices, fields and commands. These values\n\
         /// perform no hardware access.\n\
         pub mod command_port {\n\
         pub use oer_chips_family_registers_byte_registers::ByteIndex as Address;\n\
         /// One field of a device's byte register, whose values are `V`: a\n\
         /// code, or the dictionary of its named values.\n\
         pub type Field<V = u8> = oer_chips_family_registers_byte_registers::ByteField<Address, V>;\n\
         /// A value placed in one field of a device's byte register.\n\
         pub type Placed = oer_chips_family_registers_byte_registers::FieldValue<Address>;\n\n",
    );
    for port in ports {
        let block = model
            .types()
            .get(&port.block_type)
            .filter(|block| block.space() == Space::ByteRegisters)
            .ok_or_else(|| Error::new(&port.name, "its device is no byte-registers type"))?;
        let module = names::ident(&names::snake(&port.name));
        let _ = writeln!(
            output,
            "/// The `{}` device, the part's {} of type `{}`, reached by `{}`'s\n\
             /// user transactions: a module per register (its `ADDRESS` and\n\
             /// fields) and its type's dictionaries.\n///\n/// SOURCE: {}.\npub mod {module} {{",
            port.name,
            port.device.label(),
            port.block_type,
            port.port,
            port.sources.join(", ")
        );
        let mut modules = BTreeMap::new();
        if !block.file.dictionaries.is_empty() {
            modules.insert("dictionaries".to_owned(), port.name.clone());
        }
        render_dictionaries(&mut output, block)?;
        byte_registers::render_registers(
            &mut output,
            model,
            (&port.name, block),
            &mut modules,
            |register, location| {
                let Location::CommandPort { index } = location else {
                    return Ok(None);
                };
                if register.read_safe.is_some() {
                    return Err(Error::new(
                        &port.name,
                        "a read-safe epoch is the analog capture's, no device's",
                    ));
                }
                Ok(Some(format!("Address::new(0x{index:x})")))
            },
        )?;
        output.push_str("}\n\n");
    }
    output.push_str("}\n\n");
    Ok(output)
}
