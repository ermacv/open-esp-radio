//! The console's parts over host memory from the block's base.
//!
//! Word offsets are ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h`'s (`EP1` 0x0,
//! `EP1_CONF` 0x4, `INT_ST` 0xc, `INT_ENA` 0x10, `INT_CLR` 0x14, `CONF0`
//! 0x18).

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_family_drivers_usb_serial_jtag::{
    EndpointRegisters, Events, InterruptRegisters,
};

use super::{ConsoleRegisters, parts};

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::usb_device::SIZE / 4]
}

/// The bus clock's and the PHY clock's blocks, filled with `fill`.
fn clocks(fill: u32) -> (Vec<u32>, Vec<u32>) {
    (
        vec![fill; instances::hp_sys_clkrst::SIZE / 4],
        vec![fill; instances::cnnt_sys::SIZE / 4],
    )
}

#[test]
fn the_console_parts_read_what_the_block_shows() {
    let (mut words, mut pads) = (memory(u32::MAX), memory(0));
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (endpoint, mut interrupt, _pads) = parts(registers);
    assert!(endpoint.has_room());
    assert!(endpoint.has_data());
    assert_eq!(
        interrupt.take_events(),
        Events {
            in_empty: true,
            out_received: true
        }
    );
}

#[test]
fn the_handler_acknowledges_exactly_the_events_it_sampled() {
    let (mut words, mut pads) = (memory(0), memory(0));
    // SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h`: `SERIAL_IN_EMPTY`
    // bit 3, `SERIAL_OUT_RECV_PKT` bit 2; every other status bit set too.
    words[0xc / 4] = !(1 << 2);
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (_endpoint, mut interrupt, _pads) = parts(registers);
    assert_eq!(
        interrupt.take_events(),
        Events {
            in_empty: true,
            out_received: false
        }
    );
    assert_eq!(words[0x14 / 4], 1 << 3, "only the sampled event is cleared");
}

#[test]
fn a_quiet_block_shows_no_room_no_data_and_no_event() {
    let (mut words, mut pads) = (memory(0), memory(0));
    let (mut bus, mut phy) = clocks(0);
    let registers = ConsoleRegisters::host(&mut words, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (endpoint, mut interrupt, _pads) = parts(registers);
    assert!(!endpoint.has_room());
    assert!(!endpoint.has_data());
    assert_eq!(interrupt.take_events(), Events::NONE);
    let _ = (endpoint, interrupt);
    assert!(
        words.iter().all(|word| *word == 0),
        "nothing was acknowledged"
    );
}

#[test]
fn disconnecting_drops_the_pull_ups_and_the_pads() {
    let (mut words, mut pads) = (memory(0), memory(u32::MAX));
    let (mut bus, mut phy) = clocks(u32::MAX);
    let registers = ConsoleRegisters::host(&mut words, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (_endpoint, _interrupt, usb_pads) = parts(registers);
    usb_pads.disconnect();
    // SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h` (`CONF0`):
    // `PAD_PULL_OVERRIDE` bit 8, `DP_PULLUP` bit 9, `DM_PULLUP` bit 11,
    // `USB_PAD_ENABLE` bit 14 (lines 541-625).
    assert_eq!(pads[0x18 / 4], !((1 << 9) | (1 << 11) | (1 << 14)));
    assert!(
        bus.iter().chain(&phy).all(|word| *word == u32::MAX),
        "the block's clocks and reset are left as they are"
    );
}

#[test]
fn the_received_words_are_read_from_each_block_and_nothing_is_written() {
    let (mut words, mut pads) = (memory(0), memory(0));
    let (mut bus, mut phy) = clocks(0);
    // SOURCE: ESP-IDF 4d80c1b2 `usb_serial_jtag_reg.h` (`CONF0` at 0x18,
    // `USB_PAD_ENABLE` bit 14), `hp_sys_clkrst_reg.h` (`USB_DEVICE_CTRL0`
    // at 0x144, bit 0) and `cnnt_sys_reg.h` (`HP_USB_DEVICE_CTRL` at 0x34,
    // the 48 MHz clock bit 30, the reset bit 31).
    pads[0x18 / 4] = 1 << 14;
    bus[0x144 / 4] = 1;
    phy[0x34 / 4] = 1 << 31;
    let registers = ConsoleRegisters::host(&mut words, &mut pads, &mut bus, &mut phy)
        .expect("host memory holds the blocks");
    let (_endpoint, _interrupt, usb_pads) = parts(registers);
    let received = usb_pads.received();
    assert!(received.pads.usb_pad_enable());
    assert_eq!(
        received.bus_clock.reg_usb_device_apb_clk_en(),
        oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate::Enabled
    );
    assert!(!received.phy_clock_reset.sys_usb_device_48m_clk_en());
    assert_eq!(
        received.phy_clock_reset.sys_usb_device_rst_en(),
        oer_soc_espressif_esp32s31_pac::dictionaries::Reset::Asserted
    );
    assert_eq!(pads[0x18 / 4], 1 << 14);
    assert_eq!(bus[0x144 / 4], 1);
    assert_eq!(phy[0x34 / 4], 1 << 31);
}

#[test]
fn the_interrupt_registers_and_the_installed_parts_can_move_between_contexts() {
    fn handler_static<T: Send + 'static>() {}
    handler_static::<super::ConsoleInterrupt>();
    handler_static::<super::ConsoleRegisters>();
}

#[test]
fn a_duplicate_console_is_a_typed_root_failure_and_retains_the_first_owner() {
    let (mut first, mut first_pads) = (memory(0), memory(0));
    let (mut second, mut second_pads) = (memory(0), memory(0));
    let (mut first_bus, mut first_phy) = clocks(0);
    let (mut second_bus, mut second_phy) = clocks(0);
    let ownership = super::Ownership::new();
    super::install_in(
        &ownership,
        ConsoleRegisters::host(&mut first, &mut first_pads, &mut first_bus, &mut first_phy)
            .unwrap(),
    )
    .unwrap();
    let error = super::install_in(
        &ownership,
        ConsoleRegisters::host(
            &mut second,
            &mut second_pads,
            &mut second_bus,
            &mut second_phy,
        )
        .unwrap(),
    )
    .unwrap_err();
    assert_eq!(error, super::Installed);
    let (mut endpoint, _, _) = parts(ownership.retire().unwrap());
    endpoint.push(0x42);
    drop(ownership);
    assert_eq!(first[0], 0x42, "the original owner remains installed");
    assert_eq!(second[0], 0, "the refused owner is never used");
}

#[test]
fn an_early_record_waits_ten_milliseconds_at_the_fastest_cpu_and_eight_times_that_at_the_crystal() {
    // The patience is ten milliseconds of the 320 MHz CPU.
    assert_eq!(
        u64::from(super::EARLY_PATIENCE.get()),
        320_000_000 / 1_000 * 10
    );
    // On the 40 MHz crystal the same cycles last eight times longer.
    assert_eq!(super::EARLY_RECORD_LONGEST.as_micros(), 80_000);
}
