//! The port over the journal, the device behind it a fixed answer: what a start takes from the
//! words, what the command word and the data words read over the run's time.

extern crate std;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog, RunDuration};
use oer_soc_espressif_esp32s31_pac::{instances, spi1_mem_s::Memspi3Psram};
use std::{cell::RefCell, vec::Vec};

use super::*;
use crate::regions;

/// The port, a device that answers every start with `input`, and the starts seen.
struct Fixture {
    port: CommandPort,
    input: Option<[u32; DATA_WORDS]>,
    started: RefCell<Vec<Started>>,
}

impl Answers for Fixture {
    fn facts(&self, region: Region) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        crate::facts::of(region)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if let Some(started) = self.port.written(block, write) {
            self.started.borrow_mut().push(started);
            self.port.load(self.input);
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
    }
}

type Log = JournalLog<Fixture>;

fn over(port: CommandPort, input: Option<[u32; DATA_WORDS]>) -> Log {
    JournalLog::new(Fixture {
        port,
        input,
        started: RefCell::new(Vec::new()),
    })
}

/// The flash's port, a transaction ending as `ends` says.
fn journal(ends: HostIdle, input: Option<[u32; DATA_WORDS]>) -> Log {
    over(CommandPort::new(regions::spi1::REGION, ends), input)
}

fn words(log: &Log) -> Spi1Flash<Hooked<'_, Log, instances::Spi1>> {
    Spi1Flash::new(Block::hooked_at(log, instances::Spi1))
}

fn started(log: &Log) -> Vec<Started> {
    log.answers().started.borrow().clone()
}

/// The run goes on by `micros`.
fn pass(log: &Log, micros: u64) {
    log.time().advance(RunDuration::from_micros(micros));
}

const fn micros(micros: u64) -> Duration {
    Duration::from_micros(micros)
}

/// Each data word its own index, in every byte.
fn answer() -> [u32; DATA_WORDS] {
    Index::<DATA_WORDS>::array().map(|index| 0x0101_0101_u32.wrapping_mul(index.to_u32()))
}

#[test]
fn a_start_takes_its_phases_from_the_words_and_its_answer_comes_with_its_end() {
    let log = journal(HostIdle::AfterEachCommand(micros(2)), Some(answer()));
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
    for index in Index::<DATA_WORDS>::every() {
        words.write_w(index, 100 + index.to_u32());
    }
    assert!(started(&log).is_empty(), "no write of another word starts");
    assert!(words.start_cmd_usr().is_ok());
    let output = Index::<DATA_WORDS>::array().map(|index| 100 + index.to_u32());
    assert_eq!(
        started(&log),
        [Started {
            opcode: 0xbb,
            address: 0x2000,
            output,
            dummy: Dummy::constant::<2>(),
            input: Some(Index::constant::<127>()),
        }]
    );
    let data = || Index::<DATA_WORDS>::array().map(|index| words.read_w(index).buf());
    pass(&log, 1);
    assert!(words.read_cmd().usr(), "it runs");
    assert_eq!(data(), output, "no answer while it runs");
    pass(&log, 1);
    assert!(!words.read_cmd().usr(), "its end");
    assert_eq!(data(), answer());
}

/// The PSRAM's block, read by its own view: the same port.
#[test]
fn the_psram_s_block_has_the_same_port() {
    let log = over(
        CommandPort::new(
            regions::memspi3::REGION,
            HostIdle::AfterEachCommand(micros(1)),
        ),
        Some(answer()),
    );
    let mut words = Memspi3Psram::new(Block::hooked_at(&log, instances::Memspi3));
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
            input: None,
        }]
    );
    assert!(words.cmd_usr_busy());
    pass(&log, 1);
    assert!(!words.cmd_usr_busy());
    assert_eq!(
        words.read_w(Index::constant::<15>()).buf(),
        0x0f0f_0f0f,
        "the device's answer"
    );
}

