//! What a chip's facts say of each word that a test's journal holds (`oer-portable-machine-model`):
//! rendered for tests alone, beside the PAC and never in it.

use std::{collections::BTreeMap, fmt::Write as _};

use oer_build_registers_shape::words::{Around, Bits, Control, Keeper, Words};

use crate::chip_model::{ChipModel, ControlKind, Location};

/// What is around each instance, by its name: the gate and the power that keep its registers and the lines that erase
/// them, where the root's rows say so.
fn around(model: &ChipModel) -> BTreeMap<&str, Around> {
    let mut around: BTreeMap<&str, Around> = BTreeMap::new();
    for instance in model.instances() {
        let of = around.entry(&instance.name).or_default();
        for link in model.controls() {
            let rows = match link.kind {
                ControlKind::Clock => &instance.clocks,
                ControlKind::Reset => &instance.resets,
                ControlKind::Power => &instance.powers,
                ControlKind::Mux => continue,
            };
            let Some(registers) = rows
                .iter()
                .find(|row| link.instance == instance.name && row.role == link.role)
                .and_then(|row| row.registers.as_ref())
            else {
                continue;
            };
            let Some(base) = keeper(model, &link.field.identity) else {
                continue;
            };
            let control = Control {
                name: link.field.identity.clone(),
                base,
                offset: link.field.address.saturating_sub(base),
                mask: 1_u32.wrapping_shl(link.field.low.to_u32()),
            };
            match link.kind {
                ControlKind::Clock => of.gates.push((Keeper::Clock, control, registers.from)),
                ControlKind::Power => of.gates.push((Keeper::Power, control, registers.from)),
                ControlKind::Reset | ControlKind::Mux => of.lines.push(control),
            }
        }
    }
    around
}

/// The base of the instance that has `field`, `INSTANCE.REGISTER.FIELD`.
fn keeper(model: &ChipModel, field: &str) -> Option<u64> {
    let (name, _) = field.split_once('.')?;
    let instance = model
        .instances()
        .iter()
        .find(|instance| instance.name == name)?;
    Some(instance.base)
}

/// The table of `model`'s blocks: one `BlockFacts` an MMIO instance, by its base, its words by their
/// offset.
pub fn render(model: &ChipModel) -> String {
    let around = around(model);
    let mut blocks = BTreeMap::new();
    for instance in model.instances() {
        let mut words = Words::default();
        for register in model.registers() {
            let Location::Mmio { address } = register.location else {
                continue;
            };
            if register.instance != instance.name {
                continue;
            }
            let name = register
                .identity
                .strip_prefix(&register.instance)
                .and_then(|name| name.strip_prefix('.'))
                .unwrap_or(&register.identity);
            words.take(
                name,
                // The expansion places a register from its instance's base on.
                address.saturating_sub(instance.base),
                register.width,
                register.reset,
                register.stands_through_reset,
                register.fields.iter().map(|field| Bits {
                    low: field.low,
                    width: field.width,
                    class: field.class,
                    reads: field.reads,
                }),
            );
        }
        for of in model.instances() {
            let Some(Around { gates, lines }) = around.get(of.name.as_str()) else {
                continue;
            };
            for (keeper, gate, _) in gates {
                // A power's bit is off as one: a chip that runs has it clear.
                if *keeper == Keeper::Clock && gate.base == instance.base {
                    words.opens(gate.offset, gate.mask);
                }
            }
            for line in lines.iter().filter(|line| line.base == instance.base) {
                words.erases(line.offset, of.base);
            }
        }
        let around = around
            .get(instance.name.as_str())
            .cloned()
            .unwrap_or_default();
        blocks.insert(instance.base, words.render(&instance.name, &around));
    }
    let mut out = String::from(
        "/// What the chip's facts say of each block, by its base.\n\
         pub static BLOCKS: &[(u32, ::oer_portable_machine_model::BlockFacts)] = &[\n",
    );
    for (base, block) in &blocks {
        let _infallible = writeln!(out, "    ({base:#010x}, {block}),");
    }
    out.push_str("];\n");
    out
}
