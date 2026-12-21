//! The controller's atoms over the journal: each field read back through
//! the PAC's view of the same words, the words' other bits as found.

use oer_chips_esp32s31_pac::{
    dictionaries::MspiClockDivision,
    spi_mem_s::{Memspi2Psram, Memspi2PsramMmu},
};
use oer_chips_esp32s31_testing_models::regions;
use oer_portable_command_port::{MappedCommand, MappedWrite, Opcode};
use oer_portable_mmio::Block;
use oer_tools_test_journal::{AsWritten, JournalBlock, JournalLog};

use super::*;

type Log = JournalLog<AsWritten>;

fn journal(fill: u32) -> (Log, JournalBlock) {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(regions::memspi2::REGION, fill);
    (log, memory)
}

fn words(
    log: &Log,
    memory: JournalBlock,
) -> Memspi2Psram<oer_portable_mmio::hook::Hooked<'_, Log>> {
    Memspi2Psram::new(Block::hooked(log, memory).expect("the words"))
}

#[test]
fn a_divider_refuses_zero_and_what_eight_bits_cannot_count() {
    assert_eq!(ClockDivider::new(0), None);
    assert_eq!(ClockDivider::new(1), Some(ClockDivider::Undivided));
    assert_eq!(
        ClockDivider::new(2),
        Some(ClockDivider::Divided { n: 1, h: 0 })
    );
    assert_eq!(
        ClockDivider::new(5),
        Some(ClockDivider::Divided { n: 4, h: 1 })
    );
    assert_eq!(
        ClockDivider::new(256),
        Some(ClockDivider::Divided { n: 255, h: 127 })
    );
    assert_eq!(ClockDivider::new(257), None);
    assert_eq!(ClockDivider::new(u32::MAX), None);
}

#[test]
fn the_clock_divides_by_two_or_runs_undivided() {
    for fill in [0, u32::MAX] {
        let (log, memory) = journal(fill);
        let mut controller = PsramController::new(words(&log, memory));
        controller.set_clock(ClockDivider::new(2).expect("two"));
        let clock = words(&log, memory).read_sram_clk();
        assert_eq!(clock.sclk_equ_sysclk(), MspiClockDivision::Divided);
        assert_eq!(
            (clock.sclkcnt_n(), clock.sclkcnt_h(), clock.sclkcnt_l()),
            (1, 0, 1)
        );
        controller.set_clock(ClockDivider::Undivided);
        let clock = words(&log, memory).read_sram_clk();
        assert_eq!(clock.sclk_equ_sysclk(), MspiClockDivision::Undivided);
        assert_eq!(
            (clock.sclkcnt_n(), clock.sclkcnt_h(), clock.sclkcnt_l()),
            (0, 0, 0)
        );
    }
}

#[test]
fn the_dll_is_enabled_in_both_timing_words() {
    let (log, memory) = journal(0);
    PsramController::new(words(&log, memory)).enable_dll();
    let view = words(&log, memory);
    assert!(view.read_timing_cali().dll_timing_cali());
    assert!(view.read_smem_timing_cali().dll_timing_cali());
}

#[test]
fn the_chip_select_holds_the_times_its_device_states() {
    let (log, memory) = journal(0);
    PsramController::new(words(&log, memory)).set_chip_select_timing(ChipSelectTiming::constant::<
        4,
        4,
        3,
    >());
    let ac = words(&log, memory).read_smem_ac();
    assert!(ac.cs_setup() && ac.cs_hold() && ac.split_trans_en());
    assert_eq!(
        (
            ac.cs_setup_time().get(),
            ac.cs_hold_time().get(),
            ac.cs_hold_delay().get()
        ),
        (3, 3, 2),
        "each field the cycles less one"
    );
}

/// An access as an octal die states it: 16-bit commands, a 32-bit
/// address, 34 dummy cycles on reads and 16 on writes.
const ACCESS: MappedAccess<OctalDdr> = MappedAccess {
    mode: OctalDdr,
    address_last_bit: Index::constant::<31>(),
    read: MappedCommand {
        opcode: Opcode::constant::<16, 0x0000>(),
        dummy: Dummy::constant::<34>(),
    },
    write: MappedWrite::Command(MappedCommand {
        opcode: Opcode::constant::<16, 0x8080>(),
        dummy: Dummy::constant::<16>(),
    }),
};

#[test]
fn a_memory_without_a_mapped_write_clears_the_write_and_keeps_its_command_word() {
    for fill in [0, u32::MAX] {
        let (log, memory) = journal(fill);
        let found = words(&log, memory).read_sram_dwr_cmd();
        PsramController::new(words(&log, memory)).configure_cache_access(&MappedAccess {
            write: MappedWrite::None,
            ..ACCESS
        });
        let view = words(&log, memory);
        let sctrl = view.read_cache_sctrl();
        assert!(!sctrl.cache_sram_usr_wcmd() && !sctrl.usr_wr_sram_dummy());
        assert_eq!(sctrl.sram_wdummy_cyclelen().get(), 0);
        assert!(sctrl.cache_sram_usr_rcmd(), "the read is kept");
        assert_eq!(
            view.read_sram_dwr_cmd(),
            found,
            "the write's command word as found"
        );
    }
}

