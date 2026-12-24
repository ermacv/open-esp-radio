//! The analog-I2C dictionary of the chip root: each block's code and its
//! routes, every register's byte address and facts, every field's bits.
//! The values perform no hardware access; the HAL's analog host does.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use oer_build_registers_shape::{Error, names};

use super::byte_registers;
use crate::chip_model::{ChipModel, Location};

/// The `analog_i2c` module, or nothing when the root has no analog block.
pub(super) fn render(model: &ChipModel) -> Result<String, Error> {
    let instances = model.analog_instances();
    if instances.is_empty() {
        return Ok(String::new());
    }
    let mut output = String::from(
        "/// The analog-I2C blocks of the chip: block codes, transport routes,\n\
         /// register bytes and their fields. These values perform no hardware\n\
         /// access.\n\
         pub mod analog_i2c {\n\
         pub use oer_soc_espressif_family_registers_analog_i2c::{BlockCode as Block, ByteAddress as Address, CaptureRegister, Host, Route};\n\
         /// One field of an analog-I2C byte, whose values are `V`: a code, or\n\
         /// the dictionary of its named values.\n\
         pub type Field<V = u8> = oer_portable_bus_byte_registers::ByteField<Address, V>;\n\
         /// A value placed in one field of an analog-I2C byte.\n\
         pub type Placed = oer_portable_bus_byte_registers::FieldValue<Address>;\n\n\
         /// The block codes.\npub mod blocks {\nuse super::Block;\n",
    );
    for instance in instances {
        let _ = writeln!(
            output,
            "/// SOURCE: {}.\npub const {}: Block = Block::new(0x{:x});",
            instance.sources.join(", "),
            instance.name,
            instance.code
        );
    }
    output.push_str("}\n\n");
    render_routes(&mut output, model)?;
    let mut facts = Vec::new();
    for instance in instances {
        let block = model
            .types()
            .get(&instance.block_type)
            .ok_or_else(|| Error::new(&instance.name, "its type is no analog type of the root"))?;
        let module = names::ident(&names::snake(&instance.name));
        let _ = writeln!(
            output,
            "/// The `{}` block (code 0x{:x}), of type `{}`: a module per register\n\
             /// with its byte's `ADDRESS` and its fields.\npub mod {module} {{",
            instance.name, instance.code, instance.block_type
        );
        byte_registers::render_registers(
            &mut output,
            model,
            (&instance.name, block),
            &mut BTreeMap::new(),
            |register, location| {
                let Location::AnalogI2c(address) = location else {
                    return Ok(None);
                };
                facts.push(Facts {
                    address: (address.block, address.index),
                    read_safe: register
                        .read_safe
                        .as_ref()
                        .map(|safe| (safe.epoch.clone(), safe.comparison_mask)),
                });
                Ok(Some(format!(
                    "Address::new(0x{:x}, 0x{:x})",
                    address.block, address.index
                )))
            },
        )?;
        output.push_str("}\n\n");
    }
    render_facts(&mut output, &facts);
    output.push_str("}\n\n");
    Ok(output)
}

