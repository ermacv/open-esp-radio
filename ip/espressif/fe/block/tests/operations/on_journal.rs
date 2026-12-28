//! The front end's divisions over a journal of register accesses, for the tests of its operations:
//! what one run does, and two runs compared, each on a journal of its own over fresh models.

use oer_ip_espressif_fe_block::registers::{
    Clocks, Estimator, Pbus, PbusMemory, ReceiveDcOffset, SIZE,
};
use oer_ip_espressif_fe_model::{
    estimator::{self, EstimatorScript},
    pbus::{self, PbusScript},
};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    Answers, AsWritten, JournalLog, Read, Region, Write, compare_runs, host_idle::HostIdle,
};
use oer_portable_values_address_space::Address;

pub const REGION: Region = match Region::new("fe", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block's words are a region"),
};

type Placed<'l, A> = Hooked<'l, JournalLog<A>>;

/// The divisions of the block, each over the words of one memory.
pub struct FrontEnd<'l, A: Answers> {
    pub pbus: Pbus<Placed<'l, A>>,
    pub memory: PbusMemory<Placed<'l, A>>,
    pub estimator: Estimator<Placed<'l, A>>,
    pub receive_dc_offset: ReceiveDcOffset<Placed<'l, A>>,
    pub clocks: Clocks<Placed<'l, A>>,
}

/// The block's devices: PBUS and the estimator, which reads the levels that PBUS forces.
pub struct Devices {
    pub pbus: pbus::Pbus,
    pub estimator: estimator::Estimator,
}

impl Devices {
    /// PBUS idle at its first read, the estimator as `script` says.
    pub fn new(script: EstimatorScript) -> Self {
        Self {
            pbus: pbus::Pbus::new(PbusScript::Idle(HostIdle::AtFirstRead)),
            estimator: estimator::Estimator::new(script),
        }
    }
}

impl Answers for Devices {
    fn written(&self, write: &Write) {
        self.pbus.written(write);
        self.estimator.written(write);
    }

    fn answer(&self, read: &Read) -> u32 {
        self.pbus
            .answer(read)
            .or_else(|| self.estimator.answer(read, &self.pbus))
            .unwrap_or_else(|| AsWritten.answer(read))
    }
}

/// `run` on the block over `log`, every word of its memory `fill` before it, and what it returned.
pub fn on_journal<A: Answers, R>(
    log: &mut JournalLog<A>,
    fill: u32,
    run: impl FnOnce(&mut FrontEnd<'_, A>) -> R,
) -> R {
    const HOLDS: &str = "the memory holds the block";
    let memory = log.block(REGION, fill);
    let log = &*log;
    run(&mut FrontEnd {
        pbus: Pbus::new(Block::hooked(log, memory).expect(HOLDS)),
        memory: PbusMemory::new(Block::hooked(log, memory).expect(HOLDS)),
        estimator: Estimator::new(Block::hooked(log, memory).expect(HOLDS)),
        receive_dc_offset: ReceiveDcOffset::new(Block::hooked(log, memory).expect(HOLDS)),
        clocks: Clocks::new(Block::hooked(log, memory).expect(HOLDS)),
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
