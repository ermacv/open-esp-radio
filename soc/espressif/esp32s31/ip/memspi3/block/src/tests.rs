//! The command port's atoms and views over the journal, the PSRAM
//! answered by the command port's model: what each transaction set up,
//! what the PSRAM's registers hold after it, and each refusal giving back
//! what it was lent.

use core::cell::Cell;
use std::vec::Vec;

use oer_ip_ap_memory_octal_psram_model::Command;
use oer_portable_bus_contracts_command_port::Opcode;
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{
    Answers, AsWritten, Direction, JournalBlock, JournalLog, Read, Write, offset,
};
use oer_soc_espressif_esp32s31_ip_memspi3_model::Completion;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{DdrCommandEdge, MspiClockDivision},
    spi1_mem_s::{Memspi3Psram, dictionaries::ChipSelect},
};
use oer_soc_espressif_esp32s31_testing_models::{
    psram::{Psram as Model, Transaction as Started},
    regions,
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
) -> PsramCommandPort<oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<A>>> {
    PsramCommandPort::new(Memspi3Psram::new(
        Block::hooked(log, memory).expect("the words"),
    ))
}

fn view<A: Answers>(
    log: &JournalLog<A>,
    memory: JournalBlock,
) -> Memspi3Psram<oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<A>>> {
    Memspi3Psram::new(Block::hooked(log, memory).expect("the words"))
}

/// Run one transaction to its end over `port`: the views in order, each
/// refusal asked again up to `asks` times. `None` when it did not end.
fn transact<P: Placement>(
    port: &mut PsramCommandPort<P>,
    transaction: &Transaction<OctalDdr>,
    asks: usize,
) -> Option<u32> {
    let mut idle = port.idle().ok()?;
    idle.configure(transaction, ChipSelectLine::One);
    let mut running = idle.start().ok()?;
    for _ in 0..asks {
        match running.end() {
            Ok(ended) => return Some(ended.word(Index::constant::<0>())),
            Err(back) => running = back,
        }
    }
    None
}

/// A mode register read of the AP octal die at `address`, 16 dummy cycles.
fn read(address: u32) -> Transaction<OctalDdr> {
    Transaction {
        mode: OctalDdr,
        opcode: Opcode::constant::<16, 0x4040>(),
        address: AddressPhase::word(address),
        dummy: Dummy::constant::<16>(),
        data: Data::In {
            last_bit: Index::constant::<15>(),
        },
    }
}

/// A mode register write of the AP octal die at `address`.
fn write(address: u32, word: u32) -> Transaction<OctalDdr> {
    Transaction {
        mode: OctalDdr,
        opcode: Opcode::constant::<16, 0xc0c0>(),
        address: AddressPhase::word(address),
        dummy: Dummy::None,
        data: Data::Out {
            last_bit: Index::constant::<15>(),
            word,
        },
    }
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
    let input = transact(&mut port(&log, memory), &read(2), 4);
    assert_eq!(input, Some(u32::from(u16::from_le_bytes([0x05, 0]))));
    assert_eq!(
        log.answers().transactions(),
        [Started {
            command: Some(Command::ModeRegisterRead),
            address: 2,
            output: 0,
            dummy: Dummy::constant::<16>(),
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
    let ended = transact(&mut port(&log, memory), &write(0, word), 2);
    assert!(ended.is_some());
    let registers = log.answers().registers();
    assert_eq!((registers[0], registers[1]), (0x1a, 0x8d));
    assert_eq!(registers[2..], REGISTERS[2..], "no other register");
    assert_eq!(
        log.answers().transactions(),
        [Started {
            command: Some(Command::ModeRegisterWrite),
            address: 0,
            output: word,
            dummy: Dummy::None,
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
    assert_eq!(transact(&mut port, &read(0), 50), None);
    assert!(port.idle().is_err(), "the port is not idle while it runs");
}

#[test]
fn the_port_is_lent_back_while_a_transaction_runs_and_idle_once_it_ended() {
    let (log, memory) = journal(Model::new(REGISTERS, Completion::AfterBusyReads(2)));
    let mut port = port(&log, memory);
    let mut idle = port.idle().ok().expect("idle at first");
    idle.configure(&read(0), ChipSelectLine::One);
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
        if read.offset != offset!(oer_soc_espressif_esp32s31_pac::spi1_mem_s::cmd::OFFSET) {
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

#[test]
fn a_transaction_without_address_dummy_or_data_disables_those_phases() {
    let (log, memory) = journal(AsWritten);
    let mut port = port(&log, memory);
    let mut idle = port.idle().ok().expect("idle");
    idle.configure(&read(0), ChipSelectLine::One);
    idle.configure(
        &Transaction {
            mode: OctalDdr,
            opcode: Opcode::constant::<8, 0x06>(),
            address: AddressPhase::None,
            dummy: Dummy::None,
            data: Data::None,
        },
        ChipSelectLine::Zero,
    );
    let words = view(&log, memory);
    let user = words.read_user();
    assert!(user.usr_command());
    assert!(!user.usr_addr() && !user.usr_dummy() && !user.usr_mosi() && !user.usr_miso());
    assert_eq!(words.read_user2().usr_command_bitlen().get(), 7);
    assert_eq!(words.read_user2().usr_command_value(), 0x06);
    assert_eq!(
        (
            words.read_user1().usr_addr_bitlen().get(),
            words.read_user1().usr_dummy_cyclelen().get()
        ),
        (0, 0)
    );
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 0);
    assert_eq!(words.read_miso_dlen().usr_miso_dbitlen().get(), 0);
    let misc = words.read_misc();
    assert!(
        misc.cs0_dis() == ChipSelect::Active && misc.cs1_dis() == ChipSelect::Disabled,
        "the select given beside the transaction, alone"
    );
    assert!(
        words.read_cache_fctrl().cache_usr_addr_4byte(),
        "no address phase leaves the four-byte flag as it was"
    );
}

#[test]
fn an_address_of_another_length_than_32_bits_clears_the_four_byte_flag() {
    let (log, memory) = journal(AsWritten);
    let mut port = port(&log, memory);
    let mut idle = port.idle().ok().expect("idle");
    idle.configure(&read(0), ChipSelectLine::One);
    idle.configure(
        &Transaction {
            address: AddressPhase::Bits {
                last_bit: Index::constant::<23>(),
                value: 0x12_3456,
            },
            ..read(0)
        },
        ChipSelectLine::One,
    );
    let words = view(&log, memory);
    assert_eq!(words.read_user1().usr_addr_bitlen().get(), 23);
    assert_eq!(words.read_addr().usr_addr_value(), 0x12_3456);
    assert!(!words.read_cache_fctrl().cache_usr_addr_4byte());
}

#[test]
fn a_block_goes_out_whole_and_its_length_leaves_with_it() {
    let (log, memory) = journal(AsWritten);
    let mut port = port(&log, memory);
    let block = core::array::from_fn(|index| 0xa500 + index as u32);
    let sent = Transaction {
        data: Data::OutBlock(block),
        ..write(0x40, 0)
    };
    port.idle()
        .ok()
        .expect("idle")
        .configure(&sent, ChipSelectLine::One);
    let words = view(&log, memory);
    assert!(words.read_user().usr_mosi() && !words.read_user().usr_miso());
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 511);
    assert_eq!(
        Index::<OUTPUT_WORDS>::array().map(|index| words.read_w(index).buf()),
        block
    );
    port.idle()
        .ok()
        .expect("idle")
        .configure(&read(0), ChipSelectLine::One);
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 0);
}
