//! The port's model over the journal, the device behind it a fixed
//! answer: what a start takes from the words, what the command word and
//! the data words read, and what the controller's reset leaves.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Answers, JournalLog};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::bits::U32;

use super::*;

extern crate std;

/// The block's region.
const REGION: Region = match Address::<Image>::of_usize(instances::spi1::BASE) {
    Some(base) => match Region::new("spi1", base, offset!(instances::spi1::SIZE)) {
        Some(region) => region,
        None => panic!("an instance ends inside the 32-bit space"),
    },
    None => panic!("an instance's base fits 32 bits"),
};

/// The port, a device that answers every start with `input`, and the
/// starts seen.
struct Fixture {
    port: CommandPort,
    input: Option<[u32; DATA_WORDS]>,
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
            self.port.load(self.input);
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
    }
}

fn journal(completion: Completion, input: Option<[u32; DATA_WORDS]>) -> JournalLog<Fixture> {
    JournalLog::new(Fixture {
        port: CommandPort::new(REGION, completion),
        input,
        started: Cell::new(Vec::new()),
    })
}

fn words(
    log: &JournalLog<Fixture>,
) -> Spi1Flash<oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<Fixture>, instances::Spi1>> {
    Spi1Flash::new(Block::hooked_at(log, instances::Spi1))
}

fn started(log: &JournalLog<Fixture>) -> Vec<Started> {
    let seen = log.answers().started.take();
    log.answers().started.set(seen.clone());
    seen
}

/// Each data word its own index, in every byte.
fn answer() -> [u32; DATA_WORDS] {
    Index::<DATA_WORDS>::array().map(|index| 0x0101_0101_u32.wrapping_mul(index.to_u32()))
}

#[test]
fn a_start_takes_the_command_address_dummy_and_input_from_the_words() {
    let log = journal(Completion::AfterBusyReads(1), Some(answer()));
    let mut words = words(&log);
    words.modify_user2(|w| {
        w.set_usr_command_value(0xbb);
    });
    words.modify_addr(|w| {
        w.set_usr_addr_value(0x2000);
    });
    words.modify_user(|w| {
        w.set_usr_dummy().set_usr_miso();
    });
    words.modify_user1(|w| {
        w.set_usr_dummy_cyclelen(U32::constant::<1>());
    });
    words.modify_miso_dlen(|w| {
        w.set_usr_miso_dbitlen(U32::constant::<127>());
    });
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(
        started(&log),
        [Started {
            opcode: 0xbb,
            address: 0x2000,
            dummy: Dummy::constant::<2>(),
            input: Some(Index::constant::<127>()),
        }]
    );
    assert!(words.read_cmd().usr(), "one read finds it running");
    assert!(!words.read_cmd().usr(), "then its end");
    assert_eq!(words.read_w(Index::constant::<0>()).buf(), 0);
    assert_eq!(
        words.read_w(Index::constant::<15>()).buf(),
        0x0f0f_0f0f,
        "the device's answer"
    );
}

#[test]
fn a_start_without_a_dummy_or_an_input_phase_has_none_and_an_unanswered_one_reads_as_written() {
    let log = journal(Completion::AfterBusyReads(0), None);
    let mut words = words(&log);
    words.modify_user1(|w| {
        w.set_usr_dummy_cyclelen(U32::constant::<15>());
    });
    words.modify_miso_dlen(|w| {
        w.set_usr_miso_dbitlen(U32::constant::<31>());
    });
    words.write_w(Index::constant::<0>(), 0x1234);
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(started(&log)[0].dummy, Dummy::None, "the phase is off");
    assert_eq!(started(&log)[0].input, None, "the phase is off");
    assert!(!words.read_cmd().usr());
    assert_eq!(words.read_w(Index::constant::<0>()).buf(), 0x1234);
}

#[test]
fn a_transaction_that_never_ends_reads_running_and_another_word_starts_nothing() {
    let log = journal(Completion::Never, None);
    let mut words = words(&log);
    words.modify_user2(|w| {
        w.set_usr_command_value(0xbb);
    });
    assert!(started(&log).is_empty(), "a write of another word");
    assert!(words.start_cmd_usr().is_ok());
    for _ in 0..8 {
        assert!(words.read_cmd().usr());
    }
    words.modify_user2(|w| {
        w.set_usr_command_value(0x0b);
    });
    assert_eq!(started(&log).len(), 1);
}

#[test]
fn a_reset_ends_the_transaction_and_gives_each_word_its_reset_value_until_it_is_written() {
    let log = journal(Completion::Never, Some(answer()));
    let mut words = words(&log);
    words.modify_clock(|w| {
        w.set_clk_equ_sysclk();
    });
    // A word the reset leaves zero.
    words.modify_timing_cali(|w| {
        w.set_timing_cali();
    });
    assert!(words.start_cmd_usr().is_ok());
    assert!(words.read_cmd().usr(), "it runs");
    log.answers().port.reset();
    log.lend(instances::Spi1, |block| {
        block.replace(&oer_soc_espressif_esp32s31_testing_models::facts::at_reset(
            REGION,
        ));
    });
    assert!(!words.read_cmd().usr(), "the reset ended it");
    assert_eq!(
        words.read_w(Index::constant::<15>()).buf(),
        0,
        "the device's answer is gone"
    );
    // SOURCE: HW_S31_FLASH_RESET_WORDS_20261221: the facts give what the board's reset left.
    assert_eq!(words.read_ctrl().record_word(), 0x002c_a00c);
    assert_eq!(words.read_clock().record_word(), 0x0003_0103);
    assert_eq!(words.read_user().record_word(), 0x8000_0000);
    assert_eq!(words.read_user1().record_word(), 0x5c00_0007);
    assert_eq!(words.read_user2().record_word(), 0x7000_0000);
    assert_eq!(words.read_timing_cali().record_word(), 0);
    // A word written after the reset reads as written; the others keep
    // the reset's.
    words.modify_user2(|w| {
        w.set_usr_command_value(0xbb);
    });
    assert_eq!(words.read_user2().record_word(), 0x7000_00bb);
    assert_eq!(words.read_user1().record_word(), 0x5c00_0007);
    // A start after it takes the words as the reset left them: no dummy
    // phase, no input.
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(
        started(&log).last(),
        Some(&Started {
            opcode: 0xbb,
            address: 0,
            dummy: Dummy::None,
            input: None,
        })
    );
}
