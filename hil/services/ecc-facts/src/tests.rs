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
    let point = Point { x: full, y: full };
    let sum = Operate {
        source: Source::Reference240,
        operation: Operation::Add {
            first: point,
            second: point,
        },
        let_go: Some(u16::MAX),
    };
    let calculate = Calculate {
        source: Source::Reference240,
        work: Work::ModDivide,
        operands,
    };
    let end = Calculated::Ended(End {
        cycles: u32::MAX,
        on_curve: true,
        memories: operands,
    });
    let operated = Operated::Ended {
        cycles: u32::MAX,
        point: Some(point),
    };
    for (name, length) in [
        ("operate", encoded_length(&sum)),
        ("calculate", encoded_length(&calculate)),
        ("calculated", encoded_length(&end)),
        ("operated", encoded_length(&operated)),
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
