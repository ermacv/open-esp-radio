//! A value derived from a departure: a block in which the two sides make
//! the same accesses and differ only in values that the departure explains.
//!
//! One derivation is declared, the TSENS DAC's after
//! `Departure::TsensDacPrimedAtReset`: once ours has primed the DAC to the
//! first range's where the vendor reads past its table, the two sides read
//! the temperature from other ranges, and each writes the range its own
//! selection gives ([`selected_from`]). A pair of accesses that differ is
//! explained where:
//!
//! - both are the analog bus's control word holding one command
//!   (the HAL's reader of the word, `command_of`) of the DAC field's
//!   register, and the commands differ only in the DAC field of their
//!   bytes; the word's bits outside its command are not compared;
//! - for a write, each side's DAC is the selection from the DAC that side
//!   last read and the sensor's code that side last read (the HAL's
//!   reader of `tsens::ctrl`, `code_of`),
//!   the code the same on both;
//! - for a read, each side reads the DAC that side last wrote;
//! - and both lie after our mark of the departure, admitted.
//!
//! The places of the words and fields are the register model's, read by
//! the HAL's models of the journal; the tool makes the range from the
//! field's code at its border ([`TemperatureRange::of_dac`]).

use oer_chips_esp32s31_hal::{
    peripherals::analog_bus::model::ReadWrite,
    radio::phy::{
        devices::{Command, code_of, command_of},
        i2c::analog_i2c,
    },
};
use oer_chips_esp32s31_radio_phy::{TemperatureRange, selected_from};
use oer_tools_test_journal::{Access, Direction};

use crate::blocks::{Block, Item};

/// The departure whose consequence the DAC's values are.
pub const AFTER: &str = "TsensDacPrimedAtReset";

/// The DAC's field of the analog register.
const DAC: analog_i2c::Field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;

/// The command of the bus `access` holds, where it names the DAC field's
/// register.
fn dac_command(access: &Access) -> Option<Command> {
    command_of(access).filter(|command| command.address == DAC.address())
}

/// The DAC's code in a command's byte.
const fn dac(command: Command) -> u8 {
    DAC.extract(command.byte)
}

/// Whether the commands `a` and `b` are one command but for the DAC field
/// of their bytes.
fn only_the_dac_differs(a: Command, b: Command) -> bool {
    a.host == b.host
        && a.direction == b.direction
        && a.address == b.address
        && DAC.insert_truncated(a.byte ^ b.byte, 0) == 0
}

/// One side's reading before its access at `at` of `all` (its accesses):
/// the DAC it last wrote, the DAC it last read and the code it last read.
struct Before {
    written: Option<u8>,
    read: Option<u8>,
    code: Option<u8>,
}

impl Before {
    fn of(all: &[Item], at: usize) -> Self {
        let before = all
            .get(..all.partition_point(|(entry, _)| *entry < at))
            .unwrap_or_default();
        let mut found = Self {
            written: None,
            read: None,
            code: None,
        };
        for (_, access) in before.iter().rev() {
            if found.code.is_none() {
                found.code = code_of(access).map(|code| code.get());
            }
            if let Some(command) = dac_command(access) {
                match (access.direction, command.direction) {
                    (Direction::Write, ReadWrite::Write) if found.written.is_none() => {
                        found.written = Some(dac(command));
                    }
                    (Direction::Read, _) if found.read.is_none() => {
                        found.read = Some(dac(command));
                    }
                    _ => {}
                }
            }
            if found.written.is_some() && found.read.is_some() && found.code.is_some() {
                break;
            }
        }
        found
    }
}

/// Whether one side's DAC write `command` is its selection.
fn selects(before: &Before, command: Command) -> bool {
    let range = before.read.and_then(TemperatureRange::of_dac);
    match (range, before.code) {
        (Some(range), Some(code)) => selected_from(range, code).dac() == dac(command),
        _ => false,
    }
}

/// The pairs of `block` the derivation explains, by their record entries
/// (ours, the vendor's), where it explains every pair that differs and
/// the rest are the same; none where it does not. `all` are each side's
/// accesses, `after` the entry of our admitted mark of [`AFTER`].
pub fn explained(
    block: &Block,
    (ours, vendor): (&[Item], &[Item]),
    (ours_all, vendor_all): (&[Item], &[Item]),
    after: usize,
) -> Option<Vec<(usize, usize)>> {
    let ours_items = ours.get(block.ours.clone())?;
    let vendor_items = vendor.get(block.vendor.clone())?;
    if ours_items.len() != vendor_items.len() {
        return None;
    }
    let mut pairs = Vec::new();
    for ((ours_at, a), (vendor_at, b)) in ours_items.iter().zip(vendor_items) {
        if a == b {
            continue;
        }
        let same_access = a.region == b.region
            && a.offset == b.offset
            && a.width == b.width
            && a.direction == b.direction;
        let (Some(ours_command), Some(vendor_command)) = (dac_command(a), dac_command(b)) else {
            return None;
        };
        if !(same_access && only_the_dac_differs(ours_command, vendor_command) && *ours_at > after)
        {
            return None;
        }
        let (ours_before, vendor_before) = (
            Before::of(ours_all, *ours_at),
            Before::of(vendor_all, *vendor_at),
        );
        let consequence = match a.direction {
            Direction::Write => {
                ours_before.code.is_some()
                    && ours_before.code == vendor_before.code
                    && selects(&ours_before, ours_command)
                    && selects(&vendor_before, vendor_command)
            }
            Direction::Read => {
                ours_before.written == Some(dac(ours_command))
                    && vendor_before.written == Some(dac(vendor_command))
            }
        };
        if !consequence {
            return None;
        }
        pairs.push((*ours_at, *vendor_at));
    }
    (!pairs.is_empty()).then_some(pairs)
}

#[cfg(test)]
mod tests;
