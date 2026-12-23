//! The controller over host memory: what its compare finds, what its
//! set-up and its timing atoms write, and the MMU's entries.

use std::{vec, vec::Vec};

use oer_ip_jedec_spi_nor_block::mapped;
use oer_soc_espressif_esp32s31_pac::spi_mem_c::{
    spi_mem_cache_fctrl, spi_mem_clock, spi_mem_ctrl, spi_mem_ctrl2, spi_mem_din_mode,
    spi_mem_din_num, spi_mem_mmu_power_ctrl, spi_mem_rd_status, spi_mem_timing_cali, spi_mem_user,
    spi_mem_user1, spi_mem_user2, spi_smem_axi_addr_ctrl,
};

use super::*;

fn memory() -> Vec<u32> {
    vec![0; instances::spi0::SIZE / 4]
}

/// The S31's set-up: the DIO read, both chip-select times 0, 64-KiB pages.
const DIO: SetUp = SetUp {
    access: mapped::dual_io_read(),
    chip_select_setup: Index::constant::<0>(),
    chip_select_hold: Index::constant::<0>(),
    page: FlashMmuPage::Kib64,
};

/// The words the controller's reset gives.
///
/// SOURCE(esp32s31): HW_S31_FLASH_RESET_WORDS_20261221: `CTRL` 0x802c200c,
/// `USER` 0, `USER1` 0x5c000047, `USER2` 0x70000000, `RD_STATUS` 0, `CLOCK`
/// 0x00030103, `CTRL2`'s chip-select times 1 and 1 beside the fields the
/// loader's 0x2c00 holds; and HW_S31_FLASH_RECORD_WORDS_20261221 (the same
/// board and reset): `CACHE_FCTRL` 0xc0000000, `MMU_POWER_CTRL` 0x13200000,
/// `TIMING_CALI`'s clock on alone.
fn reset() -> Vec<u32> {
    let mut words = memory();
    words[spi_mem_ctrl::OFFSET / 4] = 0x802c_200c;
    words[spi_mem_user1::OFFSET / 4] = 0x5c00_0047;
    words[spi_mem_user2::OFFSET / 4] = 0x7000_0000;
    words[spi_mem_clock::OFFSET / 4] = 0x0003_0103;
    words[spi_mem_ctrl2::OFFSET / 4] = 0x2c00;
    words[spi_mem_cache_fctrl::OFFSET / 4] = 0xc000_0000;
    words[spi_mem_mmu_power_ctrl::OFFSET / 4] = 0x1320_0000;
    words[spi_mem_timing_cali::OFFSET / 4] = 1;
    Spi0Flash::host(&mut words)
        .expect("host memory holds it")
        .modify_spi_mem_ctrl2(|w| {
            w.set_spi_mem_cs_setup_time(U32::constant::<1>())
                .set_spi_mem_cs_hold_time(U32::constant::<1>());
        });
    words
}

fn compare(words: &mut [u32], set_up: &SetUp) -> Words {
    FlashController::host(words)
        .expect("host memory holds it")
        .compare(set_up)
}

/// The flag of a controller with every queue empty and idle.
const IDLE: u32 = 1 << spi_smem_axi_addr_ctrl::SPI_ALL_AXI_TRANS_AFIFO_EMPTY_START;

/// `operation` on the controller at rest, its interface opened after it.
fn at_rest(
    words: &mut [u32],
    operation: impl FnOnce(&mut Drained<'_, oer_portable_machine_mmio::Host<'_>>),
) {
    words[spi_smem_axi_addr_ctrl::OFFSET / 4] = IDLE;
    let mut controller = FlashController::host(words).expect("host memory holds it");
    match controller.close().drained() {
        Ok(mut drained) => operation(&mut drained),
        Err(_) => panic!("the controller is idle"),
    };
}

/// The set-up on the controller at rest.
fn set_up(words: &mut [u32], set_up: &SetUp) {
    at_rest(words, |controller| controller.set_up(set_up));
}

