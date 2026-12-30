//! The boot's read through the command port over host memory: host
//! memory never clears a command the port starts, so a read that starts
//! one ends with its end's named timeout, after every word it set up.
//!
//! The take, the map and the sweep run over the journal ([`journal`]).

use std::{vec, vec::Vec};

use oer_ip_espressif_spi1_mem_c_block::registers::CommandPort as Spi1;
use oer_portable_machine_model::JournalLog;
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_family_boot::{
    BootFailure, WaitFailure,
    flash::{Candidate, Candidates},
    wait::{BootBudget, BootDeadline, BootWait},
};

use super::*;
use crate::tuning::{select_window, untouched_pages};

mod journal;

fn memory(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(500), Duration::from_secs(9)).expect("below")
}

const fn wait(name: &'static str) -> BootWait {
    match BootWait::new(name, Duration::from_micros(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

/// The module's flash: 16 MiB.
const CAPACITY: u32 = 16 * 1024 * 1024;

const FLASH: FlashGeometry = FlashGeometry {
    capacity: Offset::new(CAPACITY),
};

/// The command port over `words`.
fn port(words: &mut [u32]) -> FlashCommandPort<oer_portable_machine_mmio::Host<'_>> {
    FlashCommandPort::new(Spi1::host(words).expect("host memory holds it"))
}

/// Read `destination` from `address` through the port over `words`.
fn read_over(words: &mut [u32], address: u32, destination: &mut [u32]) -> Result<(), BootFailure> {
    // The run's time alone: the port's words are plain memory, on no journal.
    let time = JournalLog::<_>::new(FromFacts);
    let ticking = time.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget());
    read(
        &mut port(words),
        FLASH,
        Address::new(address),
        destination,
        wait("flash-command"),
        &deadline,
    )
}

#[test]
fn a_flash_read_sends_the_boot_s_read_on_the_module_s_select_then_starts_it() {
    // Every control bit set: the boot's read writes its mode's.
    let mut spi1 = memory(instances::spi1::SIZE, 0);
    Spi1::host(&mut spi1)
        .expect("host memory holds it")
        .modify_ctrl(|w| {
            w.set_fread_qio()
                .set_fread_quad()
                .set_fread_dual()
                .set_fastrd_mode();
        });
    // Host memory never clears the command: the read starts it, then its
    // end's wait runs out.
    assert_eq!(
        read_over(&mut spi1, 0x2000, &mut [0; 4]),
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    let view = Spi1::host(&mut spi1).expect("host memory holds it");
    // The S31's facts: the ROM reads the first image in DIO, on the
    // module's chip select 0.
    let ctrl = view.read_ctrl();
    assert!(ctrl.fread_dio() && ctrl.fastrd_mode());
    assert!(!ctrl.fread_qio() && !ctrl.fread_quad() && !ctrl.fread_dual());
    let user = view.read_user();
    assert!(user.usr_command() && user.usr_addr() && user.usr_dummy());
    assert!(user.usr_miso() && !user.usr_mosi());
    let user1 = view.read_user1();
    assert_eq!(
        user1.usr_addr_bitlen().get(),
        27,
        "24 address and 4 mode bits"
    );
    assert_eq!(user1.usr_dummy_cyclelen().get(), 1, "2 dummy cycles");
    let user2 = view.read_user2();
    assert_eq!(user2.usr_command_bitlen().get(), 7);
    assert_eq!(user2.usr_command_value(), 0xbb);
    assert_eq!(view.read_addr().usr_addr_value(), 0x2000);
    assert_eq!(view.read_miso_dlen().usr_miso_dbitlen().get(), 127);
    let misc = view.read_misc();
    assert!(!misc.cs0_dis() && misc.cs1_dis(), "chip select 0 alone");
    assert!(view.read_cmd().usr(), "the user command started");
}

#[test]
fn a_read_behind_a_command_that_never_ends_writes_no_word() {
    let mut spi1 = memory(instances::spi1::SIZE, 0);
    let started = read_over(&mut spi1, 0x2000, &mut [0; 4]);
    assert_eq!(
        started,
        Err(BootFailure::Wait(WaitFailure::TimedOut("flash-command")))
    );
    let before = spi1.clone();
    assert_eq!(read_over(&mut spi1, 0x4000, &mut [0; 8]), started);
    assert_eq!(spi1, before);
}

#[test]
fn a_sweep_s_region_is_a_page_a_candidate_and_three_more() {
    for (pages, candidates, untouched) in [
        (16, 12, Some(4)),
        (15, 12, Some(3)),
        (14, 12, None),
        (4, 1, Some(3)),
        (3, 0, None),
        (3, 4, None),
        // The most candidates.
        (19, 16, Some(3)),
        (20, 17, None),
    ] {
        assert_eq!(
            untouched_pages(pages, candidates),
            untouched,
            "{pages} pages, {candidates} candidates"
        );
    }
}

#[test]
fn the_window_is_the_middle_of_the_first_longest_run_of_three() {
    /// The candidates whose bits `mask` has.
    fn passed(mask: u16) -> Candidates {
        Candidate::every()
            .filter(|candidate| mask >> candidate.get() & 1 != 0)
            .fold(Candidates::NONE, Candidates::with)
    }
    let window = |mask| select_window::<12>(passed(mask)).map(Index::get);
    assert_eq!(window(0), None);
    assert_eq!(window(0b110_1101_1011), None);
    assert_eq!(window(0xf000), None, "beyond the candidates");
    assert_eq!(window(0b111), Some(1));
    assert_eq!(window(0b1111 << 8), Some(10));
    assert_eq!(window(0b1111_0111), Some(6));
    assert_eq!(window(0b111_0111), Some(1));
    assert_eq!(window(0xfff), Some(6));
    assert_eq!(
        select_window::<16>(passed(0xe000)).map(Index::get),
        Some(14)
    );
}
