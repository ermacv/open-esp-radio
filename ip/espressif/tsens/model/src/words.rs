//! The words of the sensor's block that a comparison names, each by its byte offset in the block, and
//! the bit that it tests: what a test or a tool outside the unit writes an expectation with.

use oer_ip_espressif_tsens_block::registers::{clk_conf, ctrl};
use oer_portable_machine_model::offset;
use oer_portable_values_address_space::Offset;

/// The sensor's control word.
pub const CONTROL: Offset = offset!(ctrl::OFFSET);
/// The word of the readout path, which the vendor opens and nobody here.
pub const READOUT: Offset = offset!(clk_conf::OFFSET);
/// The sensor powered (`POWER_UP`), in its control word.
pub const POWER: u32 = ctrl::POWER_UP_MASK;