/// Whether the interface to the cache reads closed.
fn closed(words: &mut [u32]) -> bool {
    Spi0Flash::host(words)
        .expect("host memory holds it")
        .read_spi_mem_cache_fctrl()
        .spi_close_axi_inf_en()
}

#[test]
fn the_set_up_after_the_reset_gives_the_words_the_vendor_s_loader_leaves() {
    let mut words = reset();
    let before = words.clone();
    assert_eq!(compare(&mut words, &DIO), Words::Differs);
    assert_eq!(words, before, "a compare writes nothing");
    set_up(&mut words, &DIO);
    // The words at our bootstrap's entry, as the loader left them
    // (HW_S31_FLASH_WORDS_AT_BOOT_20261220; the MMU's page by
    // HW_S31_FLASH_RECORD_WORDS_20261221).
    for (offset, word) in [
        (spi_mem_ctrl::OFFSET, 0x00ac_200c),
        (spi_mem_user::OFFSET, 0x2000_00c0),
        (spi_mem_user1::OFFSET, 0x6c00_0041),
        (spi_mem_user2::OFFSET, 0x7000_00bb),
        (spi_mem_rd_status::OFFSET, 0),
        (spi_mem_clock::OFFSET, 0x8000_0000),
        (spi_mem_ctrl2::OFFSET, 0x2c00),
        (spi_mem_cache_fctrl::OFFSET, 0x4000_0005),
        (spi_mem_mmu_power_ctrl::OFFSET, 0x1320_0010),
        (spi_mem_din_mode::OFFSET, 0),
        (spi_mem_din_num::OFFSET, 0),
        (spi_mem_timing_cali::OFFSET, 1),
    ] {
        assert_eq!(words[offset / 4], word, "the word at {offset:#x}");
    }
    let after = words.clone();
    assert_eq!(compare(&mut words, &DIO), Words::Equal);
    assert_eq!(words, after, "a compare writes nothing");
}

