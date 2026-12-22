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
fn the_largest_messages_fit_one_frame() {
    let full = [u32::MAX; 8];
    let operands = Operands {
        k: full,
        px: full,
        py: full,
        qx: full,
        qy: full,
        qz: full,
    };
    let cut = Cut {
        calculate: Calculate {
            source: Source::Reference240,
            work: Work::ModDivide,
            operands,
        },
        micros: u16::MAX,
        by: By::ClockReset,
        then: Then::Multiply {
            k: full,
            px: full,
            py: full,
        },
    };
    let end = Calculated::Ended(End {
        cycles: u32::MAX,
        on_curve: true,
        memories: operands,
    });
    let was_cut = WasCut {
        at_the_cut: Start::Clear,
        after: Start::Clear,
        runs: u32::MAX,
        memories: operands,
        next: Next::Product {
            cycles: u32::MAX,
            x: full,
            y: full,
        },
    };
    for (name, length) in [
        ("cut", encoded_length(&cut)),
        ("calculated", encoded_length(&end)),
        ("was-cut", encoded_length(&was_cut)),
    ] {
        assert!(length <= MAX_POSTCARD_BYTES, "{name}: {length}");
    }
}

#[test]
fn each_request_has_its_own_key() {
    let keys = Request::KEYS;
    for (index, key) in keys.iter().enumerate() {
        assert!(keys.iter().skip(index + 1).all(|other| other != key));
    }
}
