extern crate std;

use oer_protocols_hil_protocol::{MAX_POSTCARD_BYTES, Service};
use serde::Serialize;

use super::*;

fn encoded_length(message: &impl Serialize) -> usize {
    let mut buffer = [0_u8; 2 * MAX_POSTCARD_BYTES];
    postcard::to_slice(message, &mut buffer)
        .expect("a test message fits twice the frame")
        .len()
}

#[test]
fn the_largest_record_and_every_request_fit_one_frame() {
    let trapped = Ran::Done(Record {
        value: u32::MAX,
        words: [u32::MAX; 4],
        end: End::Trapped {
            cause: u32::MAX,
            pc: u32::MAX,
            value: u32::MAX,
        },
        interrupts: u32::MAX,
    });
    assert!(encoded_length(&trapped) <= MAX_POSTCARD_BYTES);
    assert!(encoded_length(&Ran::Refused(Refusal::Unanswered)) <= MAX_POSTCARD_BYTES);
    assert!(
        encoded_length(&RunCase {
            case: Case::PushMasked
        }) <= MAX_POSTCARD_BYTES
    );
}

#[test]
fn a_record_comes_back_as_it_was_sent() {
    let sent = Ran::Done(Record {
        value: 0x8000_0000,
        words: [RA_MARK, S0_MARK, S1_MARK, S2_MARK],
        end: End::Trapped {
            cause: 2,
            pc: 0x4000_0100,
            value: 0xb842,
        },
        interrupts: 1,
    });
    let mut buffer = [0_u8; MAX_POSTCARD_BYTES];
    let bytes = postcard::to_slice(&sent, &mut buffer).unwrap();
    assert_eq!(postcard::from_bytes::<Ran>(bytes).unwrap(), sent);
}

#[test]
fn the_service_has_one_endpoint_and_its_answer() {
    assert_eq!(Request::KEYS.len(), 2);
}
