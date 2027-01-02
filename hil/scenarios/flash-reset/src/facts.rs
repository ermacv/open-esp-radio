//! The words that the facts give the flash controllers' registers behind a reset, and what a
//! run read against them.

use oer_build_registers_model::{Chip, chip_model::ChipModel};
use oer_build_registers_shape::{mmio::render::name_prefix, names};
use oer_hil_host_harness::{LineShown, SaidValue};
use oer_hil_services_flash_reset::words::WordName;

/// A register of an instance, under the name that its reader carries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Register {
    /// The reader's name without `read_`.
    name: String,
    /// Its place among the elements of an array, 0 for a register that is none.
    index: u8,
    /// `None` where the facts tell no reset.
    reset: Option<Reset>,
    fields: Vec<Field>,
}

/// The word a reset leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Reset {
    value: u32,
    /// The bits the facts tell.
    known: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Field {
    name: String,
    low: u32,
    mask: u32,
}

/// Both controllers' registers.
pub struct Facts {
    pub cache_side: Vec<Register>,
    pub command_port: Vec<Register>,
}

impl Facts {
    /// The registers of SPI0 and SPI1 from the register model of the checkout that this
    /// scenario was built from.
    pub fn read() -> Result<Self, String> {
        let root = oer_build_repository_checkout::Checkout::discover("HIL scenario")
            .map_err(|error| error.to_string())?
            .root;
        let model = Chip::load(&oer_host_os_files::Host, &root, "esp32s31")
            .map_err(|error| error.to_string())?
            .model;
        Ok(Self {
            cache_side: registers(&model, "SPI0")?,
            command_port: registers(&model, "SPI1")?,
        })
    }
}

/// The registers of `instance`, each under its reader's name.
pub fn registers(model: &ChipModel, instance: &str) -> Result<Vec<Register>, String> {
    let block = model
        .instances()
        .iter()
        .find(|placed| placed.name == instance)
        .and_then(|placed| model.types().get(placed.block.type_name()?))
        .ok_or_else(|| format!("the register model has no instance {instance}"))?;
    let prefix = name_prefix(block);
    let mut registers: Vec<Register> = Vec::new();
    for register in model
        .registers()
        .iter()
        .filter(|register| register.instance == instance)
    {
        let name = names::snake(names::strip(&register.key, &prefix));
        let before = registers.iter().filter(|other| other.name == name).count();
        registers.push(Register {
            index: u8::try_from(before).map_err(|error| format!("{name}: {error}"))?,
            name,
            reset: register.reset.as_ref().map(|reset| Reset {
                value: reset.value,
                known: reset.mask.unwrap_or(u32::MAX),
            }),
            fields: register
                .fields
                .iter()
                .map(|field| Field {
                    name: field.name.clone(),
                    low: field.low.to_u32(),
                    mask: u32::MAX.unbounded_shr(32_u32.saturating_sub(field.width.to_u32())),
                })
                .collect(),
        });
    }
    Ok(registers)
}

/// What a comparison of the words read with the facts told.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Compared {
    /// The words that hold their reset.
    pub equal: usize,
    /// The words whose reset the facts do not tell.
    pub untold: Vec<String>,
    /// The words that differ, each with what was read and what the facts tell.
    pub differ: Vec<String>,
}

impl Compared {
    /// Compare the recorded words `values`, in the order of `names`, with `registers`.
    pub fn words(&mut self, registers: &[Register], names: &[WordName], values: &[u32]) {
        if names.len() != values.len() {
            self.differ
                .push(format!("{} words read of {}", values.len(), names.len()));
        }
        for (word, value) in names.iter().zip(values) {
            let name = crate::name(word);
            let Some(register) = registers.iter().find(|register| {
                word.reader.strip_prefix("read_") == Some(&register.name)
                    && word.index.unwrap_or(0) == register.index
            }) else {
                self.differ
                    .push(format!("{name} is no register of the facts"));
                continue;
            };
            match register.reset {
                None => self.untold.push(name),
                Some(Reset { value: told, known }) if (value ^ told) & known == 0 => {
                    self.equal = self.equal.saturating_add(1);
                }
                Some(Reset { value: told, .. }) => self
                    .differ
                    .push(format!("{name} {value:#010x}, the facts tell {told:#010x}")),
            }
        }
    }

    /// Compare the fields `lanes` of the register `name`, whose word the image reads by its
    /// fields, with `registers`.
    pub fn fields(&mut self, registers: &[Register], name: &str, lanes: &[(&str, u32)]) {
        let register = registers
            .iter()
            .find(|register| register.name == name && register.index == 0);
        for (lane, value) in lanes {
            let named = format!("{}.{lane}", name.to_uppercase());
            let told = register.and_then(|register| {
                let field = register.fields.iter().find(|field| field.name == *lane)?;
                let reset = register.reset?;
                let known = reset.known.unbounded_shr(field.low) & field.mask == field.mask;
                known.then_some(reset.value.unbounded_shr(field.low) & field.mask)
            });
            match told {
                Some(told) if told == *value => self.equal = self.equal.saturating_add(1),
                Some(told) => self
                    .differ
                    .push(format!("{named} {value:#x}, the facts tell {told:#x}")),
                None => self
                    .differ
                    .push(format!("{named} has no reset in the facts")),
            }
        }
    }
}

/// The exception code of a load's access fault (`mcause`'s bits 11:0).
///
/// SOURCE: HW_S31_FLASH_RESET_WORDS_20261221: `mcause` 0x38000005, whose upper bits tell what
/// the hart ran before.
const LOAD_ACCESS_FAULT: u32 = 5;
const EXCEPTION_CODE: u32 = 0xfff;
const INTERRUPT: u32 = 1 << 31;

/// The line of an exception's record in the start behind it, by the beginning of its format, and
/// its values: the start, the hart, `mcause`, `mepc` and `mtval`, then what is not asked here.
///
/// SOURCE: `soc/espressif/family/platform/runtime/src/trap.rs`, `report_exception`.
const EXCEPTION: &str = "start {} ended by an exception on hart {}: mcause={} mepc={} mtval={} ";

/// Whether the start before is told, in the `lines` heard since, to have ended with a load's
/// access fault at `address` and nothing else; the reason where it is not.
pub fn ended_by_the_load(lines: &[LineShown], address: u32) -> Result<(), String> {
    let told = lines
        .iter()
        .filter_map(|line| line.said.as_ref())
        .filter(|said| said.format.starts_with(EXCEPTION))
        .map(|said| said.values.as_slice())
        .collect::<Vec<_>>();
    let [told] = told.as_slice() else {
        return Err(format!("the board started again and told {told:?} of why"));
    };
    let word = |value: &u64| u32::try_from(*value).ok();
    match told {
        [_, _, SaidValue::Number(cause), _, SaidValue::Number(at), ..]
            if word(cause).is_some_and(|cause| {
                cause & INTERRUPT == 0 && cause & EXCEPTION_CODE == LOAD_ACCESS_FAULT
            }) && word(at) == Some(address) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "the board ended by {told:x?}, not by a load's access fault at {address:#010x}"
        )),
    }
}

#[cfg(test)]
mod tests;
