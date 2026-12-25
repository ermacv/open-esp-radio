#![no_std]
#![forbid(unsafe_code)]
//! The HIL flash reset service: what the flash
//! controller's reset (`HP_SYS_CLKRST.FLASH_CTRL0`'s AXI and APB pair)
//! clears, and the flash driver's take after it.
//!
//! The image (`esp32s31-flash-reset`) reads the flash controllers' words and
//! the flash MMU's entries, pulses the reset with its interrupts masked and
//! reads the words again inside that stretch, runs the flash driver's take,
//! and reads one word through the flash's window. The host program holds
//! the order and the verdict; an answer that does not come is its own named
//! verdict.
//!
//! And whether a load reads the flash while core 0's
//! instruction bus to the cache is shut, as the bootstrap's timing sweep
//! would with one suspension for all its pages: [`ReadShut`] runs the
//! reads into a record that outlives a reset, [`ReadShutRecord`] and
//! [`ReadPage`] give it back, also to the boot after one the fetch's
//! resumption ended.
//!
//! The take and the shut reads keep the controllers' parts for good: the
//! requests that read or reset them answer `Driven` from then on.

pub mod words;

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The flash MMU's entries one answer carries.
pub const MMU_CHUNK: usize = 32;

/// The words of half a flash page, the most an array of a message holds.
pub const HALF_WORDS: usize = 32;

/// The words of a flash page, the unit the timing sweep compares, in its
/// two halves: 256 bytes.
pub type FlashPage = [[u32; HALF_WORDS]; 2];

/// The recorded words one answer carries.
pub const RECORD_CHUNK: usize = 32;

oer_protocols_host_link_wire::messages! {
    endpoint ReadWords = "flash-reset/read-words" => WordsRead;
    endpoint ReadRecord = "flash-reset/read-record" => RecordRead;
    endpoint Pulse = "flash-reset/pulse" => Pulsed;
    endpoint ReadMmu = "flash-reset/read-mmu" => MmuEntries;
    endpoint ReadFlash = "flash-reset/read-flash" => FlashRead;
    endpoint Take = "flash-reset/take" => Taken;
    endpoint ReadShut = "flash-reset/read-shut" => ShutRead;
    endpoint ReadShutRecord = "flash-reset/read-shut-record" => ShutRecordRead;
    endpoint ReadPage = "flash-reset/read-page" => PageRead;
    topic WordsRead = "flash-reset/words";
    topic RecordRead = "flash-reset/record";
    topic Taken = "flash-reset/taken";
    topic Pulsed = "flash-reset/pulsed";
    topic MmuEntries = "flash-reset/mmu-entries";
    topic FlashRead = "flash-reset/flash-read";
    topic ShutRead = "flash-reset/shut-read";
    topic ShutRecordRead = "flash-reset/shut-record";
    topic PageRead = "flash-reset/page-read";
}

/// Read the words as they stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadWords;

/// Read [`RECORD_CHUNK`] of `controller`'s recorded words from `first`, an
/// index of its list ([`words::CACHE_SIDE`], [`words::COMMAND_PORT`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadRecord {
    pub controller: Controller,
    pub first: u16,
}

/// A flash controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Controller {
    /// SPI0, the cache's side.
    CacheSide,
    /// SPI1, the command port.
    CommandPort,
}

/// Pulse the flash controller's reset (both resets asserted, then both
/// released) with the hart's interrupts masked, and read the words before
/// they are unmasked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Pulse;

/// Run the flash driver's take, the one the bootstrap runs before the
/// tuning (`Flash::take` of `oer-soc-espressif-esp32s31-drivers-flash`), and then
/// once more, with the hart's interrupts masked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Take;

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

/// Read one flash page's words through the flash MMU's first free entry by
/// loads, in the order of [`Read`], with the hart's interrupts masked. The
/// entry maps `first` and then `second`, so a line the cache kept of
/// `first` answers with other words than `second` holds; it stays mapped,
/// and the next request takes another.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadShut {
    /// The host's number of this request, which the record repeats: a
    /// record of an earlier one is told by it.
    pub run: u32,
    /// How the instruction bus is opened after the loads.
    pub opening: Opening,
    /// Two pages of the flash, in the MMU's pages.
    pub first: u16,
    pub second: u16,
    /// Bytes into the page, a multiple of the flash page's 256.
    pub offset: u32,
}

