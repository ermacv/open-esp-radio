//! The command port's atoms and views over the journal, the PSRAM
//! answered by the command port's model: what each transaction set up,
//! what the PSRAM's registers hold after it, and each refusal giving back
//! what it was lent.

use std::{cell::RefCell, vec::Vec};

use oer_ip_ap_memory_octal_psram_model::{Command, Die};
use oer_ip_espressif_spi1_mem_c_model::{Begins, CommandPort as PortModel, Foreign};
use oer_ip_espressif_testing_words::SPI1_MEM_S as FACTS;
use oer_portable_bus_contracts_command_port::Opcode;
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Direction, JournalLog, Read, Region, RunDuration, Write,
    host_idle::HostIdle,
};
use oer_portable_time_values::Duration;

use super::*;
use crate::registers::{SIZE, cmd};

/// The tests' instance of the block.
struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}
const REGION: Region = Region::of::<Unit>();

/// The words with no device behind them.
struct FromFacts;

impl Answers for FromFacts {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}
    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == REGION).then_some(&FACTS)
    }
}

/// A transaction as the die took it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Started {
    command: Option<Command>,
    address: u32,
    output: u32,
    dummy: Dummy,
}

/// The port with the die behind it.
struct Model {
    port: PortModel,
    die: Die,
    transactions: RefCell<Vec<Started>>,
}

impl Model {
    fn new(registers: [u8; 10], ends: HostIdle) -> Self {
        Self::beside(registers, ends, &[])
    }

    fn beside(registers: [u8; 10], ends: HostIdle, foreign: &'static [Foreign]) -> Self {
        Self {
            port: PortModel::beside(REGION, ends, foreign),
            die: Die::new(registers),
            transactions: RefCell::new(Vec::new()),
        }
    }

    fn registers(&self) -> [u8; 10] {
        self.die.registers()
    }

    fn transactions(&self) -> Vec<Started> {
        self.transactions.borrow().clone()
    }
}

impl Answers for Model {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.port.read(block, read);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        let Some(started) = self.port.written(block, write) else {
            return;
        };
        self.transactions.borrow_mut().push(Started {
            command: Command::of(started.opcode),
            address: started.address,
            output: started.output[0],
            dummy: started.dummy,
        });
        let answer = self
            .die
            .transact(started.opcode, started.address, &started.output);
        self.port.load(answer);
    }

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == REGION).then_some(&FACTS)
    }
}

fn journal<A: Answers>(answers: A) -> JournalLog<A> {
    JournalLog::new(answers)
}

fn port<A: Answers>(
    log: &JournalLog<A>,
) -> PsramCommandPort<oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<A>, Unit>> {
    PsramCommandPort::new(CommandPort::new(Block::hooked_at(log, Unit)))
}

fn view<A: Answers>(
    log: &JournalLog<A>,
) -> CommandPort<oer_portable_machine_mmio::hook::Hooked<'_, JournalLog<A>, Unit>> {
    CommandPort::new(Block::hooked_at(log, Unit))
}

/// Run one transaction to its end over the port of `log`: the views in order, each
/// refusal asked again a microsecond later, `asks` times at most. `None` when it did not end.
fn transact<A: Answers>(
    log: &JournalLog<A>,
    transaction: &Transaction<OctalDdr>,
    asks: usize,
) -> Option<u32> {
    let mut port = port(log);
    let mut idle = port.idle().ok()?;
    idle.configure(transaction, ChipSelectLine::One);
    let mut running = idle.start().ok()?;
    for _ in 0..asks {
        match running.end() {
            Ok(ended) => return Some(ended.word(Index::constant::<0>())),
            Err(back) => running = back,
        }
        log.time().advance(RunDuration::from_micros(1));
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
    let log = journal(FromFacts);
    let mut port = port(&log);
    port.set_clock(ClockDivider::new(2).expect("two"));
    let clock = view(&log).read_clock();
    assert_eq!(clock.clk_equ_sysclk(), MspiClockDivision::Divided);
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (1, 0, 1)
    );
    port.set_clock(ClockDivider::Undivided);
    let clock = view(&log).read_clock();
    assert_eq!(clock.clk_equ_sysclk(), MspiClockDivision::Undivided);
    assert_eq!(
        (clock.clkcnt_n(), clock.clkcnt_h(), clock.clkcnt_l()),
        (0, 0, 0)
    );
}

