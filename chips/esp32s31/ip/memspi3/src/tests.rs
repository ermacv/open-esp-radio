//! The command port's atoms and views over the journal, the PSRAM
//! answered by the command port's model: what each transaction set up,
//! what the PSRAM's registers hold after it, and each refusal giving back
//! what it was lent.

use core::cell::Cell;
use std::vec::Vec;

use oer_chips_esp32s31_pac::{
    command_port::psram::{dictionaries::Command, mr0, mr2},
    dictionaries::{DdrCommandEdge, MspiClockDivision},
    spi1_mem_s::{Memspi3Psram, dictionaries::ChipSelect},
};
use oer_chips_esp32s31_testing_models::{
    psram_command_port::{Completion, PsramCommandPort as Model, Transaction},
    regions,
};
use oer_portable_mmio::Block;
use oer_tools_test_journal::{
    Answers, AsWritten, Direction, JournalBlock, JournalLog, Read, Write, offset,
};

use super::*;

fn journal<A: Answers>(answers: A) -> (JournalLog<A>, JournalBlock) {
    let mut log = JournalLog::new(answers);
    let memory = log.block(regions::memspi3::REGION, 0);
    (log, memory)
}

fn port<A: Answers>(
    log: &JournalLog<A>,
    memory: JournalBlock,
) -> PsramCommandPort<oer_portable_mmio::hook::Hooked<'_, JournalLog<A>>> {
    PsramCommandPort::new(Memspi3Psram::new(
        Block::hooked(log, memory).expect("the words"),
    ))
}

fn view<A: Answers>(
    log: &JournalLog<A>,
    memory: JournalBlock,
) -> Memspi3Psram<oer_portable_mmio::hook::Hooked<'_, JournalLog<A>>> {
    Memspi3Psram::new(Block::hooked(log, memory).expect("the words"))
}

/// Run one transaction to its end over `port`: the views in order, each
/// refusal asked again up to `asks` times. `None` when it did not end.
fn transact<P: Placement>(
    port: &mut PsramCommandPort<P>,
    command: ModeRegisterCommand,
    output: Option<u32>,
    asks: usize,
) -> Option<u32> {
    let mut idle = port.idle().ok()?;
    idle.set_octal_ddr_mode();
    idle.configure(command);
    if let Some(word) = output {
        idle.set_output(word);
    }
    idle.select_psram();
    let mut running = idle.start().ok()?;
    for _ in 0..asks {
        match running.end() {
            Ok(ended) => return Some(ended.input()),
            Err(back) => running = back,
        }
    }
    None
}

const REGISTERS: [u8; 10] = [0x09, 0x8d, 0x05, 0, 0x40, 0, 0, 0, 0x02, 0];

#[test]
fn a_divider_refuses_zero_and_what_eight_bits_cannot_count() {
    assert_eq!(ClockDivider::new(0), None);
    assert_eq!(ClockDivider::new(1), Some(ClockDivider::Undivided));
    assert_eq!(
        ClockDivider::new(2),
        Some(ClockDivider::Divided { n: 1, h: 0 })
    );
    assert_eq!(
        ClockDivider::new(256),
        Some(ClockDivider::Divided { n: 255, h: 127 })
    );
    assert_eq!(ClockDivider::new(257), None);
}

#[test]
fn the_clock_divides_by_two_or_runs_undivided() {
    let (log, memory) = journal(AsWritten);
    let mut port = port(&log, memory);
    port.set_clock(ClockDivider::new(2).expect("two"));
    let clock = view(&log, memory).read_clock();
    assert_eq!(clock.clk_equ_sysclk(), MspiClockDivision::Divided);
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (1, 0, 1)
    );
    port.set_clock(ClockDivider::Undivided);
    let clock = view(&log, memory).read_clock();
    assert_eq!(clock.clk_equ_sysclk(), MspiClockDivision::Undivided);
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (0, 0, 0)
    );
}

