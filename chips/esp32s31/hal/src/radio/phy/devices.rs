//! The devices of the PHY's blocks as models for the journal of register
//! accesses, in one value: each model is told of the writes of the words
//! it owns and answers their reads, and the answers not yet made models
//! answer the rest.

use oer_tools_test_journal::{Answers, Read, Write};

pub use super::{
    memory::model::PbusTable,
    pbus::model::{ModemEnables, Pbus, PbusScript, WifiBaseband},
};

/// The device models of a run, and `rest`, the answers of every other word.
#[derive(Debug)]
pub struct PhyDevices<A> {
    /// PBUS's force test.
    pub pbus: Pbus,
    /// The modem's enables.
    pub modem: ModemEnables,
    /// The PBUS table memory.
    pub pbus_table: PbusTable,
    /// The answers of the words no model owns.
    pub rest: A,
}

impl<A> PhyDevices<A> {
    /// The models scripted by `pbus` and `wifi_baseband`, over `rest`.
    pub const fn new(pbus: PbusScript, wifi_baseband: WifiBaseband, rest: A) -> Self {
        Self {
            pbus: Pbus::new(pbus),
            modem: ModemEnables::new(wifi_baseband),
            pbus_table: PbusTable::new(),
            rest,
        }
    }
}

impl<A: Answers> Answers for PhyDevices<A> {
    fn written(&self, write: &Write) {
        self.pbus.written(write);
        self.modem.written(write);
        self.pbus_table.written(write);
        self.rest.written(write);
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        self.pbus
            .answer(read)
            .or_else(|| self.modem.answer(read))
            .unwrap_or_else(|| self.rest.answer(read))
    }
}
