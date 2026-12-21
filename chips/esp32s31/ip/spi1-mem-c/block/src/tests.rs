use core::cell::Cell;
use std::{vec, vec::Vec};

use oer_chips_esp32s31_testing_models::regions;
use oer_portable_mmio::Block;
use oer_tools_test_journal::{Answers, JournalLog, Read, Write, offset};

use oer_chips_esp32s31_pac::{instances, spi1_mem_c::Spi1Flash};
use oer_devices_spi_nor_flash_device::commands;
use oer_portable_bounded::Index;
use oer_portable_command_port::{ChipSelectLine, Opcode, SpiMode, Transaction};

use super::*;

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::spi1::SIZE / 4]
}

/// Four words: the length less one in bits.
const FOUR_WORDS: Index<{ INPUT_WORDS * 32 }> = Index::constant::<{ 4 * 32 - 1 }>();

/// `transaction` configured on a port over `words`, with no command
/// running, to `select`.
fn configure(words: &mut [u32], transaction: &Transaction<SpiMode>, select: ChipSelectLine) {
    let mut port = FlashCommandPort::host(words).expect("host memory holds it");
    let Ok(mut idle) = port.idle() else {
        panic!("no command runs");
    };
    idle.configure(transaction, select);
}

#[test]
fn each_read_of_the_flash_sets_its_mode_opcode_address_dummy_and_input() {
    // The control word's read-mode bits, then the read's opcode, address
    // bits and dummy cycles, as the ROM's flash read sends each.
    for (transaction, qio, quad, dio, dual, fast, opcode, address_bits, dummy_cycles) in [
        (
            commands::quad_io_read(0x2000, FOUR_WORDS),
            true,
            false,
            false,
            false,
            true,
            0xeb,
            32,
            4,
        ),
        (
            commands::dual_io_read(0x2000, FOUR_WORDS),
            false,
            false,
            true,
            false,
            true,
            0xbb,
            28,
            2,
        ),
        (
            commands::quad_output_read(0x2000, FOUR_WORDS),
            false,
            true,
            false,
            false,
            true,
            0x6b,
            24,
            8,
        ),
        (
            commands::dual_output_read(0x2000, FOUR_WORDS),
            false,
            false,
            false,
            true,
            true,
            0x3b,
            24,
            8,
        ),
        (
            commands::fast_read(0x2000, FOUR_WORDS),
            false,
            false,
            false,
            false,
            true,
            0x0b,
            24,
            8,
        ),
        (
            commands::read(0x2000, FOUR_WORDS),
            false,
            false,
            false,
            false,
            false,
            0x03,
            24,
            0,
        ),
    ] {
        // Every bit set: each field the read leaves is seen kept.
        let mut words = memory(0);
        Spi1Flash::host(&mut words)
            .expect("host memory holds it")
            .modify_ctrl(|w| {
                w.set_fread_qio()
                    .set_fread_quad()
                    .set_fread_dio()
                    .set_fread_dual()
                    .set_fastrd_mode();
            });
        configure(&mut words, &transaction, ChipSelectLine::Zero);
        let view = Spi1Flash::host(&mut words).expect("host memory holds it");
        let ctrl = view.read_ctrl();
        assert_eq!(
            (
                ctrl.fread_qio(),
                ctrl.fread_quad(),
                ctrl.fread_dio(),
                ctrl.fread_dual(),
                ctrl.fastrd_mode()
            ),
            (qio, quad, dio, dual, fast),
            "{opcode:#x}"
        );
        let user2 = view.read_user2();
        assert_eq!(user2.usr_command_value(), opcode);
        assert_eq!(user2.usr_command_bitlen().get(), 7, "an eight-bit command");
        let user = view.read_user();
        assert!(user.usr_command() && user.usr_addr(), "{opcode:#x}");
        assert!(user.usr_miso() && !user.usr_mosi(), "{opcode:#x}");
        assert_eq!(user.usr_dummy(), dummy_cycles > 0, "{opcode:#x}");
        let user1 = view.read_user1();
        assert_eq!(
            user1.usr_addr_bitlen().get() + 1,
            address_bits,
            "{opcode:#x}"
        );
        let dummy_length = if dummy_cycles > 0 {
            dummy_cycles - 1
        } else {
            0
        };
        assert_eq!(
            user1.usr_dummy_cyclelen().get(),
            dummy_length,
            "{opcode:#x}"
        );
        assert_eq!(view.read_addr().usr_addr_value(), 0x2000);
        assert_eq!(view.read_miso_dlen().usr_miso_dbitlen().get(), 127);
    }
}