#[test]
fn each_field_of_the_set_up_alone_read_otherwise_makes_the_compare_differ() {
    type View<'a> = Spi0Flash<oer_portable_machine_mmio::Host<'a>>;
    type Change = (&'static str, fn(&mut View<'_>));
    let changes: [Change; 26] = [
        ("the interface closed", |view| {
            view.modify_spi_mem_cache_fctrl(|w| {
                w.set_spi_close_axi_inf_en();
            });
        }),
        ("the cache's access off", |view| {
            view.modify_spi_mem_cache_fctrl(|w| {
                w.clear_spi_mem_axi_req_en();
            });
        }),
        ("the cache's read not by USER2's command", |view| {
            view.modify_spi_mem_cache_fctrl(|w| {
                w.clear_spi_mem_cache_flash_usr_cmd();
            });
        }),
        ("pages of 256 KiB", |view| {
            view.modify_spi_mem_mmu_power_ctrl(|w| {
                w.set_spi_mmu_page_size(FlashMmuPage::Kib256);
            });
        }),
        ("pages of 128 KiB", |view| {
            view.modify_spi_mem_mmu_power_ctrl(|w| {
                w.set_spi_mmu_page_size(FlashMmuPage::Kib128);
            });
        }),
        ("pages of 32 KiB", |view| {
            view.modify_spi_mem_mmu_power_ctrl(|w| {
                w.set_spi_mmu_page_size(FlashMmuPage::Kib32);
            });
        }),
        ("the timing's clock off", |view| {
            view.modify_spi_mem_timing_cali(|w| {
                w.clear_spi_mem_timing_clk_ena();
            });
        }),
        ("the timing's calibration on", |view| {
            view.modify_spi_mem_timing_cali(|w| {
                w.set_spi_mem_timing_cali();
            });
        }),
        ("an extra dummy cycle", |view| {
            view.modify_spi_mem_timing_cali(|w| {
                w.set_spi_mem_extra_dummy_cyclelen(U32::constant::<1>());
            });
        }),
        ("the mode's line bit off", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.clear_spi_mem_fread_dio();
            });
        }),
        ("another mode's line bit on", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.set_spi_mem_fread_qio();
            });
        }),
        ("a quad output bit on", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.set_spi_mem_fread_quad();
            });
        }),
        ("a dual output bit on", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.set_spi_mem_fread_dual();
            });
        }),
        ("the fast read off", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.clear_spi_mem_fastrd_mode();
            });
        }),
        ("the data inputs always enabled", |view| {
            view.modify_spi_mem_ctrl(|w| {
                w.set_spi_mem_data_ie_always_on();
            });
        }),
        ("the dummy phase off", |view| {
            view.modify_spi_mem_user(|w| {
                w.clear_spi_mem_usr_dummy();
            });
        }),
        ("the chip select's setup phase off", |view| {
            view.modify_spi_mem_user(|w| {
                w.clear_spi_mem_cs_setup();
            });
        }),
        ("the chip select's hold phase off", |view| {
            view.modify_spi_mem_user(|w| {
                w.clear_spi_mem_cs_hold();
            });
        }),
        ("another dummy length", |view| {
            view.modify_spi_mem_user1(|w| {
                w.set_spi_mem_usr_dummy_cyclelen(U32::constant::<3>());
            });
        }),
        ("another address length", |view| {
            view.modify_spi_mem_user1(|w| {
                w.set_spi_mem_usr_addr_bitlen(U32::constant::<23>());
            });
        }),
        ("another command", |view| {
            view.modify_spi_mem_user2(|w| {
                w.set_spi_mem_usr_command_value(0xeb);
            });
        }),
        ("another command length", |view| {
            view.modify_spi_mem_user2(|w| {
                w.set_spi_mem_usr_command_bitlen(U32::constant::<15>());
            });
        }),
        ("a divided clock", |view| {
            view.modify_spi_mem_clock(|w| {
                w.set_spi_mem_clk_equ_sysclk(MspiClockDivision::Divided);
            });
        }),
        ("a divider's count", |view| {
            view.modify_spi_mem_clock(|w| {
                w.set_spi_mem_clkcnt_n(1);
            });
        }),
        ("a setup time", |view| {
            view.modify_spi_mem_ctrl2(|w| {
                w.set_spi_mem_cs_setup_time(U32::constant::<1>());
            });
        }),
        ("a hold time", |view| {
            view.modify_spi_mem_ctrl2(|w| {
                w.set_spi_mem_cs_hold_time(U32::constant::<2>());
            });
        }),
    ];
    for (name, change) in changes {
        let mut words = reset();
        set_up(&mut words, &DIO);
        change(&mut Spi0Flash::host(&mut words).expect("host memory holds it"));
        assert_eq!(compare(&mut words, &DIO), Words::Differs, "{name}");
    }
    // The divider's other two counts, and the continuous-mode bits the
    // model lets no one write: each alone.
    for (name, offset, bits) in [
        (
            "the divider's high count",
            spi_mem_clock::OFFSET,
            1 << spi_mem_clock::SPI_MEM_CLKCNT_H_START,
        ),
        (
            "the divider's low count",
            spi_mem_clock::OFFSET,
            1 << spi_mem_clock::SPI_MEM_CLKCNT_L_START,
        ),
        (
            "a continuous-mode bit",
            spi_mem_rd_status::OFFSET,
            1 << spi_mem_rd_status::SPI_MEM_WB_MODE_START,
        ),
        (
            "the continuous-mode bits sent",
            spi_mem_rd_status::OFFSET,
            1 << spi_mem_rd_status::SPI_MEM_WB_MODE_EN_START,
        ),
    ] {
        let mut words = reset();
        set_up(&mut words, &DIO);
        words[offset / 4] |= bits;
        assert_eq!(compare(&mut words, &DIO), Words::Differs, "{name}");
    }
    // A delay left on any one input, by its mode and by its number: the
    // strobe is the ninth.
    for input in 0..9 {
        for (name, offset, bit) in [
            ("mode", spi_mem_din_mode::OFFSET, 1_u32 << (3 * input)),
            ("number", spi_mem_din_num::OFFSET, 1 << (2 * input)),
        ] {
            let mut words = reset();
            set_up(&mut words, &DIO);
            words[offset / 4] |= bit;
            assert_eq!(
                compare(&mut words, &DIO),
                Words::Differs,
                "input {input}'s delay {name}"
            );
            // The set-up clears it.
            set_up(&mut words, &DIO);
            assert_eq!(compare(&mut words, &DIO), Words::Equal);
        }
    }
    // The set-up's own times are part of it.
    let mut words = reset();
    set_up(&mut words, &DIO);
    for other in [
        SetUp {
            chip_select_setup: Index::constant::<1>(),
            ..DIO
        },
        SetUp {
            chip_select_hold: Index::constant::<1>(),
            ..DIO
        },
        SetUp {
            access: mapped::quad_io_read(),
            ..DIO
        },
    ] {
        assert_eq!(compare(&mut words, &other), Words::Differs);
    }
}

