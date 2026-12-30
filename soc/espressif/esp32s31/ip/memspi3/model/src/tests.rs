//! The port's model over the journal, the device behind it a fixed
//! answer: what a start takes from the words, what the busy bit and the
//! first data word read.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Answers, JournalLog};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::spi1_mem_s::Memspi3Psram;

use super::*;

extern crate std;

/// The block's region.
const REGION: Region = match Address::<Image>::of_usize(instances::memspi3::BASE) {
    Some(base) => match Region::new("memspi3", base, offset!(instances::memspi3::SIZE)) {
        Some(region) => region,
        None => panic!("an instance ends inside the 32-bit space"),
    },
    None => panic!("an instance's base fits 32 bits"),
};

/// The port, a device that answers every start with `input`, and the
/// starts seen.
struct Fixture {
    port: CommandPort,
    input: Option<u32>,
    started: Cell<Vec<Started>>,
}

impl Answers for Fixture {
    fn facts(
        &self,
        region: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        oer_soc_espressif_esp32s31_testing_models::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if let Some(started) = self.port.written(block, write) {
            let mut seen = self.started.take();
            seen.push(started);
            self.started.set(seen);
            self.port.load(self.input.map(first));
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
    }
}

/// The data words of a transaction whose first is `word`.
fn first(word: u32) -> [u32; DATA_WORDS] {
    let mut words = [0; DATA_WORDS];
    words[0] = word;
    words
}

fn journal(completion: Completion, input: Option<u32>) -> JournalLog<Fixture> {
    JournalLog::new(Fixture {
        port: CommandPort::new(REGION, completion),
        input,
        started: Cell::new(Vec::new()),
    })
}

fn words(
    log: &JournalLog<Fixture>,
) -> Memspi3Psram<
    oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<Fixture>, instances::Memspi3>,
> {
    Memspi3Psram::new(Block::hooked_at(log, instances::Memspi3))
}

fn started(log: &JournalLog<Fixture>) -> Vec<Started> {
    let seen = log.answers().started.take();
    log.answers().started.set(seen.clone());
    seen
}

#[test]
fn a_start_takes_the_command_address_output_and_dummy_from_the_words() {
    let log = journal(Completion::AfterBusyReads(1), Some(0x0d05));
    let mut words = words(&log);
    words.modify_user2(|w| {
        w.set_usr_command_value(0x4040);
    });
    words.modify_addr(|w| {
        w.set_usr_addr_value(8);
    });
    words.modify_user(|w| {
        w.set_usr_dummy();
    });
    words.modify_user1(|w| {
        w.set_usr_dummy_cyclelen(U32::constant::<15>());
    });
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(
        started(&log),
        [Started {
            opcode: 0x4040,
            address: 8,
            output: [0; DATA_WORDS],
            dummy: Dummy::constant::<16>(),
        }]
    );
    assert!(words.cmd_usr_busy(), "one busy read");
    assert!(!words.cmd_usr_busy(), "then its end");
    assert_eq!(
        words.read_w(Index::constant::<0>()).buf(),
        0x0d05,
        "the device's answer"
    );
}

/// A phase that an earlier stage left on is the transaction's, though the code never wrote its word.
#[test]
fn a_start_takes_what_an_earlier_stage_left_in_the_words() {
    let log = journal(Completion::AfterBusyReads(0), None);
    log.lend(instances::Memspi3, |block| {
        let mut image = block.image();
        let mut words = Memspi3Psram::host(&mut image).unwrap();
        words.modify_user(|w| {
            w.set_usr_dummy();
        });
        words.modify_user1(|w| {
            w.set_usr_dummy_cyclelen(U32::constant::<15>());
        });
        drop(words);
        block.replace(&image);
    });
    assert!(words(&log).start_cmd_usr().is_ok());
    assert_eq!(started(&log)[0].dummy, Dummy::constant::<16>());
}

#[test]
fn a_start_without_a_dummy_phase_has_none_and_an_unanswered_one_reads_as_written() {
    let log = journal(Completion::AfterBusyReads(0), None);
    let mut words = words(&log);
    words.modify_user1(|w| {
        w.set_usr_dummy_cyclelen(U32::constant::<15>());
    });
    words.write_w(Index::constant::<0>(), 0x1234);
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(started(&log)[0].dummy, Dummy::None, "the phase is off");
    assert_eq!(started(&log)[0].output, first(0x1234));
    assert!(!words.cmd_usr_busy());
    assert_eq!(words.read_w(Index::constant::<0>()).buf(), 0x1234);
}

#[test]
fn a_transaction_that_never_ends_reads_busy_and_another_word_starts_nothing() {
    let log = journal(Completion::Never, None);
    let mut words = words(&log);
    words.modify_user2(|w| {
        w.set_usr_command_value(0x4040);
    });
    assert!(started(&log).is_empty(), "a write of another word");
    assert!(words.start_cmd_usr().is_ok());
    for _ in 0..8 {
        assert!(words.cmd_usr_busy());
    }
    assert_eq!(started(&log).len(), 1);
}

#[test]
fn every_data_word_goes_out_and_an_answer_covers_them_all() {
    let log = journal(Completion::AfterBusyReads(0), Some(7));
    let mut words = words(&log);
    for index in Index::<DATA_WORDS>::every() {
        words.write_w(index, 100 + index.to_u32());
    }
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(
        started(&log)[0].output,
        core::array::from_fn(|index| 100 + index as u32)
    );
    assert_eq!(
        Index::<DATA_WORDS>::array().map(|index| words.read_w(index).buf()),
        first(7)
    );
}
