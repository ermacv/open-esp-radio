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

const WORDS: Words = Words {
    cache_side: [u32::MAX; 8],
    cache_side_ctrl1: Ctrl1([u32::MAX; 9]),
    cache_side_ctrl2: Ctrl2([u32::MAX; 7]),
    cache_side_timing: TimingCali([u32::MAX; 4]),
    command_port: [u32::MAX; 6],
    resets: Resets {
        axi: ResetLine {
            state: ResetState::Asserted,
            held_out: true,
        },
        apb: ResetLine {
            state: ResetState::Asserted,
            held_out: true,
        },
    },
};

const DIFFERS: Start = Start {
    controllers: Found::Differs,
    clock: Found::Differs,
};

#[test]
fn the_largest_answer_and_every_request_fit_one_frame() {
    let largest = MmuEntries::Read {
        first: u16::MAX,
        entries: [u32::MAX; MMU_CHUNK],
    };
    assert!(encoded_length(&largest) <= MAX_POSTCARD_BYTES);
    let pulsed = Pulsed::Done {
        words: WORDS,
        cycles: u32::MAX,
    };
    assert!(encoded_length(&pulsed) <= MAX_POSTCARD_BYTES);
    assert!(encoded_length(&WordsRead::Read(WORDS)) <= MAX_POSTCARD_BYTES);
    let record = RecordRead::Read {
        first: u16::MAX,
        values: [u32::MAX; RECORD_CHUNK],
    };
    assert!(encoded_length(&record) <= MAX_POSTCARD_BYTES);
    let taken = Taken::Done {
        first: DIFFERS,
        second: DIFFERS,
        cycles: u32::MAX,
    };
    assert!(encoded_length(&taken) <= MAX_POSTCARD_BYTES);
    let page = PageRead {
        read: Read::Reopened,
        words: [[u32::MAX; HALF_WORDS]; 2],
    };
    assert!(encoded_length(&page) <= MAX_POSTCARD_BYTES);
    let record = ShutRecordRead::Read(ShutRecord {
        run: u32::MAX,
        step: ShutStep::Ended,
        while_loading: Some(Bus::Shut),
        after_opening: Some(Bus::Shut),
        equal: [u32::MAX; 2],
        differs: Some(Differs {
            word: u32::MAX,
            loaded: u32::MAX,
            wanted: u32::MAX,
        }),
        cycles: LoadCycles {
            open: u32::MAX,
            kept: u32::MAX,
            shut: u32::MAX,
            reopened: u32::MAX,
        },
    });
    assert!(encoded_length(&record) <= MAX_POSTCARD_BYTES);
    assert!(encoded_length(&ReadMmu { first: u16::MAX }) <= MAX_POSTCARD_BYTES);
    assert!(
        encoded_length(&ReadFlash {
            entry: u16::MAX,
            offset: u32::MAX
        }) <= MAX_POSTCARD_BYTES
    );
}

#[test]
fn an_answer_comes_back_as_it_was_sent() {
    let sent = Pulsed::Done {
        words: WORDS,
        cycles: 1234,
    };
    let mut buffer = [0_u8; MAX_POSTCARD_BYTES];
    let bytes = postcard::to_slice(&sent, &mut buffer).unwrap();
    assert_eq!(postcard::from_bytes::<Pulsed>(bytes).unwrap(), sent);
}

#[test]
fn a_take_s_answer_keeps_what_each_take_found_apart() {
    let sent = Taken::Done {
        first: DIFFERS,
        second: Start {
            controllers: Found::Equal,
            clock: Found::Differs,
        },
        cycles: 77,
    };
    let mut buffer = [0_u8; MAX_POSTCARD_BYTES];
    let bytes = postcard::to_slice(&sent, &mut buffer).unwrap();
    assert_eq!(postcard::from_bytes::<Taken>(bytes).unwrap(), sent);
    for other in [Taken::Failed, Taken::Driven] {
        let bytes = postcard::to_slice(&other, &mut buffer).unwrap();
        assert_eq!(postcard::from_bytes::<Taken>(bytes).unwrap(), other);
    }
}

#[test]
fn the_service_has_nine_endpoints_and_their_answers() {
    assert_eq!(Request::KEYS.len(), 18);
}

#[test]
fn each_recorded_word_has_a_name_of_its_own() {
    for list in [words::CACHE_SIDE, words::COMMAND_PORT] {
        assert!(!list.is_empty());
        for (index, word) in list.iter().enumerate() {
            assert!(word.reader.starts_with("read_"), "{word:?}");
            assert!(!list.iter().skip(index + 1).any(|other| other == word));
        }
    }
}