#[test]
fn a_mode_register_read_answers_the_pair_in_octal_ddr_at_the_psram_s_chip_select() {
    let (log, memory) = journal(Model::new(REGISTERS, Completion::AfterBusyReads(3)));
    let input = transact(
        &mut port(&log, memory),
        ModeRegisterCommand::Read(mr2::ADDRESS),
        None,
        4,
    );
    assert_eq!(input, Some(u32::from(u16::from_le_bytes([0x05, 0]))));
    assert_eq!(
        log.answers().transactions(),
        [Transaction {
            command: Some(Command::ModeRegisterRead),
            address: 2,
            output: 0
        }]
    );
    let words = view(&log, memory);
    let ctrl = words.read_ctrl();
    assert!(ctrl.fdout_oct() && ctrl.fdin_oct() && ctrl.faddr_oct() && ctrl.fcmd_oct());
    assert!(ctrl.fastrd_mode() && !ctrl.fread_quad() && !ctrl.fcmd_quad());
    assert!(words.read_ddr().en() && words.read_ddr().cmd_dis() == DdrCommandEdge::Dual);
    let user = words.read_user();
    assert!(user.usr_command() && user.usr_addr() && user.usr_miso() && user.usr_dummy());
    assert!(!user.usr_mosi());
    assert_eq!(words.read_user2().usr_command_bitlen().get(), 15);
    assert_eq!(
        (
            words.read_user1().usr_addr_bitlen().get(),
            words.read_user1().usr_dummy_cyclelen().get()
        ),
        (31, 15),
        "a 32-bit address and 16 dummy cycles, each less one"
    );
    assert_eq!(words.read_miso_dlen().usr_miso_dbitlen().get(), 15);
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 0);
    assert!(
        words.read_cache_fctrl().cache_usr_addr_4byte(),
        "a 32-bit address needs the four-byte selector"
    );
    let misc = words.read_misc();
    assert!(misc.cs1_dis() == ChipSelect::Active && misc.cs0_dis() == ChipSelect::Disabled);
}

#[test]
fn a_mode_register_write_leaves_its_word_s_two_bytes_in_the_pair() {
    let (log, memory) = journal(Model::new(REGISTERS, Completion::AfterBusyReads(1)));
    let word = u32::from(u16::from_le_bytes([0x1a, 0x8d]));
    let ended = transact(
        &mut port(&log, memory),
        ModeRegisterCommand::Write(mr0::ADDRESS),
        Some(word),
        2,
    );
    assert!(ended.is_some());
    let registers = log.answers().registers();
    assert_eq!((registers[0], registers[1]), (0x1a, 0x8d));
    assert_eq!(registers[2..], REGISTERS[2..], "no other register");
    assert_eq!(
        log.answers().transactions(),
        [Transaction {
            command: Some(Command::ModeRegisterWrite),
            address: 0,
            output: word
        }]
    );
    let words = view(&log, memory);
    let user = words.read_user();
    assert!(user.usr_command() && user.usr_addr() && user.usr_mosi());
    assert!(!user.usr_miso() && !user.usr_dummy());
    assert_eq!(words.read_user1().usr_dummy_cyclelen().get(), 0);
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 15);
    assert_eq!(words.read_miso_dlen().usr_miso_dbitlen().get(), 0);
}

#[test]
fn a_transaction_that_never_ends_gives_its_running_view_back_at_every_ask() {
    let (log, memory) = journal(Model::new(REGISTERS, Completion::Never));
    let mut port = port(&log, memory);
    assert_eq!(
        transact(&mut port, ModeRegisterCommand::Read(mr0::ADDRESS), None, 50),
        None
    );
    assert!(port.idle().is_err(), "the port is not idle while it runs");
}

#[test]
fn the_port_is_lent_back_while_a_transaction_runs_and_idle_once_it_ended() {
    let (log, memory) = journal(Model::new(REGISTERS, Completion::AfterBusyReads(2)));
    let mut port = port(&log, memory);
    let mut idle = port.idle().ok().expect("idle at first");
    idle.configure(ModeRegisterCommand::Read(mr0::ADDRESS));
    let running = idle.start().ok().expect("started");
    drop(running);
    assert!(port.idle().is_err());
    assert!(port.idle().is_err());
    assert!(port.idle().is_ok(), "idle after its two busy reads");
}

/// The command word as a start of the user command writes it, taken from a
/// start over plain memory.
fn started_word() -> u32 {
    let (log, memory) = journal(AsWritten);
    let mut port = port(&log, memory);
    let idle = port.idle().ok().expect("idle");
    let _running = idle.start().ok().expect("started");
    log.accesses()
        .iter()
        .rev()
        .find(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .expect("the start wrote the command word")
}

/// The command word reads idle at the first read, then as a start left it.
struct BusyAtSecondRead {
    busy: u32,
    reads: Cell<u32>,
}

impl Answers for BusyAtSecondRead {
    fn written(&self, _: &Write) {}

    fn answer(&self, read: &Read) -> u32 {
        if read.offset != offset!(oer_chips_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
            return read.written();
        }
        let reads = self.reads.get();
        self.reads.set(reads + 1);
        if reads == 0 { 0 } else { self.busy }
    }
}

#[test]
fn a_start_the_hardware_does_not_take_gives_the_idle_view_back_unwritten() {
    let (log, memory) = journal(BusyAtSecondRead {
        busy: started_word(),
        reads: Cell::new(0),
    });
    let mut port = port(&log, memory);
    let idle = port.idle().ok().expect("idle at the first read");
    let before = log.accesses().len();
    let back = idle.start();
    assert!(back.is_err(), "refused, the view given back");
    let after: Vec<_> = log.accesses().into_iter().skip(before).collect();
    assert!(
        after
            .iter()
            .all(|access| access.direction == Direction::Read),
        "a refused start writes nothing"
    );
}