#[test]
fn a_direction_without_dummy_cycles_and_a_shorter_address_are_written_as_given() {
    let (log, memory) = journal(u32::MAX);
    PsramController::new(words(&log, memory)).configure_cache_access(&MappedAccess {
        address_last_bit: Index::constant::<23>(),
        read: MappedCommand {
            opcode: Opcode::constant::<8, 0x0b>(),
            dummy: Dummy::None,
        },
        ..ACCESS
    });
    let view = words(&log, memory);
    let sctrl = view.read_cache_sctrl();
    assert!(!sctrl.usr_rd_sram_dummy() && sctrl.usr_wr_sram_dummy());
    assert!(!sctrl.cache_usr_saddr_4byte(), "a 24-bit address");
    assert_eq!(
        (
            sctrl.sram_rdummy_cyclelen().get(),
            sctrl.sram_addr_bitlen().get()
        ),
        (0, 23)
    );
    let read = view.read_sram_drd_cmd();
    assert_eq!(
        (
            read.cache_sram_usr_rd_cmd_bitlen().get(),
            read.cache_sram_usr_rd_cmd_value()
        ),
        (7, 0x0b)
    );
}

#[test]
fn the_cache_reaches_the_psram_by_octal_ddr_commands_once_axi_is_allowed() {
    for fill in [0, u32::MAX] {
        let (log, memory) = journal(fill);
        PsramController::new(words(&log, memory)).configure_cache_access(&ACCESS);
        let view = words(&log, memory);
        let sctrl = view.read_cache_sctrl();
        assert!(sctrl.cache_usr_saddr_4byte() && sctrl.sram_oct());
        assert!(sctrl.usr_rd_sram_dummy() && sctrl.usr_wr_sram_dummy());
        assert_eq!(
            (
                sctrl.sram_rdummy_cyclelen().get(),
                sctrl.sram_wdummy_cyclelen().get(),
                sctrl.sram_addr_bitlen().get()
            ),
            (33, 15, 31),
            "34 and 16 dummy bits and a 32-bit address, each less one"
        );
        let cmd = view.read_sram_cmd();
        assert!(cmd.sdin_oct() && cmd.sdout_oct() && cmd.saddr_oct() && cmd.scmd_oct());
        assert!(!cmd.sdin_hex() && !cmd.sdout_hex());
        let (read, write) = (view.read_sram_drd_cmd(), view.read_sram_dwr_cmd());
        assert_eq!(
            (
                read.cache_sram_usr_rd_cmd_bitlen().get(),
                read.cache_sram_usr_rd_cmd_value(),
                write.cache_sram_usr_wr_cmd_bitlen().get(),
                write.cache_sram_usr_wr_cmd_value()
            ),
            (15, 0x0000, 15, 0x8080),
            "each command's length less one and its value"
        );
        let ddr = view.read_smem_ddr();
        assert!(ddr.en() && ddr.var_dummy() && !ddr.rdat_swp() && !ddr.wdat_swp());
        let fctrl = view.read_cache_fctrl();
        assert!(fctrl.axi_req_en() && !fctrl.close_axi_inf_en());
    }
}

fn mmu_words(
    log: &Log,
    memory: JournalBlock,
) -> Memspi2PsramMmu<oer_portable_mmio::hook::Hooked<'_, Log>> {
    Memspi2PsramMmu::new(Block::hooked(log, memory).expect("the words"))
}

#[test]
fn a_psram_entry_needs_both_its_valid_and_its_access_flag() {
    let (log, memory) = journal(0);
    mmu_words(&log, memory).modify_mmu_item_content(|w| {
        w.set_valid().set_paddr(U32::constant::<5>());
    });
    let mut mmu = PsramMmu::new(mmu_words(&log, memory));
    let index = EntryIndex::constant::<0>();
    assert_eq!(
        mmu.read_entry(index),
        Entry::Foreign,
        "valid without PSRAM access"
    );
    mmu_words(&log, memory).modify_mmu_item_content(|w| {
        w.clear_valid().set_access_psram();
    });
    assert_eq!(
        mmu.read_entry(index),
        Entry::Free,
        "PSRAM access without valid"
    );
}

#[test]
fn a_page_is_written_valid_plaintext_psram_at_its_index_and_none_invalid_at_page_zero() {
    for fill in [0, u32::MAX] {
        let (log, memory) = journal(fill);
        let mut mmu = PsramMmu::new(mmu_words(&log, memory));
        let index = EntryIndex::constant::<3>();
        mmu.write_entry(index, Some(U32::constant::<5>()));
        let view = mmu_words(&log, memory);
        assert_eq!(view.read_mmu_item_index().mmu_item_index(), 3);
        let content = view.read_mmu_item_content();
        assert!(content.valid() && content.access_psram() && !content.sensitive());
        assert_eq!(content.paddr().get(), 5);
        assert_eq!(mmu.read_entry(index), Entry::Page(U32::constant::<5>()));
        mmu.write_entry(index, None);
        let content = mmu_words(&log, memory).read_mmu_item_content();
        assert!(!content.valid() && content.access_psram() && !content.sensitive());
        assert_eq!(content.paddr().get(), 0);
        assert_eq!(mmu.read_entry(index), Entry::Free);
    }
}