/// A phase that an earlier stage left on is the transaction's, though the code never wrote its word.
#[test]
fn a_start_takes_what_an_earlier_stage_left_in_the_words() {
    let log = journal(HostIdle::AtFirstRead, None);
    log.lend(instances::Spi1, |block| {
        let mut image = block.image();
        let mut words = Spi1Flash::host(&mut image).unwrap();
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
fn a_phase_that_is_off_has_no_length_and_an_unanswered_transaction_leaves_the_data() {
    let log = journal(HostIdle::AtFirstRead, None);
    let mut words = words(&log);
    words.modify_user1(|w| {
        w.set_usr_dummy_cyclelen(U32::constant::<15>());
    });
    words.modify_miso_dlen(|w| {
        w.set_usr_miso_dbitlen(U32::constant::<31>());
    });
    words.write_w(Index::constant::<0>(), 0x1234);
    assert!(words.start_cmd_usr().is_ok());
    assert_eq!(
        (started(&log)[0].dummy, started(&log)[0].input),
        (Dummy::None, None)
    );
    assert!(!words.read_cmd().usr());
    assert_eq!(words.read_w(Index::constant::<0>()).buf(), 0x1234);
}

#[test]
fn a_transaction_that_never_ends_runs_until_the_reset() {
    let log = journal(HostIdle::NeverAfterCommand, Some(answer()));
    let mut words = words(&log);
    assert!(!words.read_cmd().usr(), "idle before the first");
    words.modify_clock(|w| {
        w.set_clk_equ_sysclk();
    });
    assert!(words.start_cmd_usr().is_ok());
    pass(&log, 1_000_000);
    assert!(words.read_cmd().usr(), "it runs");
    log.answers().port.reset();
    log.lend(instances::Spi1, |block| {
        block.replace(&crate::facts::at_reset(regions::spi1::REGION));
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
}

/// Another's command holds the port over its stretch alone, and starts nothing of ours.
#[test]
fn a_command_of_another_stands_over_its_own_time() {
    const OTHERS: &[Foreign] = &[
        Foreign {
            bits: cmd::USR_MASK,
            begins: Begins::At(micros(0)),
            lasts: micros(2),
        },
        Foreign {
            bits: cmd::FLASH_PE_MASK,
            begins: Begins::At(micros(3)),
            lasts: micros(1),
        },
    ];
    let port = CommandPort::beside(regions::spi1::REGION, HostIdle::AtFirstRead, OTHERS);
    let log = over(port, None);
    let mut words = words(&log);
    let mut seen = Vec::new();
    for _ in 0..5 {
        let word = words.read_cmd();
        seen.push((word.usr(), word.flash_pe()));
        assert_eq!(
            words.start_cmd_usr().is_err(),
            word.usr() || word.flash_pe()
        );
        pass(&log, 1);
    }
    assert_eq!(
        seen,
        [
            (true, false),
            (true, false),
            (false, false),
            (false, true),
            (false, false)
        ]
    );
    assert_eq!(started(&log).len(), 2, "a refused start starts nothing");
}

/// Another's command that slips in behind the look at the port refuses the start once.
#[test]
fn a_command_of_another_may_begin_as_ours_is_set_up() {
    const SLIPS_IN: &[Foreign] = &[Foreign {
        bits: cmd::FLASH_PE_MASK,
        begins: Begins::WithTheSetUp,
        lasts: micros(1),
    }];
    let port = CommandPort::beside(regions::spi1::REGION, HostIdle::AtFirstRead, SLIPS_IN);
    let log = over(port, None);
    let mut words = words(&log);
    assert!(!words.read_cmd().flash_pe(), "idle at the look");
    words.modify_addr(|w| {
        w.set_usr_addr_value(1);
    });
    assert!(words.start_cmd_usr().is_err());
    pass(&log, 1);
    assert!(words.start_cmd_usr().is_ok());
}
