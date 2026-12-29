use std::vec::Vec;

use super::*;
use registers::SIZE;

const fn words(fill: u32) -> [u32; SIZE / 4] {
    [fill; SIZE / 4]
}

/// Behind any word that a program before could leave, the three lanes of the console and none
/// of the thirteen others.
#[test]
fn every_lane_of_the_enables_gets_its_value() {
    for left in [0, 0x20c, 1 << 1, u32::MAX] {
        let mut memory = words(left);
        let mut fifo = Fifo::new(Endpoint::host(&mut memory).expect("the block's words"));
        fifo.enable_events();
        let lanes = |fifo: &Fifo<_>| {
            let enables = fifo.0.read_int_ena();
            let ours = [
                enables.serial_in_empty_int_ena(),
                enables.serial_out_recv_pkt_int_ena(),
                enables.usb_bus_reset_int_ena(),
            ];
            let others = [
                enables.jtag_in_flush_int_ena(),
                enables.sof_int_ena(),
                enables.pid_err_int_ena(),
                enables.crc5_err_int_ena(),
                enables.crc16_err_int_ena(),
                enables.stuff_err_int_ena(),
                enables.in_token_rec_in_ep1_int_ena(),
                enables.out_ep1_zero_payload_int_ena(),
                enables.out_ep2_zero_payload_int_ena(),
                enables.rts_chg_int_ena(),
                enables.dtr_chg_int_ena(),
                enables.get_line_code_int_ena(),
                enables.set_line_code_int_ena(),
            ];
            (ours, others)
        };
        assert_eq!(lanes(&fifo), ([true; 3], [false; 13]), "behind {left:#x}");
        fifo.mask_events();
        assert_eq!(lanes(&fifo), ([false; 3], [false; 13]), "behind {left:#x}");
    }
}

/// The pads as a reset leaves them; a leave, and any other word, is another standing.
#[test]
fn the_pads_stand_as_a_reset_leaves_them_until_the_device_leaves() {
    // SOURCE: HW_S31_USB_BLOCK_RESET_20261225.
    const RESET: u32 = 0x4200;
    let mut memory = words(RESET);
    let mut wiring = Wiring::new(Pads::host(&mut memory).expect("the block's words"));
    assert_eq!(wiring.standing(), Standing::AsReset);
    wiring.leave();
    let off = wiring.0.read_conf0();
    assert!(off.pad_pull_override());
    assert!(!off.dp_pullup() && !off.dm_pullup() && !off.usb_pad_enable());
    assert_eq!(wiring.standing(), Standing::Other);
    // Each field by itself: the bits 1 to 16 (`usb_serial_jtag_reg.h`, `CONF0`).
    let other: Vec<_> = (1..=16)
        .filter(|bit| {
            let mut memory = words(RESET ^ (1 << bit));
            let wiring = Wiring::new(Pads::host(&mut memory).expect("the block's words"));
            wiring.standing() == Standing::Other
        })
        .collect();
    assert_eq!(other, (1..=16).collect::<Vec<_>>());
}