/// What the instruction bus's opening does after the bootstrap's own
/// resumption, which ends with the store that opens it, before the
/// function in SRAM returns to code fetched over that bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Opening {
    /// The bus's word is read back.
    ReadBack,
    /// The bus's word is read back, then 20 us pass.
    ReadBackAndSettle,
}

/// Read the record of the last [`ReadShut`], of this boot or an earlier one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadShutRecord;

/// The words `read` answered in the recorded [`ReadShut`]; zeros for a read
/// it did not reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ReadPage {
    pub read: Read,
}

/// The reads of one [`ReadShut`], in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Read {
    /// `first` by the command port.
    FirstByCommand,
    /// `second` by the command port.
    SecondByCommand,
    /// By loads: the entry maps `first`, its lines dropped before.
    Open,
    /// By loads: the entry maps `second` and no line is dropped, so the
    /// cache may answer with `first`'s.
    Kept,
    /// By loads, core 0's instruction fetch suspended (its bus to the
    /// cache shut): the entry maps `second`, its lines dropped before.
    Shut,
    /// By loads, the fetch resumed: `second`, its lines dropped again.
    Reopened,
}

/// The words' answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum WordsRead {
    Read(Words),
    /// The driver holds the controllers: the take ran.
    Driven,
}

/// Recorded words of one controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum RecordRead {
    /// The words from `first`, each as the register holds it; past the
    /// list's end, zeros the reader drops by the list's length.
    Read {
        first: u16,
        values: [u32; RECORD_CHUNK],
    },
    /// `first` is no index of the controller's list.
    OutOfList,
    /// The driver holds the controllers: the take ran.
    Driven,
}

/// The words read, each as the register holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Words {
    /// SPI0's `CTRL`, `USER`, `USER1`, `USER2`, `RD_STATUS` (the cache
    /// side's read), then `CLOCK`, `DIN_MODE`, `DIN_NUM`.
    pub cache_side: [u32; 8],
    /// SPI0's `CTRL1` by its fields, for the reason of `CTRL2`.
    pub cache_side_ctrl1: Ctrl1,
    /// SPI0's `CTRL2` by its fields: a write-trigger lane keeps it from a
    /// whole word's record.
    pub cache_side_ctrl2: Ctrl2,
    /// SPI0's `TIMING_CALI` by its fields, for the same reason.
    pub cache_side_timing: TimingCali,
    /// SPI1's `CTRL`, `CLOCK`, `USER`, `USER1`, `USER2`, `TIMING_CALI`.
    pub command_port: [u32; 6],
    pub resets: Resets,
}

/// SPI0's `CTRL1` lanes, in the order of [`Ctrl1::FIELDS`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ctrl1(pub [u32; 9]);

impl Ctrl1 {
    /// The fields' names in the register model.
    pub const FIELDS: [&str; 9] = [
        "SPI_MEM_CLK_MODE",
        "SPI_AR_SIZE0_1_SUPPORT_EN",
        "SPI_AW_SIZE0_1_SUPPORT_EN",
        "SPI_MEM_RRESP_ECC_ERR_EN",
        "SPI_MEM_AR_SPLICE_EN",
        "SPI_MEM_AW_SPLICE_EN",
        "SPI_MEM_RAM0_EN",
        "SPI_MEM_DUAL_RAM_EN",
        "SPI_MEM_FAST_WRITE_EN",
    ];
}

/// SPI0's `CTRL2` lanes, each the field's image (`bits()`), in the order of
/// [`Ctrl2::FIELDS`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Ctrl2(pub [u32; 7]);

impl Ctrl2 {
    /// The fields' names in the register model.
    pub const FIELDS: [&str; 7] = [
        "SPI_MEM_CS_SETUP_TIME",
        "SPI_MEM_CS_HOLD_TIME",
        "SPI_MEM_ECC_CS_HOLD_TIME",
        "SPI_MEM_ECC_SKIP_PAGE_CORNER",
        "SPI_MEM_ECC_16TO18_BYTE_EN",
        "SPI_MEM_SPLIT_TRANS_EN",
        "SPI_MEM_CS_HOLD_DELAY",
    ];
}

/// SPI0's `TIMING_CALI` lanes, in the order of [`TimingCali::FIELDS`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct TimingCali(pub [u32; 4]);

impl TimingCali {
    /// The fields' names in the register model.
    pub const FIELDS: [&str; 4] = [
        "SPI_MEM_TIMING_CLK_ENA",
        "SPI_MEM_TIMING_CALI",
        "SPI_MEM_EXTRA_DUMMY_CYCLELEN",
        "SPI_MEM_DLL_TIMING_CALI",
    ];
}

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
    /// The driver holds the controllers: the take ran.
    Driven,
}

