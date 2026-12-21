//! The boot's read through the command port over host memory: host
//! memory never clears a command the port starts, so a read that starts
//! one ends with its end's named timeout, after every word it set up.

use std::{vec, vec::Vec};

use oer_chips_esp32s31_pac::{instances, spi1_mem_c::Spi1Flash as Spi1};
use oer_chips_family_boot::{
    Access, BootFailure, FlashFailure, WaitFailure,
    flash::{FlashGeometry, FlashPort, read},
    wait::{BootBudget, BootDeadline, BootWait},
};
use oer_portable_clock::Clock;
use oer_portable_mmio::Host;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::*;

fn memory(size: usize, fill: u32) -> Vec<u32> {
    vec![fill; size / 4]
}

/// Virtual time that moves a microsecond at every read.
struct Ticking<'a>(&'a VirtualClock);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0
            .advance(Duration::from_micros(1))
            .expect("the test's virtual time does not overflow")
    }
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9)).expect("below")
}

const FLASH: FlashGeometry = FlashGeometry {
    capacity: 16 * 1024 * 1024,
};

/// The flash owner as far as the read takes it: its command port, lent.
struct Owner<'a>(FlashCommandPort<Host<'a>>);

impl<'a> FlashPort for Owner<'a> {
    type Block = FlashCommandPort<Host<'a>>;

    fn command_port(&mut self, _: Access<'_>) -> &mut FlashCommandPort<Host<'a>> {
        &mut self.0
    }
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
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let mut owner = Owner(FlashCommandPort::new(
        Spi1::host(&mut spi1).expect("host memory holds it"),
    ));
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    let mut destination = [0_u32; 4];
    // Host memory never clears the command: the read starts it, then its
    // end's wait runs out.
    assert_eq!(
        read::<BootReader<Host<'_>>, _, _>(
            &mut owner,
            FLASH,
            0x2000,
            &mut destination,
            wait,
            &deadline
        ),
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
fn a_flash_read_while_the_status_word_sends_mode_bits_is_refused_unwritten() {
    // All ones: the status word's mode-bit enable reads set.
    let mut spi1 = memory(instances::spi1::SIZE, u32::MAX);
    let mut owner = Owner(FlashCommandPort::new(
        Spi1::host(&mut spi1).expect("host memory holds it"),
    ));
    let virtual_clock = VirtualClock::new();
    let ticking = Ticking(&virtual_clock);
    let deadline = BootDeadline::start(&ticking, budget());
    let wait = const {
        match BootWait::new("flash-command", Duration::from_micros(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    };
    let mut destination = [0_u32; 1];
    assert_eq!(
        read::<BootReader<Host<'_>>, _, _>(&mut owner, FLASH, 0, &mut destination, wait, &deadline),
        Err(BootFailure::Flash(FlashFailure::StatusModeBits))
    );
    assert!(spi1.iter().all(|&word| word == u32::MAX), "nothing written");
}
