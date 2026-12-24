//! The cold handshake.

use super::ColdStart;
use crate::mac::tests::{read, same};

#[test]
fn the_request_is_one_edge() {
    same(
        |mac| mac.request_cold_start(),
        |mac| {
            mac.cold_handshake.modify_cold_handshake_control(|w| {
                w.set_request();
            });
        },
    );
}

#[test]
fn the_answer_is_the_ready_bit_read_once() {
    assert_eq!(read(0, |mac| mac.cold_start()), ColdStart::Pending);
    assert_eq!(read(u32::MAX, |mac| mac.cold_start()), ColdStart::Ready);
    // The request alone is no answer.
    let asked = read(0, |mac| {
        mac.request_cold_start();
        mac.cold_start()
    });
    assert_eq!(asked, ColdStart::Pending);
    same(
        |mac| {
            let _ = mac.cold_start();
        },
        |mac| {
            let _ = mac.cold_handshake.read_cold_handshake_control();
        },
    );
}