#[test]
fn each_read_of_the_flash_sets_its_line_bit_alone_its_command_and_its_lengths() {
    // (access, QIO, QUAD, DIO, DUAL, fast, dummy phase, dummy cycles less
    // one, address bits less one, opcode)
    for (access, qio, quad, dio, dual, fast, dummy, dummy_last, address_last, opcode) in [
        (
            mapped::read(),
            false,
            false,
            false,
            false,
            false,
            false,
            0,
            23,
            0x03,
        ),
        (
            mapped::fast_read(),
            false,
            false,
            false,
            false,
            true,
            true,
            7,
            23,
            0x0b,
        ),
        (
            mapped::dual_output_read(),
            false,
            false,
            false,
            true,
            true,
            true,
            7,
            23,
            0x3b,
        ),
        (
            mapped::dual_io_read(),
            false,
            false,
            true,
            false,
            true,
            true,
            1,
            27,
            0xbb,
        ),
        (
            mapped::quad_output_read(),
            false,
            true,
            false,
            false,
            true,
            true,
            7,
            23,
            0x6b,
        ),
        (
            mapped::quad_io_read(),
            true,
            false,
            false,
            false,
            true,
            true,
            3,
            31,
            0xeb,
        ),
    ] {
        // Every line bit set before: the set-up leaves the mode's alone.
        let mut words = memory();
        Spi0Flash::host(&mut words)
            .expect("host memory holds it")
            .modify_spi_mem_ctrl(|w| {
                w.set_spi_mem_fread_qio()
                    .set_spi_mem_fread_quad()
                    .set_spi_mem_fread_dio()
                    .set_spi_mem_fread_dual();
            });
        let wanted = SetUp { access, ..DIO };
        set_up(&mut words, &wanted);
        assert_eq!(compare(&mut words, &wanted), Words::Equal, "{opcode:#x}");
        let view = Spi0Flash::host(&mut words).expect("host memory holds it");
        let ctrl = view.read_spi_mem_ctrl();
        assert_eq!(
            (
                ctrl.spi_mem_fread_qio(),
                ctrl.spi_mem_fread_quad(),
                ctrl.spi_mem_fread_dio(),
                ctrl.spi_mem_fread_dual(),
                ctrl.spi_mem_fastrd_mode(),
            ),
            (qio, quad, dio, dual, fast),
            "{opcode:#x}"
        );
        assert_eq!(view.read_spi_mem_user().spi_mem_usr_dummy(), dummy);
        let lengths = view.read_spi_mem_user1();
        assert_eq!(
            (
                lengths.spi_mem_usr_dummy_cyclelen().get(),
                lengths.spi_mem_usr_addr_bitlen().get()
            ),
            (dummy_last, address_last),
            "{opcode:#x}"
        );
        let command = view.read_spi_mem_user2();
        assert_eq!(
            (
                command.spi_mem_usr_command_value(),
                command.spi_mem_usr_command_bitlen().get()
            ),
            (opcode, 7)
        );
    }
}

