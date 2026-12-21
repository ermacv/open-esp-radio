//! The controller's atoms over the journal: each field read back through
//! the PAC's view of the same words, the words' other bits as found.

use oer_chips_esp32s31_pac::{dictionaries::MspiClockDivision, spi_mem_s::Memspi2Psram};
use oer_chips_esp32s31_testing_models::regions;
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
fn the_chip_select_holds_four_cycles_with_a_delay_of_three() {
    let (log, memory) = journal(0);
    PsramController::new(words(&log, memory)).set_chip_select_timing();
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

#[test]
fn the_cache_reaches_the_psram_by_octal_ddr_commands_once_axi_is_allowed() {
    for fill in [0, u32::MAX] {
        let (log, memory) = journal(fill);
        PsramController::new(words(&log, memory)).configure_cache_access();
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
        assert_eq!(
            u32::from(view.read_sram_drd_cmd().cache_sram_usr_rd_cmd_value()),
            CacheSramUsrRdCmdValue::SyncRead.bits().get()
        );
        assert_eq!(
            u32::from(view.read_sram_dwr_cmd().cache_sram_usr_wr_cmd_value()),
            CacheSramUsrWrCmdValue::SyncWrite.bits().get()
        );
        let ddr = view.read_smem_ddr();
        assert!(ddr.en() && ddr.var_dummy() && !ddr.rdat_swp() && !ddr.wdat_swp());
        let fctrl = view.read_cache_fctrl();
        assert!(fctrl.axi_req_en() && !fctrl.close_axi_inf_en());
    }
}