/// What a take found: whether the words read as its set-up writes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Found {
    Equal,
    Differs,
}

/// What one take found, and so what it did: the controllers that differ
/// are reset and set up, the clock that differs is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Start {
    /// The two flash controllers' words.
    pub controllers: Found,
    /// The keeper's flash clock.
    pub clock: Found,
}

/// A take's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Taken {
    /// What the take found, what the take after it found, and the masked
    /// stretch's length in the hart's cycles.
    Done {
        first: Start,
        second: Start,
        cycles: u32,
    },
    /// A take did not end: its wait failed.
    Failed,
    /// The driver holds the controllers already: a take ran before.
    Driven,
}

/// The shut reads' answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ShutRead {
    /// Every read ended: the record holds what each answered.
    Done,
    /// A page or the offset is outside what an entry maps.
    OutOfWindow,
    /// Every entry maps a page: nothing was written.
    NoFreeEntry,
    /// A command, a wait or an entry's write failed.
    Failed(ShutFailure),
    /// The driver holds the controllers.
    Driven,
}

/// The hart's cycles of each read's loads, a page's words.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LoadCycles {
    pub open: u32,
    pub kept: u32,
    pub shut: u32,
    pub reopened: u32,
}

/// The record's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ShutRecordRead {
    Read(ShutRecord),
    /// The memory holds no record: a step or a bus's state in it is none of
    /// the names.
    None,
}

/// What the shut reads wrote as they went, each word before the step that
/// names it, in memory a reset keeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct ShutRecord {
    pub run: u32,
    /// The last step reached.
    pub step: ShutStep,
    /// The instruction bus as read back after the suspension, before the
    /// loads: from [`ShutStep::Suspended`] on.
    pub while_loading: Option<Bus>,
    /// And after the store that opens it: from [`ShutStep::Returned`] on.
    pub after_opening: Option<Bus>,
    /// A bit a word of the page, the first the lowest of the first: the
    /// loaded word is the command port's.
    pub equal: [u32; 2],
    /// The first word that is not: the loaded one, and the command port's.
    pub differs: Option<Differs>,
    /// The loads' cycles; zero for a read not reached.
    pub cycles: LoadCycles,
}

/// A word that is not the wanted one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Differs {
    /// Its number in the page.
    pub word: u32,
    pub loaded: u32,
    pub wanted: u32,
}

/// Core 0's instruction bus to the cache.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Bus {
    Open,
    Shut,
}

/// The steps of [`ReadShut`], in their order. From [`Self::Suspending`] to
/// [`Self::Compared`] each is written from SRAM.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, Schema)]
pub enum ShutStep {
    /// The request came; the record is cleared.
    Begun,
    /// The reads before the suspension ended.
    Suspending,
    /// A wait of the suspension failed: no load ran, the bus was opened.
    Refused,
    /// The fetch is suspended.
    Suspended,
    /// The loads ended, the bus still shut.
    Loaded,
    /// The words were compared, the bus still shut. The bus's opening, as
    /// [`Opening`] says, and the return follow with no word written between
    /// them, which would be a wait of its own.
    Compared,
    /// The code fetched over the bus runs again.
    Returned,
    /// The loads after it ended.
    Ended,
}

/// Where the shut reads ended early.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum ShutFailure {
    /// A read by the command port.
    Command,
    /// The entry did not read back.
    Entry,
    /// The lines' drop.
    Lines,
    /// The suspension's own waits.
    Suspension,
}

/// A page's words, as one read answered them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct PageRead {
    pub read: Read,
    pub words: FlashPage,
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
    /// The driver holds the controllers: the take ran.
    Driven,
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

oer_protocols_host_link_device::service! {
    /// The flash reset's requests: each a command the boot hart runs.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        ReadWords(ReadWords) => command read_words,
        ReadRecord(ReadRecord) => command read_record,
        Pulse(Pulse) => command pulse,
        ReadMmu(ReadMmu) => command read_mmu,
        ReadFlash(ReadFlash) => command read_flash,
        Take(Take) => command take,
        ReadShut(ReadShut) => command read_shut,
        ReadShutRecord(ReadShutRecord) => command read_shut_record,
        ReadPage(ReadPage) => command read_page,
    }
}

#[cfg(test)]
mod tests;