#[test]
fn the_set_up_writes_its_own_chip_select_times_each_to_its_place() {
    let mut words = memory();
    let wanted = SetUp {
        chip_select_setup: Index::constant::<1>(),
        chip_select_hold: Index::constant::<2>(),
        ..DIO
    };
    set_up(&mut words, &wanted);
    let view = Spi0Flash::host(&mut words).expect("host memory holds it");
    let times = view.read_spi_mem_ctrl2();
    assert_eq!(
        (
            times.spi_mem_cs_setup_time().get(),
            times.spi_mem_cs_hold_time().get()
        ),
        (1, 2)
    );
    assert_eq!(compare(&mut words, &wanted), Words::Equal);
    assert_eq!(compare(&mut words, &DIO), Words::Differs);
}

#[test]
fn the_sweep_s_clock_is_undivided_and_its_dummy_input_is_on_the_controller_s_clock() {
    let mut words = reset();
    // The reset leaves the bit set already: a clear one shows the write.
    Spi0Flash::host(&mut words)
        .expect("host memory holds it")
        .modify_spi_mem_ctrl(|w| {
            w.clear_spi_mem_fdummy_rin();
        });
    at_rest(&mut words, |controller| {
        controller.select_tuning_clock();
        controller.select_dummy_input();
    });
    let view = Spi0Flash::host(&mut words).expect("host memory holds it");
    let clock = view.read_spi_mem_clock();
    assert_eq!(clock.spi_mem_clk_equ_sysclk(), MspiClockDivision::Undivided);
    assert_eq!(
        (
            clock.spi_mem_clkcnt_n(),
            clock.spi_mem_clkcnt_h(),
            clock.spi_mem_clkcnt_l()
        ),
        (0, 0, 0)
    );
    assert!(view.read_spi_mem_ctrl().spi_mem_fdummy_rin());
}

#[test]
fn a_timing_delays_every_input_and_the_cache_s_dummy_changes_only_when_it_is_given() {
    let timing = InputTiming {
        din_mode: U32::constant::<2>(),
        din_num: U32::constant::<1>(),
        extra_dummy: U32::constant::<3>(),
    };
    let mut words = memory();
    at_rest(&mut words, |controller| {
        controller.set_input_delays(timing);
        controller.set_timing(None);
    });
    {
        let view = Spi0Flash::host(&mut words).expect("host memory holds it");
        let mode = view.read_spi_mem_din_mode();
        let num = view.read_spi_mem_din_num();
        for (input, mode, num) in [
            (0, mode.spi_mem_din0_mode(), num.spi_mem_din0_num()),
            (1, mode.spi_mem_din1_mode(), num.spi_mem_din1_num()),
            (2, mode.spi_mem_din2_mode(), num.spi_mem_din2_num()),
            (3, mode.spi_mem_din3_mode(), num.spi_mem_din3_num()),
            (4, mode.spi_mem_din4_mode(), num.spi_mem_din4_num()),
            (5, mode.spi_mem_din5_mode(), num.spi_mem_din5_num()),
            (6, mode.spi_mem_din6_mode(), num.spi_mem_din6_num()),
            (7, mode.spi_mem_din7_mode(), num.spi_mem_din7_num()),
            (8, mode.spi_mem_dins_mode(), num.spi_mem_dins_num()),
        ] {
            assert_eq!((mode.get(), num.get()), (2, 1), "input {input}");
        }
        let cali = view.read_spi_mem_timing_cali();
        assert!(cali.spi_mem_timing_clk_ena(), "the timing's clock is open");
        assert!(!cali.spi_mem_timing_cali(), "the cache's reads are left");
        assert_eq!(cali.spi_mem_extra_dummy_cyclelen().get(), 0);
    }
    for (extra_dummy, calibrated) in [(U32::constant::<3>(), true), (U32::constant::<0>(), false)] {
        at_rest(&mut words, |controller| {
            controller.set_timing(Some(extra_dummy));
        });
        let cali = Spi0Flash::host(&mut words)
            .expect("host memory holds it")
            .read_spi_mem_timing_cali();
        assert!(cali.spi_mem_timing_clk_ena());
        assert_eq!(cali.spi_mem_timing_cali(), calibrated);
        assert_eq!(cali.spi_mem_extra_dummy_cyclelen().get(), extra_dummy.get());
    }
}

