//! The front end's divisions over a journal of register accesses, for the tests of its operations:
//! what one run does, and two runs compared, each on a journal of its own over fresh models.

use oer_ip_espressif_fe_block::registers::{
    Agc, Baseband, Clocks, Estimator, Frequency, FrontEndData, Pbus, PbusMemory, ReceiveDcOffset,
    SIZE,
};
use oer_ip_espressif_fe_model::{
    estimator::{self, EstimatorScript},
    frequency::FrequencySynthesizer,
    pbus::{self, PbusScript},
    power_detector::{Sar, SarScript},
    transmit_dc_offset::{TxDcMeasurement, TxDcScript},
};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, RunTime, Write, compare_runs, host_idle::HostIdle,
};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

pub type Placed<'l, A> = Hooked<'l, JournalLog<A>, Unit>;

/// The divisions of the block, each over the words of one memory.
pub struct FrontEnd<'l, A: Answers> {
    pub pbus: Pbus<Placed<'l, A>>,
    pub memory: PbusMemory<Placed<'l, A>>,
    pub estimator: Estimator<Placed<'l, A>>,
    pub receive_dc_offset: ReceiveDcOffset<Placed<'l, A>>,
    pub clocks: Clocks<Placed<'l, A>>,
    pub baseband: Baseband<Placed<'l, A>>,
    pub frequency: Frequency<Placed<'l, A>>,
    pub agc: Agc<Placed<'l, A>>,
    pub data: FrontEndData<Placed<'l, A>>,
    /// The run's time, which a test moves on where a device takes its own.
    pub time: &'l RunTime,
}

/// The block's devices: PBUS, the estimator and the power detector's converter, which read what PBUS
/// forces, the synthesizer and the measurement of the transmitter's DC offset.
pub struct Devices {
    pub pbus: pbus::Pbus,
    pub estimator: estimator::Estimator,
    pub frequency: FrequencySynthesizer,
    pub sar: Sar,
    pub tx_dc: TxDcMeasurement,
}

impl Devices {
    /// PBUS idle at its first read, the estimator as `script` says, the others quiet.
    pub fn new(script: EstimatorScript) -> Self {
        Self {
            pbus: pbus::Pbus::new(PbusScript::Idle(HostIdle::AtFirstRead)),
            estimator: estimator::Estimator::new(script),
            frequency: FrequencySynthesizer::new(0),
            sar: Sar::new(SarScript::QUIET),
            tx_dc: TxDcMeasurement::new(TxDcScript::QUIET),
        }
    }
}

impl Answers for Devices {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::FE)
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.pbus.read(block, read);
        self.estimator.read(block, read, &self.pbus);
        self.frequency.read(block, read);
        self.sar.read(block, read, &self.pbus);
        self.tx_dc.read(block, read, &self.pbus);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.pbus.written(write);
        self.estimator.written(write);
        self.frequency.written(block, write);
        self.sar.written(write);
        self.tx_dc.written(write);
    }
}

/// `run` on the block over `log`, every word of its memory `fill` before it, and what it returned.
pub fn on_journal<A: Answers, R>(
    log: &mut JournalLog<A>,
    fill: u32,
    run: impl FnOnce(&mut FrontEnd<'_, A>) -> R,
) -> R {
    log.fill(fill);
    let log = &*log;
    run(&mut FrontEnd {
        pbus: Pbus::new(Block::hooked_at(log, Unit)),
        memory: PbusMemory::new(Block::hooked_at(log, Unit)),
        estimator: Estimator::new(Block::hooked_at(log, Unit)),
        receive_dc_offset: ReceiveDcOffset::new(Block::hooked_at(log, Unit)),
        clocks: Clocks::new(Block::hooked_at(log, Unit)),
        baseband: Baseband::new(Block::hooked_at(log, Unit)),
        frequency: Frequency::new(Block::hooked_at(log, Unit)),
        agc: Agc::new(Block::hooked_at(log, Unit)),
        data: FrontEndData::new(Block::hooked_at(log, Unit)),
        time: log.time(),
    })
}

/// `operation` and `expected`, each on a journal of its own over the models `make` builds and
/// memory of `fill`, make the same accesses in the same order.
pub fn same<A: Answers>(
    make: impl Fn() -> A,
    fill: u32,
    operation: impl FnOnce(&mut FrontEnd<'_, A>),
    expected: impl FnOnce(&mut FrontEnd<'_, A>),
) {
    let difference = compare_runs(
        make,
        |log| on_journal(log, fill, operation),
        |log| on_journal(log, fill, expected),
    );
    assert_eq!(difference, None);
}

/// Every device quiet.
pub fn quiet() -> Devices {
    Devices::new(EstimatorScript::QUIET)
}

/// The devices, the power detector's converter and the DC offset's measurement as `sar` and `tx_dc`
/// say.
pub fn devices(sar: SarScript, tx_dc: TxDcScript) -> Devices {
    let mut devices = quiet();
    devices.sar = Sar::new(sar);
    devices.tx_dc = TxDcMeasurement::new(tx_dc);
    devices
}

/// [`same`] over memory of no bits and of every bit set.
pub fn same_over_fills<A: Answers>(
    make: impl Fn() -> A,
    operation: impl Fn(&mut FrontEnd<'_, A>),
    expected: impl Fn(&mut FrontEnd<'_, A>),
) {
    for fill in [0, u32::MAX] {
        same(&make, fill, &operation, &expected);
    }
}
