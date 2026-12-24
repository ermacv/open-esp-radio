//! The analog-I2C transport space: a byte's address is its block's code and
//! its index, never a CPU address; a route profile states how a request
//! reaches the byte.

use serde::{Deserialize, Serialize};

/// One analog-I2C byte: its block's code and its index.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalogAddress {
    pub block: u8,
    pub index: u8,
}

impl AnalogAddress {
    /// Canonical numeric transport identity for the semantic-ID grammar.
    /// This encoding does not create a CPU address or pointer.
    pub const fn identity(self) -> u64 {
        ((self.block as u64) << 8) | self.index as u64
    }
}

/// How a request with `request_code` reaches a block in one transport
/// profile.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Route {
    pub profile: String,
    pub request_code: u8,
    pub host: u8,
    /// The block's bit among the slaves the master selects; none for a block a read
    /// selects by no bit.
    pub slave_bit: Option<u8>,
    pub read_mask_bits: u8,
    pub sources: Vec<String>,
}

impl Route {
    /// The read's selection: the block's bit `shift` places up, where the master's word
    /// has the first; zero for a block without a bit, none for a bit past the word.
    pub fn read_select(&self, shift: Option<u8>) -> Option<u16> {
        let Some(bit) = self.slave_bit else {
            return Some(0);
        };
        1_u16.checked_shl(u32::from(bit.checked_add(shift?)?))
    }
}