/// An output of `mode`: a page program's command and address, 16 bits of
/// data after them.
fn output(mode: SpiMode) -> Transaction<SpiMode> {
    Transaction {
        mode,
        opcode: Opcode::constant::<8, 0x02>(),
        address: AddressPhase::Bits {
            last_bit: Index::constant::<23>(),
            value: 0x3000,
        },
        dummy: Dummy::None,
        data: Data::Out {
            last_bit: Index::constant::<15>(),
            word: 0xa55a,
        },
    }
}

#[test]
fn an_output_sends_its_word_and_length_on_its_mode_s_lines() {
    for (mode, qio, quad, dio, dual) in [
        (SpiMode::Single, false, false, false, false),
        (SpiMode::DualOutput, false, false, false, true),
        (SpiMode::DualIo, false, false, true, false),
        (SpiMode::QuadOutput, false, true, false, false),
        (SpiMode::QuadIo, true, false, false, false),
    ] {
        // A read before it left its input phase and length.
        let mut words = memory(0);
        configure(
            &mut words,
            &commands::read(0, FOUR_WORDS),
            ChipSelectLine::Zero,
        );
        configure(&mut words, &output(mode), ChipSelectLine::Zero);
        let view = Spi1Flash::host(&mut words).expect("host memory holds it");
        let user = view.read_user();
        assert!(user.usr_mosi() && !user.usr_miso(), "{mode:?}");
        assert_eq!(
            (
                user.fwrite_qio(),
                user.fwrite_quad(),
                user.fwrite_dio(),
                user.fwrite_dual()
            ),
            (qio, quad, dio, dual),
            "{mode:?}"
        );
        assert_eq!(view.read_mosi_dlen().usr_mosi_dbitlen().get(), 15);
        assert_eq!(view.read_miso_dlen().usr_miso_dbitlen().get(), 0);
        assert_eq!(view.read_w(Index::constant::<0>()).buf(), 0xa55a);
        assert_eq!(view.read_addr().usr_addr_value(), 0x3000);
    }
}

#[test]
fn a_transaction_without_output_takes_the_output_s_phase_length_and_lines_back() {
    let none = Transaction {
        data: Data::None,
        ..output(SpiMode::QuadIo)
    };
    for (transaction, input) in [(commands::quad_io_read(0, FOUR_WORDS), true), (none, false)] {
        let mut words = memory(0);
        configure(&mut words, &output(SpiMode::QuadIo), ChipSelectLine::Zero);
        configure(&mut words, &transaction, ChipSelectLine::Zero);
        let view = Spi1Flash::host(&mut words).expect("host memory holds it");
        let user = view.read_user();
        assert!(!user.usr_mosi() && !user.fwrite_qio());
        assert_eq!(user.usr_miso(), input);
        assert_eq!(view.read_mosi_dlen().usr_mosi_dbitlen().get(), 0);
    }
}

#[test]
fn the_composition_s_select_is_the_one_active_line() {
    for (select, cs0_disabled, cs1_disabled) in [
        (ChipSelectLine::Zero, false, true),
        (ChipSelectLine::One, true, false),
    ] {
        let mut words = memory(0);
        configure(&mut words, &commands::read(0, FOUR_WORDS), select);
        let misc = Spi1Flash::host(&mut words)
            .expect("host memory holds it")
            .read_misc();
        assert_eq!(
            (misc.cs0_dis(), misc.cs1_dis()),
            (cs0_disabled, cs1_disabled)
        );
    }
}