#[test]
fn an_entry_maps_its_flash_page_plain_and_an_invalid_one_is_never_a_page() {
    let mut words = memory();
    let mut controller = FlashController::host(&mut words).expect("host memory holds it");
    let index = EntryIndex::constant::<3>();
    assert_eq!(controller.read_entry(index), None, "nothing is mapped");
    controller.write_entry(index, Page::constant::<7>());
    assert_eq!(controller.read_entry(index).map(Page::get), Some(7));
    controller.clear_entry(index);
    assert_eq!(controller.read_entry(index), None, "the mapping is down");
    controller.write_entry(index, Page::constant::<7>());
    drop(controller);
    {
        let view = Spi0Flash::host(&mut words).expect("host memory holds it");
        let content = view.read_mmu_item_content();
        assert!(content.valid() && !content.sensitive());
        assert_eq!(content.paddr().get(), 7);
        assert_eq!(view.read_spi_mem_mmu_item_index().spi_mmu_item_index(), 3);
    }
    // The page field alone maps nothing.
    Spi0Flash::host(&mut words)
        .expect("host memory holds it")
        .modify_mmu_item_content(|w| {
            w.clear_valid();
        });
    let mut controller = FlashController::host(&mut words).expect("host memory holds it");
    assert_eq!(controller.read_entry(index), None);
}

#[test]
fn the_interface_is_closed_while_its_guard_lives_and_open_after_it_whatever_was_found() {
    let mut words = reset();
    set_up(&mut words, &DIO);
    let open = words[spi_mem_cache_fctrl::OFFSET / 4];
    // The queues' own flags are set and the controller is not idle.
    words[spi_smem_axi_addr_ctrl::OFFSET / 4] = !IDLE;
    let mut controller = FlashController::host(&mut words).expect("host memory holds it");
    let guard = controller.close();
    let interface = guard.controller.words.read_spi_mem_cache_fctrl();
    assert!(interface.spi_close_axi_inf_en(), "closed while it drains");
    assert!(interface.spi_mem_axi_req_en(), "the cache's access is left");
    let Err(guard) = guard.drained() else {
        panic!("a transfer runs")
    };
    assert_eq!(
        guard.controller.compare(&DIO),
        Words::Differs,
        "a refusal leaves it closed"
    );
    drop(guard);
    drop(controller);
    assert_eq!(
        words[spi_mem_cache_fctrl::OFFSET / 4],
        open,
        "opened as it was after a wait given up"
    );
    at_rest(&mut words, |controller| {
        let interface = controller.controller().words.read_spi_mem_cache_fctrl();
        assert!(interface.spi_close_axi_inf_en(), "closed at rest");
    });
    assert_eq!(
        words[spi_mem_cache_fctrl::OFFSET / 4],
        open,
        "opened as it was after the rest"
    );
}

#[test]
fn a_set_up_over_a_tuning_s_timing_leaves_none_of_it() {
    let mut words = reset();
    at_rest(&mut words, |controller| {
        controller.set_input_delays(InputTiming {
            din_mode: U32::constant::<2>(),
            din_num: U32::constant::<1>(),
            extra_dummy: U32::constant::<2>(),
        });
        controller.set_timing(Some(U32::constant::<2>()));
    });
    set_up(&mut words, &DIO);
    let view = Spi0Flash::host(&mut words).expect("host memory holds it");
    let timing = view.read_spi_mem_timing_cali();
    assert!(!timing.spi_mem_timing_cali());
    assert_eq!(timing.spi_mem_extra_dummy_cyclelen().get(), 0);
    drop(view);
    assert_eq!(compare(&mut words, &DIO), Words::Equal);
}

#[test]
fn a_set_up_leaves_the_interface_closed_until_the_guard_s_end() {
    let mut words = reset();
    assert!(closed(&mut words), "the reset's own word");
    at_rest(&mut words, |controller| {
        controller.set_up(&DIO);
        assert_eq!(controller.controller().compare(&DIO), Words::Differs);
    });
    assert!(!closed(&mut words));
    assert_eq!(compare(&mut words, &DIO), Words::Equal);
}