#[test]
fn a_mode_register_read_answers_the_pair_in_octal_ddr_at_the_psram_s_chip_select() {
    let log = journal(Model::new(
        REGISTERS,
        HostIdle::AfterEachCommand(Duration::from_micros(3)),
    ));
    let input = transact(&log, &read(2), 4);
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
    let words = view(&log);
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
    let log = journal(Model::new(
        REGISTERS,
        HostIdle::AfterEachCommand(Duration::from_micros(1)),
    ));
    let word = u32::from(u16::from_le_bytes([0x1a, 0x8d]));
    let ended = transact(&log, &write(0, word), 2);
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
    let words = view(&log);
    let user = words.read_user();
    assert!(user.usr_command() && user.usr_addr() && user.usr_mosi());
    assert!(!user.usr_miso() && !user.usr_dummy());
    assert_eq!(words.read_user1().usr_dummy_cyclelen().get(), 0);
    assert_eq!(words.read_mosi_dlen().usr_mosi_dbitlen().get(), 15);
    assert_eq!(words.read_miso_dlen().usr_miso_dbitlen().get(), 0);
}

#[test]
fn a_transaction_that_never_ends_gives_its_running_view_back_at_every_ask() {
    let log = journal(Model::new(REGISTERS, HostIdle::NeverAfterCommand));
    assert_eq!(transact(&log, &read(0), 50), None);
    assert!(
        port(&log).idle().is_err(),
        "the port is not idle while it runs"
    );
}

#[test]
fn the_port_is_lent_back_while_a_transaction_runs_and_idle_once_it_ended() {
    let log = journal(Model::new(
        REGISTERS,
        HostIdle::AfterEachCommand(Duration::from_micros(2)),
    ));
    let mut port = port(&log);
    let mut idle = port.idle().ok().expect("idle at first");
    idle.configure(&read(0), ChipSelectLine::One);
    let running = idle.start().ok().expect("started");
    drop(running);
    for _ in 0..2 {
        assert!(port.idle().is_err());
        log.time().advance(RunDuration::from_micros(1));
    }
    assert!(port.idle().is_ok(), "idle after its two microseconds");
}

#[test]
fn a_start_the_hardware_does_not_take_gives_the_idle_view_back_unwritten() {
    // Another's command begins between the look at the port and the start.
    const ANOTHER: &[Foreign] = &[Foreign {
        bits: cmd::USR_MASK,
        begins: Begins::At(Duration::from_micros(1)),
        lasts: Duration::from_micros(1),
    }];
    let log = journal(Model::beside(REGISTERS, HostIdle::AtFirstRead, ANOTHER));
    let mut port = port(&log);
    let idle = port.idle().ok().expect("idle at first");
    log.time().advance(RunDuration::from_micros(1));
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
    let log = journal(FromFacts);
    let mut port = port(&log);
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
    let words = view(&log);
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
    let log = journal(FromFacts);
    let mut port = port(&log);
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
    let words = view(&log);
    assert_eq!(words.read_user1().usr_addr_bitlen().get(), 23);
    assert_eq!(words.read_addr().usr_addr_value(), 0x12_3456);
    assert!(!words.read_cache_fctrl().cache_usr_addr_4byte());
}

#[test]
fn a_block_goes_out_whole_and_its_length_leaves_with_it() {
    let log = journal(FromFacts);
    let mut port = port(&log);
    let block = core::array::from_fn(|index| 0xa500 + index as u32);
    let sent = Transaction {
        data: Data::OutBlock(block),
        ..write(0x40, 0)
    };
    port.idle()
        .ok()
        .expect("idle")
        .configure(&sent, ChipSelectLine::One);
    let words = view(&log);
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

/// The model of the flash's port reads this block's words by the other's view: the two are one port.
#[test]
fn the_flash_s_model_takes_a_transaction_from_this_block_s_words() {
    struct Fixed(
        PortModel,
        RefCell<Vec<oer_ip_espressif_spi1_mem_c_model::Started>>,
    );
    impl Answers for Fixed {
        fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
            self.0.read(block, read);
        }
        fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
            if let Some(started) = self.0.written(block, write) {
                self.1.borrow_mut().push(started);
                self.0.load(Some(core::array::from_fn(|index| {
                    0x0101_0101 * index as u32
                })));
            }
        }
        fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
            (region == REGION).then_some(&FACTS)
        }
    }
    let ends = HostIdle::AfterEachCommand(Duration::from_micros(1));
    let log = JournalLog::new(Fixed(
        PortModel::new(REGION, ends),
        RefCell::new(Vec::new()),
    ));
    let mut words = CommandPort::new(Block::hooked_at(&log, Unit));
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
        *log.answers().1.borrow(),
        [oer_ip_espressif_spi1_mem_c_model::Started {
            opcode: 0x4040,
            address: 8,
            output: [0; 16],
            dummy: Dummy::constant::<16>(),
            input: None,
        }]
    );
    assert!(words.cmd_usr_busy());
    log.time().advance(RunDuration::from_micros(1));
    assert!(!words.cmd_usr_busy());
    assert_eq!(words.read_w(Index::constant::<15>()).buf(), 0x0f0f_0f0f);
}
