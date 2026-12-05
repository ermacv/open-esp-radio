//! The devices of the PHY's blocks as models for the journal of register
//! accesses, in one value: each model is told of the writes of the words
//! it owns and answers their reads, and the answers not yet made models
//! answer the rest.

use oer_tools_test_journal::{Answers, Read, Write};

pub use crate::peripherals::analog_bus::model::{AnalogMaster, AsStored, HostScript, Register};

pub use super::{
    memory::model::PbusTable,
    pbus::model::{ModemEnables, Pbus, PbusScript, WifiBaseband},
};

/// The device models of a run, and `rest`, the answers of every other word.
#[derive(Debug)]
pub struct PhyDevices<A, F = AsStored> {
    /// The analog I2C master and the register file behind it.
    pub analog: AnalogMaster<F>,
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
    /// The models scripted by `pbus` and `wifi_baseband`, the analog master
    /// idle at once with its registers as written, over `rest`.
    pub const fn new(pbus: PbusScript, wifi_baseband: WifiBaseband, rest: A) -> Self {
        Self::with_analog(pbus, wifi_baseband, AnalogMaster::idle(), rest)
    }
}

impl<A, F> PhyDevices<A, F> {
    /// The models scripted by `pbus` and `wifi_baseband`, the analog master
    /// `analog`, over `rest`.
    pub const fn with_analog(
        pbus: PbusScript,
        wifi_baseband: WifiBaseband,
        analog: AnalogMaster<F>,
        rest: A,
    ) -> Self {
        Self {
            analog,
            pbus: Pbus::new(pbus),
            modem: ModemEnables::new(wifi_baseband),
            pbus_table: PbusTable::new(),
            rest,
        }
    }
}

impl<A: Answers, F: Fn(Register) -> u8> Answers for PhyDevices<A, F> {
    fn written(&self, write: &Write) {
        self.analog.written(write);
        self.pbus.written(write);
        self.modem.written(write);
        self.pbus_table.written(write);
        self.rest.written(write);
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        self.analog
            .answer(read)
            .or_else(|| self.pbus.answer(read))
            .or_else(|| self.modem.answer(read))
            .unwrap_or_else(|| self.rest.answer(read))
    }
}
