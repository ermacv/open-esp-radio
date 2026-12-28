//! The baseband's divisions over a journal of register accesses: what one run does, and two runs
//! compared, each on a journal of its own.

use oer_ip_espressif_wifi_bb_block::{
    clocked::{ClockedBy, clocks},
    registers::{
        Agc, Channel, Clock as Gate, Configuration, LowRateReceiver, NoiseFloor, ReceiverAgc, SIZE,
    },
};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, AsWritten, JournalLog, Region, compare_runs};
use oer_portable_values_address_space::Address;

const REGION: Region = match Region::new("wifi_bb", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block's words are a region"),
};

pub type Placed<'l, A> = Hooked<'l, JournalLog<A>>;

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
    const HOLDS: &str = "the memory holds the block";
    let memory = log.block(REGION, fill);
    let log = &*log;
    run(&mut Baseband {
        agc: Agc::new(Block::hooked(log, memory).expect(HOLDS)),
        receiver_agc: ReceiverAgc::new(Block::hooked(log, memory).expect(HOLDS)),
        configuration: Configuration::new(Block::hooked(log, memory).expect(HOLDS)),
        clock: Gate::new(Block::hooked(log, memory).expect(HOLDS)),
        channel: Channel::new(Block::hooked(log, memory).expect(HOLDS)),
        noise_floor: NoiseFloor::new(Block::hooked(log, memory).expect(HOLDS)),
        low_rate: LowRateReceiver::new(Block::hooked(log, memory).expect(HOLDS)),
    })
}

/// `operation` and `expected`, each on a journal of its own, make the same accesses in the same order,
/// over memory of no bits and of every bit set.
pub fn same(
    operation: impl Fn(&mut Baseband<'_, AsWritten>),
    expected: impl Fn(&mut Baseband<'_, AsWritten>),
) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || AsWritten,
            |log| on_journal(log, fill, &operation),
            |log| on_journal(log, fill, &expected),
        );
        assert_eq!(difference, None);
    }
}
