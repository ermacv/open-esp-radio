//! The baseband's divisions over a journal of register accesses: what one run does, and two runs
//! compared, each on a journal of its own.

use oer_ip_espressif_wifi_bb_block::{
    clocked::clocks,
    registers::{
        Agc, Channel, Clock as Gate, Configuration, LowRateReceiver, NoiseFloor, ReceiverAgc, SIZE,
    },
};
use oer_portable_machine_mmio::{Block, ClockedBy, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog, OneBlock, compare_runs};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

pub type Placed<'l, A> = Hooked<'l, JournalLog<A>, Unit>;

/// What the unit's facts say of each word.
mod facts {
    include!(concat!(env!("OUT_DIR"), "/words.rs"));
}
pub use facts::FACTS;

/// The receive block's clock, which a journal's memory does not ask for.
pub struct Clock;

impl<A: Answers> ClockedBy<clocks::Bus, Clock> for Placed<'_, A> {}

/// The divisions of the block, each over the words of one memory.
pub struct Baseband<'l, A: Answers> {
    pub agc: Agc<Placed<'l, A>>,
    pub receiver_agc: ReceiverAgc<Placed<'l, A>>,
    pub configuration: Configuration<Placed<'l, A>>,
    pub clock: Gate<Placed<'l, A>>,
    pub channel: Channel<Placed<'l, A>>,
    pub noise_floor: NoiseFloor<Placed<'l, A>>,
    pub low_rate: LowRateReceiver<Placed<'l, A>>,
}

/// `run` on the block over `log`, every word of its memory `fill` before it, and what it returned.
pub fn on_journal<A: Answers, R>(
    log: &mut JournalLog<A>,
    fill: u32,
    run: impl FnOnce(&mut Baseband<'_, A>) -> R,
) -> R {
    log.fill(fill);
    let log = &*log;
    run(&mut Baseband {
        agc: Agc::new(Block::hooked_at(log, Unit)),
        receiver_agc: ReceiverAgc::new(Block::hooked_at(log, Unit)),
        configuration: Configuration::new(Block::hooked_at(log, Unit)),
        clock: Gate::new(Block::hooked_at(log, Unit)),
        channel: Channel::new(Block::hooked_at(log, Unit)),
        noise_floor: NoiseFloor::new(Block::hooked_at(log, Unit)),
        low_rate: LowRateReceiver::new(Block::hooked_at(log, Unit)),
    })
}

/// `operation` and `expected`, each on a journal of its own, make the same accesses in the same order,
/// over memory of no bits and of every bit set.
pub fn same(
    operation: impl Fn(&mut Baseband<'_, OneBlock>),
    expected: impl Fn(&mut Baseband<'_, OneBlock>),
) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || OneBlock(&crate::on_journal::FACTS),
            |log| on_journal(log, fill, &operation),
            |log| on_journal(log, fill, &expected),
        );
        assert_eq!(difference, None);
    }
}
