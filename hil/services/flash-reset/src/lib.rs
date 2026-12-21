#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The HIL flash reset service (tasks/711, Q-C3): what the flash
//! controller's reset (`HP_SYS_CLKRST.FLASH_CTRL0`'s AXI and APB pair)
//! clears.
//!
//! The image (`esp32s31-flash-reset`) reads the flash controllers' words and
//! the flash MMU's entries, pulses the reset with its interrupts masked and
//! reads the words again inside that stretch, and reads one word through
//! the flash's window. The host program holds the order and the verdict;
//! an answer that does not come is its own named verdict.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The flash MMU's entries one answer carries.
pub const MMU_CHUNK: usize = 32;

oer_protocols_hil_protocol::messages! {
    endpoint ReadWords = "flash-reset/read-words" => Words;
    endpoint Pulse = "flash-reset/pulse" => Pulsed;
    endpoint ReadMmu = "flash-reset/read-mmu" => MmuEntries;
    endpoint ReadFlash = "flash-reset/read-flash" => FlashRead;
    topic Words = "flash-reset/words";
    topic Pulsed = "flash-reset/pulsed";
    topic MmuEntries = "flash-reset/mmu-entries";
    topic FlashRead = "flash-reset/flash-read";
}

/// Read the words as they stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadWords;

/// Pulse the flash controller's reset (both resets asserted, then both
/// released) with the hart's interrupts masked, and read the words before
/// they are unmasked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Pulse;

/// Read [`MMU_CHUNK`] of the flash MMU's entries from `first`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadMmu {
    pub first: u16,
}

/// Read the word at `offset` of the page the flash MMU's entry `entry`
/// maps, through the flash's window. A line the cache already holds answers
/// from the cache: a read after the reset names an offset not read before.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadFlash {
    pub entry: u16,
    /// Bytes into the page, a multiple of four below the page's size.
    pub offset: u32,
}

/// The words read, each as the register holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Words {
    /// SPI0's `CTRL`, `USER`, `USER1`, `USER2`, `RD_STATUS` (the cache
    /// side's read), then `CLOCK`, `DIN_MODE`, `DIN_NUM`.
    pub cache_side: [u32; 8],
    /// SPI0's `CTRL2` by its fields: a write-trigger lane keeps it from a
    /// whole word's record.
    pub cache_side_ctrl2: Ctrl2,
    /// SPI0's `TIMING_CALI` by its fields, for the same reason.
    pub cache_side_timing: TimingCali,
    /// SPI1's `CTRL`, `CLOCK`, `USER`, `USER1`, `USER2`, `TIMING_CALI`.
    pub command_port: [u32; 6],
    pub resets: Resets,
}

/// SPI0's `CTRL2` lanes, each the field's image (`bits()`), in this order:
/// `CS_SETUP_TIME`, `CS_HOLD_TIME`, `ECC_CS_HOLD_TIME`,
/// `ECC_SKIP_PAGE_CORNER`, `ECC_16TO18_BYTE_EN`, `SPLIT_TRANS_EN`,
/// `CS_HOLD_DELAY`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ctrl2(pub [u32; 7]);

/// SPI0's `TIMING_CALI` lanes in this order: `TIMING_CLK_ENA`,
/// `TIMING_CALI`, `EXTRA_DUMMY_CYCLELEN`, `DLL_TIMING_CALI`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TimingCali(pub [u32; 4]);

/// `FLASH_CTRL0`'s two resets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Resets {
    pub axi: ResetLine,
    pub apb: ResetLine,
}

/// One reset: its state, and whether it is held out of reset
/// (`FORCE_NORST`), which a reset then does not reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ResetLine {
    pub state: ResetState,
    pub held_out: bool,
}

/// A reset's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ResetState {
    Released,
    Asserted,
}

/// A pulse's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Pulsed {
    /// The words read inside the masked stretch, right after the release,
    /// and the stretch's length in the hart's cycles, from the mask to the
    /// last read.
    Done { words: Words, cycles: u32 },
    /// A reset is held out (`FORCE_NORST`): no pulse was written.
    HeldOut(Resets),
}

/// Entries of the flash MMU.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum MmuEntries {
    /// `MMU_ITEM_CONTENT` of each entry from `first`, as it reads.
    Read {
        first: u16,
        entries: [u32; MMU_CHUNK],
    },
    /// `first` is no chunk of the window's entries.
    OutOfWindow,
}

/// A word read through the flash's window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum FlashRead {
    /// The word, and its address in the window.
    Read { address: u32, value: u32 },
    /// The entry is outside the window, or the offset outside its page or
    /// not a word's.
    OutOfWindow,
}

oer_protocols_hil_agent::service! {
    /// The flash reset's requests: each a command the boot hart runs.
    pub enum Request (sessions = false, observer = Observer, commands = Command, commander = Commander) {
        ReadWords(ReadWords) => command read_words,
        Pulse(Pulse) => command pulse,
        ReadMmu(ReadMmu) => command read_mmu,
        ReadFlash(ReadFlash) => command read_flash,
    }
}

#[cfg(test)]
mod tests;
