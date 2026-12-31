//! The analog I2C master over a run of its own.

use crate::analog::AnalogMaster;
use oer_ip_espressif_i2c_ana_mst_model::{AnalogAsWritten, AnalogSpace, HostScript};
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write};

/// The master alone: the words it does not own begin from the chip's facts and read as written.
#[derive(Debug)]
pub struct BusAlone<S>(pub AnalogMaster<S>);

impl BusAlone<AnalogAsWritten> {
    /// The master idle at once, over registers that read as written.
    pub const fn idle() -> Self {
        Self(crate::analog::idle_master())
    }
}

impl<S: AnalogSpace> BusAlone<S> {
    /// The master whose hosts are busy as `script` says, over `space`.
    pub const fn new(script: HostScript, space: S) -> Self {
        Self(AnalogMaster::new(script, space))
    }
}

impl<S: AnalogSpace> Answers for BusAlone<S> {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.0.read(block, read);
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        self.0.written(write);
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        crate::facts::of(region)
    }
}