#[test]
fn each_running_command_of_the_word_lends_the_port_back_unwritten() {
    // Each self-clearing command of the word, the user one among them,
    // reads running alone.
    let busy = oer_chips_esp32s31_pac::spi1_mem_c::cmd::BUSY;
    for bit in (0..32)
        .map(|bit| 1_u32 << bit)
        .filter(|bit| busy & bit != 0)
    {
        let mut words = memory(0);
        words[oer_chips_esp32s31_pac::spi1_mem_c::cmd::OFFSET / 4] = bit;
        let before = words.clone();
        let mut port = FlashCommandPort::host(&mut words).expect("host memory holds it");
        assert!(port.idle().is_err(), "the command {bit:#x} runs");
        drop(port);
        assert_eq!(words, before, "nothing written");
    }
}

/// The flash behind the port, as far as a read needs it: the command
/// word reads running for `busy` reads after a start, then as before it;
/// the data words read `input`.
struct Flash {
    busy: Cell<u32>,
    input: [u32; INPUT_WORDS],
}

impl Answers for Flash {
    fn written(&self, write: &Write) {
        if write.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_c::cmd::OFFSET)
            && write.word & oer_chips_esp32s31_pac::spi1_mem_c::cmd::BUSY != 0
        {
            self.busy.set(2);
        }
    }

    fn answer(&self, read: &Read) -> u32 {
        let words = offset!(oer_chips_esp32s31_pac::spi1_mem_c::w::OFFSET);
        if read.offset == offset!(oer_chips_esp32s31_pac::spi1_mem_c::cmd::OFFSET) {
            let left = self.busy.get();
            self.busy.set(left.saturating_sub(1));
            if left == 0 { 0 } else { read.written() }
        } else if let Some(word) = read
            .offset
            .get()
            .checked_sub(words.get())
            .and_then(|bytes| self.input.get(usize::try_from(bytes / 4).ok()?))
        {
            *word
        } else {
            read.written()
        }
    }
}

#[test]
fn a_started_read_ends_when_every_command_ends_and_reads_its_words() {
    let mut log = JournalLog::new(Flash {
        busy: Cell::new(0),
        input: Index::<INPUT_WORDS>::every().map(|index| 0x0101_0101 * index.to_u32()),
    });
    let memory = log.block(regions::spi1::REGION, 0);
    let mut port = FlashCommandPort::new(Spi1Flash::new(
        Block::hooked(&log, memory).expect("the words"),
    ));
    let Ok(mut idle) = port.idle() else {
        panic!("no command runs");
    };
    idle.configure(
        &commands::dual_io_read(0x40, FOUR_WORDS),
        ChipSelectLine::Zero,
    );
    let Ok(running) = idle.start() else {
        panic!("the start is taken");
    };
    // Two reads of the word find the command running, each lending the
    // running view back; the third finds it ended.
    let Err(running) = running.end() else {
        panic!("the command runs");
    };
    let Err(running) = running.end() else {
        panic!("the command runs");
    };
    let Ok(ended) = running.end() else {
        panic!("the command ended");
    };
    assert_eq!(ended.word(Index::constant::<0>()), 0);
    assert_eq!(ended.word(Index::constant::<3>()), 0x0303_0303);
    assert_eq!(ended.word(Index::constant::<15>()), 0x0f0f_0f0f);
}

#[test]
fn a_start_refused_gives_the_idle_view_back() {
    let mut log = JournalLog::new(Flash {
        busy: Cell::new(0),
        input: [0; INPUT_WORDS],
    });
    let memory = log.block(regions::spi1::REGION, 0);
    let mut port = FlashCommandPort::new(Spi1Flash::new(
        Block::hooked(&log, memory).expect("the words"),
    ));
    let Ok(idle) = port.idle() else {
        panic!("no command runs");
    };
    // The user command starts while the idle view is out: the hardware
    // refuses a second start.
    let mut view = Spi1Flash::new(Block::hooked(&log, memory).expect("the words"));
    view.start_cmd_usr().expect("the first start");
    let Err(idle) = idle.start() else {
        panic!("a command runs");
    };
    drop(idle);
    assert!(port.idle().is_err(), "the port lent back while it runs");
}