/// The route profiles and the route of each request code.
fn render_routes(output: &mut String, model: &ChipModel) -> Result<(), Error> {
    let mut profiles = BTreeMap::new();
    let mut variants = BTreeSet::new();
    for route in model
        .analog_instances()
        .iter()
        .flat_map(|instance| &instance.routes)
    {
        if profiles.contains_key(&route.profile) {
            continue;
        }
        let variant = names::camel(&route.profile);
        if !names::valid(&variant)
            || variant.starts_with(|character: char| character.is_ascii_digit())
            || !variants.insert(variant.clone())
        {
            return Err(Error::new(
                &route.profile,
                "the route profile names no distinct Rust variant",
            ));
        }
        profiles.insert(route.profile.clone(), variant);
    }
    let _ = writeln!(
        output,
        "/// A transport's route profile.\n\
         #[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum Profile {{\n{}}}\n\n\
         /// The route of `request_code` in `profile`: the original request is\n\
         /// resolved before any command-code alias.\n\
         pub const fn route(profile: Profile, request_code: u8) -> Option<Route> {{\n\
         match (profile, request_code) {{",
        profiles
            .values()
            .map(|variant| format!("{variant},\n"))
            .collect::<String>()
    );
    for instance in model.analog_instances() {
        for route in &instance.routes {
            let variant = profiles
                .get(&route.profile)
                .ok_or_else(|| Error::new(&route.profile, "its profile is unknown"))?;
            let host = match route.host {
                0 => "Host0",
                1 => "Host1",
                _ => {
                    return Err(Error::new(
                        &instance.name,
                        format!("route host {} is no analog-I2C host", route.host),
                    ));
                }
            };
            let _ = writeln!(
                output,
                "// SOURCE: {}.\n(Profile::{variant}, 0x{:x}) => Some(Route {{ request_code: 0x{:x}, command_code: 0x{:x}, host: Host::{host}, read_select: 0x{:x}, read_mask_bits: {} }}),",
                route.sources.join(", "),
                route.request_code,
                route.request_code,
                instance.code,
                route
                    .read_select(model.read_select_shift())
                    .ok_or_else(|| Error::new(
                        &instance.name,
                        "its slave's bit is past the word"
                    ))?,
                route.read_mask_bits
            );
        }
    }
    output.push_str("_ => None,\n}\n}\n\n");
    output.push_str(
        "/// A request the profile routes: its original code is kept apart from\n\
         /// the byte it reaches, including an alias on another host.\n\
         #[derive(Clone, Copy, Debug, Eq, PartialEq)]\n\
         pub struct Request {\nroute: Route,\nindex: u8,\n}\n\n\
         impl Request {\n\
         /// The request `code` for byte `index`, if the profile routes it.\n\
         pub const fn new(profile: Profile, code: u8, index: u8) -> Option<Self> {\n\
         match route(profile, code) {\nSome(route) => Some(Self { route, index }),\nNone => None,\n}\n}\n\n\
         /// The request reaching `address` under its own command code.\n\
         pub const fn from_address(profile: Profile, address: Address) -> Option<Self> {\n\
         match route(profile, address.block()) {\n\
         Some(route) if route.command_code == address.block() => Some(Self { route, index: address.index() }),\n\
         _ => None,\n}\n}\n\n\
         /// The request's route, with its original request code.\n\
         pub const fn route(self) -> Route {\nself.route\n}\n\n\
         /// The byte the request reaches.\n\
         pub const fn address(self) -> Address {\nself.route().address(self.index)\n}\n\n\
         /// The byte's index in its block.\n\
         pub const fn index(self) -> u8 {\nself.index\n}\n}\n\n",
    );
    Ok(())
}

/// Whether one register byte may be read: the epoch that admits a read and
/// the comparison mask of its capture.
struct Facts {
    address: (u8, u8),
    read_safe: Option<(String, Option<u32>)>,
}

fn render_facts(output: &mut String, facts: &[Facts]) {
    output.push_str(
        "/// The bytes a finite reviewed epoch admits to a read.\n\
         pub const READ_SAFE: &[(Address, &str)] = &[\n",
    );
    for fact in facts {
        if let Some((epoch, _)) = &fact.read_safe {
            let (block, index) = fact.address;
            let _ = writeln!(
                output,
                "(Address::new(0x{block:x}, 0x{index:x}), {epoch:?}),"
            );
        }
    }
    output.push_str(
        "];\n\n/// The qualified comparison image, in transport order.\n\
         pub const CAPTURE: &[CaptureRegister] = &[\n",
    );
    for fact in facts {
        if let Some((epoch, Some(mask))) = &fact.read_safe {
            let (block, index) = fact.address;
            let _ = writeln!(
                output,
                "CaptureRegister {{ address: Address::new(0x{block:x}, 0x{index:x}), mask: 0x{mask:x}, epoch: {epoch:?} }},"
            );
        }
    }
    output.push_str("];\n");
}
